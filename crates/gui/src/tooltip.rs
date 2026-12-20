//! What appears next to the mouse when it is on a box.

use crate::graphs::Hovered;
use crate::theme::{Category, Theme};
use crate::timeline::Spot;
use crate::tree::percent_text;
use crate::viewer::{Tab, Viewer};
use gpui::{
    AnyElement, Bounds, Div, Hsla, Pixels, Point, Window, anchored, deferred, div, point,
    prelude::*, px, size,
};
use model::text::{brief_length, unit_name, weight_text};
use model::{FuncId, NodeId, Unit};

/// How far from the mouse it is.
const OFFSET: f32 = 11.0;
const METER: f32 = 150.0;

/// What the samples of a call node were running.
#[derive(Debug, Clone, PartialEq)]
pub struct Breakdown {
    node: NodeId,
    pub total: f64,
    pub own: f64,
    /// The total of each category that has some.
    pub categories: Vec<(Category, f64)>,
}

impl Viewer {
    /// The samples of `node`, by category.
    pub fn breakdown(&mut self, node: NodeId) -> &Breakdown {
        if self.breakdown.as_ref().is_none_or(|breakdown| breakdown.node != node) {
            let (view, tree) = (&self.state.view, &self.state.tree);
            let below = self.state.nodes_below(&view.nodes.items(node), false);
            let mut totals = [0.0; Category::ALL.len()];
            for (id, _) in below.iter().enumerate().filter(|(_, below)| **below) {
                let kind = self.state.profile.funcs[view.func(id as NodeId) as usize].kind;
                totals[Category::of(kind) as usize] += tree.own[id];
            }
            let categories = Category::ALL.into_iter().zip(totals);
            self.breakdown = Some(Breakdown {
                node,
                total: tree.total[node as usize],
                own: tree.own[node as usize],
                categories: categories.filter(|(_, total)| *total > 0.0).collect(),
            });
        }
        self.breakdown.as_ref().unwrap()
    }

    /// The tooltip of what the mouse is on.
    pub fn render_tooltip(&mut self, theme: &Theme, window: &Window) -> Option<AnyElement> {
        if self.drag.is_some() || self.menu.is_some() {
            return None;
        }
        if let Some(tooltip) = self.sample_tooltip(theme, window) {
            return Some(tooltip);
        }
        if let Some((amount, name, details)) = self.marker_tooltip() {
            let mouse = self.marker_views.mouse?;
            let header = header(amount, None, name, theme);
            return Some(frame(mouse, header, None, details, theme, window));
        }
        let (mouse, func, amount, meters) = match self.tab {
            Tab::FunctionList => {
                let sandwich = self.sandwich.as_ref()?;
                let mouse = sandwich.mouse?;
                let (callers, node) = sandwich.at(mouse)?;
                let total = sandwich.total(callers, node);
                let func = sandwich.func(callers, node);
                (mouse, func, percent_text(self.state.percent(total)), None)
            }
            Tab::FlameGraph | Tab::StackChart => {
                let mouse = self.graphs.mouse?;
                let Hovered { node, span } = self.hovered(mouse)?;
                let total = self.state.tree.total[node as usize];
                let amount = match &span {
                    Some(span) => brief_length(span.end - span.start),
                    None => percent_text(self.state.percent(total)),
                };
                // The stack chart is about one call, and not about all of its node.
                let meters = span.is_none().then(|| {
                    let breakdown = self.breakdown(node).clone();
                    self.render_meters(&breakdown, theme)
                });
                (mouse, self.state.view.func(node), amount, meters)
            }
            _ => return None,
        };
        let profile = &self.state.profile;
        let function = &profile.funcs[func as usize];
        let file = function.file.as_ref().map(|file| match function.line {
            Some(line) => format!("{file}:{line}"),
            None => file.clone(),
        });
        let mut group_label = profile.group_label.clone();
        if let Some(first) = group_label.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let mut details = vec![("Kind".to_owned(), Category::of(function.kind).name().to_owned())];
        details.extend(file.map(|file| ("File".to_owned(), file)));
        details.extend(function.group.clone().map(|group| (group_label, group)));
        let swatch = theme.category(Category::of(function.kind), true);
        let header = header(amount, Some(swatch), function.name.clone(), theme);
        Some(frame(mouse, header, meters, details, theme, window))
    }

    /// The thread and sample that the mouse is on in the timeline.
    pub fn hovered_sample(&self) -> Option<(usize, usize)> {
        let mouse = self.timeline.mouse.filter(|_| self.drag.is_none())?;
        let full = &self.state.profile.range;
        let Spot::Graph(track) = self.timeline.spot(full, mouse) else { return None };
        if !self.timeline.in_graph(track, mouse.y) {
            return None;
        }
        let thread = self.timeline.tracks[track].thread;
        let samples = &self.state.profile.threads[thread];
        let i = samples.sample_at(self.timeline.time_at(full, mouse.x))?;
        samples.stacks[i].is_some().then_some((thread, i))
    }

