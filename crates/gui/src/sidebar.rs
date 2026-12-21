//! The sidebar: details of the call node, or function, selected.

use crate::theme::Theme;
use crate::viewer::{Drag, Tab, Viewer};
use gpui::{AnyElement, Context, Div, div, prelude::*, px};
use model::text::weight_text;
use model::{CategoryId, Color};
use model::{FuncId, Unit};

pub const WIDTH: f32 = 300.0;
/// Where the sidebar can be taken to change its width.
const SPLITTER: f32 = 5.0;

/// What the sidebar says.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    pub func: FuncId,
    /// Whether it is about a function, and not a call node.
    pub function: bool,
    pub total: f64,
    pub own: f64,
    /// The weight of each category, where the call node or function ran, and
    /// where it was running itself.
    pub running: Vec<(CategoryId, f64)>,
    pub own_categories: Vec<(CategoryId, f64)>,
}

/// The tabs that have a sidebar.
pub fn has_sidebar(tab: Tab) -> bool {
    matches!(tab, Tab::CallTree | Tab::FunctionList | Tab::FlameGraph | Tab::MarkerTable)
}

impl Viewer {
    /// What the sidebar of the tab shown is about.
    pub fn sidebar_details(&mut self) -> Option<Details> {
        let category = |viewer: &Viewer, func: FuncId| {
            viewer.state.view.func_category(&viewer.state.profile, func)
        };
        let (func, function, total, own, running) = match self.tab {
            Tab::FunctionList => {
                self.update_functions();
                let row = self.functions.rows.get(self.functions.cursor.selected)?;
                let (func, total, own) = (row.func, row.total, row.own);
                let mut totals = vec![0.0; self.state.profile.category_count()];
                if let Some(sandwich) = &self.sandwich {
                    for (weight, category) in sandwich.callee_categories() {
                        totals[category as usize] += weight;
                    }
                }
                let running = totals.into_iter().enumerate().map(|(c, w)| (c as CategoryId, w));
                (func, true, total, own, running.filter(|(_, w)| *w > 0.0).collect())
            }
            Tab::CallTree if self.tree.is_inverted() => {
                // All of these samples were running the function at its root.
                let row = self.tree.selected()?;
                let root = *self.tree.selected_path().first()?;
                let (func, total, own) = (row.func, row.total, row.own);
                (func, false, total, own, vec![(category(self, root), total)])
            }
            Tab::CallTree | Tab::FlameGraph => {
                let node = self.graph_node()?;
                let func = self.state.view.func(node);
                let breakdown = self.breakdown(node);
                let (total, own) = (breakdown.total, breakdown.own);
                (func, false, total, own, breakdown.categories.clone())
            }
            _ => return None,
        };
        let own_categories = if own > 0.0 { vec![(category(self, func), own)] } else { vec![] };
        Some(Details { func, function, total, own, running, own_categories })
    }

    pub fn render_sidebar(&mut self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !has_sidebar(self.tab) || !self.sidebar_open[self.tab as usize] {
            return None;
        }
        let splitter = div()
            .id("sidebar-splitter")
            .absolute()
            .left_0()
            .top_0()
            .h_full()
            .w(px(SPLITTER))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                    let right = window.viewport_size().width.as_f32();
                    let left = right - this.sidebar_width;
                    this.drag = Some(Drag::Sidebar { offset: e.position.x.as_f32() - left });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let panel = div()
            .id("sidebar")
            .flex_none()
            .relative()
            .w(px(self.sidebar_width))
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .child(splitter)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                }),
            );
        if self.tab == Tab::MarkerTable {
            self.update_markers(cx);
            return Some(panel.child(self.render_marker_sidebar(&theme)).into_any_element());
        }
        let Some(details) = self.sidebar_details() else {
            let what = if self.tab == Tab::FunctionList { "function" } else { "node" };
            let text = format!("Select a {what} to display some information about it.");
            return Some(panel.child(div().m(px(16.0)).child(text)).into_any_element());
        };
        let profile = &self.state.profile;
        let unit = profile.unit;
        let (running, own) = match unit {
            Unit::Samples => ("Running samples", "Self samples"),
            Unit::Milliseconds => ("Running time (ms)", "Self time (ms)"),
            Unit::Bytes => ("Running size (bytes)", "Self size (bytes)"),
        };
        let number = |weight: f64| match weight {
            0.0 => "—".to_owned(),
            weight => weight_text(weight, unit),
        };
        let percent = |part: f64, whole: f64| match (part / whole * 100.0).round() {
            p if p.is_finite() && p != 0.0 => format!("{p}%"),
            _ => "—".to_owned(),
        };
        let whole = self.state.tree.weight;
        let line = |label: String, value: String, share: String, indent: bool| {
            div()
                .flex()
                .gap(px(5.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .ml(px(if indent { 16.0 } else { 0.0 }))
                        .text_color(theme.dim_text)
                        .child(label),
                )
                .child(div().flex_none().text_right().child(value))
                .child(div().flex_none().w(px(36.0)).text_right().child(share))
        };
        let title = |left: &'static str, right: &'static str| {
            div()
                .flex()
                .justify_between()
                .mt(px(8.0))
                .mb(px(3.0))
                .child(left)
                .child(div().text_color(theme.dim_text).child(right))
        };
        let breakdown = |categories: &[(CategoryId, f64)], of: f64| -> Vec<Div> {
            let mut categories = categories.to_vec();
            categories.sort_by(|a, b| b.1.total_cmp(&a.1));
            categories
                .into_iter()
                .flat_map(|(category, weight)| {
                    let share = (weight / of).clamp(0.0, 1.0) as f32;
                    let category = profile.category(category);
                    let color = match category.color {
                        // Grey is the color behind bars too.
                        Color::Grey | Color::Transparent => theme.dim_text,
                        c => theme.category(c, true),
                    };
                    let bar = div()
                        .ml(px(16.0))
                        .mb(px(2.0))
                        .h(px(5.0))
                        .bg(theme.hover)
                        .child(div().h_full().w(gpui::relative(share)).bg(color));
                    let name = category.name.clone();
                    [line(name, number(weight), percent(weight, of), true), bar]
                })
                .collect()
        };
        let function = &profile.funcs[details.func as usize];
        let content = div()
            .m(px(16.0))
            .ml(px(11.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .mb(px(10.0))
                    .child(div().text_size(px(13.0)).child(function.name.clone()))
                    .children(
                        profile
                            .place(details.func)
                            .map(|place| div().text_color(theme.dim_text).child(place)),
                    ),
            )
            .child(div().mb(px(3.0)).child(match details.function {
                true => "Function details",
                false => "Call node details",
            }))
            .child(line(running.into(), number(details.total), percent(details.total, whole), true))
            .child(line(own.into(), number(details.own), percent(details.own, whole), true))
            .when(!details.running.is_empty(), |this| {
                this.child(title("Categories", running))
                    .children(breakdown(&details.running, details.total))
            })
            .when(!details.own_categories.is_empty(), |this| {
                this.child(title("Categories", own))
                    .children(breakdown(&details.own_categories, details.own))
            });
        Some(panel.child(content).into_any_element())
    }
}

impl Viewer {
    /// The details of the marker selected in the table.
    fn render_marker_sidebar(&self, theme: &Theme) -> Div {
        let Some(marker) = self.markers.selected() else {
            return div()
                .m(px(16.0))
                .child("Select a marker to display some information about it.");
        };
        let (amount, name, details) = self.marker_details(marker);
        let line = |label: String, value: String| {
            div()
                .flex()
                .gap(px(5.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(70.0))
                        .text_right()
                        .text_color(theme.dim_text)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        div()
            .m(px(16.0))
            .ml(px(11.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().mb(px(10.0)).text_size(px(13.0)).child(name))
            .child(line("Duration:".into(), amount))
            .children(details.into_iter().map(|(label, value)| line(format!("{label}:"), value)))
    }
}