    /// The tooltip of the sample under the mouse in the timeline: when it was,
    /// and its stack.
    fn sample_tooltip(&self, theme: &Theme, window: &Window) -> Option<AnyElement> {
        let mouse = self.timeline.mouse?;
        let (thread, i) = self.hovered_sample()?;
        let profile = &self.state.profile;
        let full = &profile.range;
        let thread = &profile.threads[thread];
        let node = self.state.view.node(thread.stacks[i])?;
        let funcs = self.state.view.nodes.items(node);
        let leaf = &profile.funcs[*funcs.last()? as usize];
        let category = |func: FuncId| Category::of(profile.funcs[func as usize].kind);
        let swatch = theme.category(category(*funcs.last()?), true);
        let amount = brief_length(thread.times[i] - full.start);
        let header = header(amount, Some(swatch), leaf.name.clone(), theme);
        const MOST: usize = 30;
        let lines = funcs.iter().rev().take(MOST).map(|&func| {
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().flex_none().size(px(8.0)).bg(theme.category(category(func), true)))
                .child(div().min_w_0().truncate().child(self.state.label(func).to_owned()))
        });
        let more = funcs.len().saturating_sub(MOST);
        let stack = div()
            .py(px(5.0))
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_color(theme.dim_text).child("Stack:"))
            .children(lines)
            .when(more > 0, |this| {
                this.child(div().text_color(theme.dim_text).child(format!("and {more} more")))
            });
        let details = vec![
            ("Thread".to_owned(), thread.name.clone()),
            ("Kind".to_owned(), category(*funcs.last()?).name().to_owned()),
        ];
        Some(frame(mouse, header, Some(stack), details, theme, window))
    }

    fn render_meters(&self, breakdown: &Breakdown, theme: &Theme) -> Div {
        let unit = self.state.profile.unit;
        let weight = |weight: f64| match (weight, unit) {
            (0.0, _) => "—".to_owned(),
            (_, Unit::Milliseconds) => format!("{}ms", weight_text(weight, unit)),
            _ => format!("{} {}", weight_text(weight, unit), unit_name(unit)),
        };
        // The samples where the function itself was running are all of its kind.
        let func = self.state.view.func(breakdown.node);
        let own_category = Category::of(self.state.profile.funcs[func as usize].kind);
        let own = |category| if category == own_category { breakdown.own } else { 0.0 };
        let mut rows = vec![("Overall", theme.sample, breakdown.total, breakdown.own)];
        rows.extend(breakdown.categories.iter().map(|&(category, total)| {
            (category.name(), theme.category(category, true), total, own(category))
        }));
        let meter =
            |value: f64, color: Hsla| {
                let share = (value / breakdown.total).clamp(0.0, 1.0) as f32;
                let bar = div().h_full().w(px(METER * share)).bg(color);
                div().w_full().h(px(4.0)).bg(theme.hover).child(
                    bar.when(value > 0.0, |this| this.border_r_1().border_color(theme.dim_text)),
                )
            };
        let row = || div().h(px(19.0)).flex().items_center().whitespace_nowrap();
        // By column, for each to be as wide as it needs.
        let column = |title: &'static str, cells: Vec<AnyElement>| {
            div()
                .flex_none()
                .child(row().justify_end().text_color(theme.dim_text).child(title))
                .children(cells.into_iter().map(|cell| row().justify_end().child(cell)))
        };
        let text = |text: String| div().child(text).into_any_element();
        let names =
            rows.iter().map(|row| div().text_color(theme.dim_text).child(row.0).into_any_element());
        let meters = rows.iter().map(|&(_, color, total, own)| {
            div()
                .w(px(METER))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(meter(total, color))
                .child(meter(own, color))
                .into_any_element()
        });
        div()
            .flex()
            .gap(px(8.0))
            .pb(px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(column("", names.collect()))
            .child(column("", meters.collect()))
            .child(column("Running", rows.iter().map(|row| text(weight(row.2))).collect()))
            .child(column("Self", rows.iter().map(|row| text(weight(row.3))).collect()))
    }
}

/// The first line of a tooltip: an amount, a color and a name.
fn header(amount: String, swatch: Option<Hsla>, name: String, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .pb(px(7.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(12.0))
        .child(
            div()
                .flex_none()
                .text_color(theme.dim_text)
                .font_weight(gpui::FontWeight::BOLD)
                .child(amount),
        )
        .children(swatch.map(|swatch| {
            div().flex_none().size(px(10.0)).border_1().border_color(theme.arrow).bg(swatch)
        }))
        .child(div().min_w_0().truncate().child(name))
}

/// A tooltip next to `mouse`, with `details` below the rest.
fn frame(
    mouse: Point<Pixels>,
    header: Div,
    middle: Option<Div>,
    details: Vec<(String, String)>,
    theme: &Theme,
    window: &Window,
) -> AnyElement {
    let labels = details.iter().map(|(label, _)| format!("{label}:"));
    let labels: Vec<_> = labels.collect();
    let details = div()
        .flex()
        .gap(px(5.0))
        .pt(px(5.0))
        .child(
            div()
                .flex_none()
                .text_right()
                .text_color(theme.dim_text)
                .children(labels.into_iter().map(|label| div().child(label))),
        )
        .child(
            div()
                .min_w_0()
                .children(details.into_iter().map(|(_, text)| div().truncate().child(text))),
        );
    let content = div()
        .max_w(px((window.viewport_size().width.as_f32() - 16.0).min(600.0)))
        .p(px(8.0))
        .border_1()
        .border_color(theme.menu_border)
        .bg(theme.menu)
        .shadow_md()
        .child(header)
        .children(middle)
        .child(details);
    let around = Bounds::new(
        mouse - point(px(OFFSET), px(OFFSET)),
        size(px(OFFSET * 2.0), px(OFFSET * 2.0)),
    );
    let place = anchored()
        .attach(around, gpui::Anchor::BottomRight)
        .snap_to_window_with_margin(px(8.0))
        .child(content);
    deferred(place).with_priority(1).into_any_element()
}
