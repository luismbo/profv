//! The call tree, as a table.

use crate::paint::{SCROLL_BAR, polygon, scroll_bar};
use crate::theme::{Category, ROW, Theme};
use crate::viewer::Viewer;
use gpui::{
    AnyElement, Context, HighlightStyle, Hsla, MouseButton, MouseDownEvent, Pixels, StyledText,
    Window, canvas, div, point, prelude::*, px, uniform_list,
};
use model::commands::Command;
use model::text::weight_text;
use model::treeview::Row;
use model::view::match_ranges;
use model::{Mode, Unit};
use std::ops::Range;

pub const INDENT: f32 = 10.0;
const PERCENT: f32 = 55.0;
const TOTAL: f32 = 70.0;
const OWN: f32 = 80.0;
const ICON: f32 = 20.0;
/// Where names start: the columns before them, and the lines between.
pub const NAMES: f32 = PERCENT + TOTAL + OWN + ICON + 3.0;

/// `percent` with two digits, if they matter. It is less than nothing for
/// what shrank in comparisons.
pub fn percent_text(percent: f64) -> String {
    let sign = if percent < 0.0 { "-" } else { "" };
    match percent.abs() {
        p if p >= 9.95 => format!("{sign}{p:.0}%"),
        p if p >= 0.095 => format!("{sign}{p:.1}%"),
        p if p > 0.0 => format!("{sign}{p:.2}%"),
        _ => "0%".into(),
    }
}

/// The titles of the columns, such as "Total (samples)".
pub fn titles(mode: Mode, unit: Unit) -> (&'static str, &'static str) {
    match (unit, mode) {
        (Unit::Samples, _) => ("Total (samples)", "Self"),
        (Unit::Bytes, _) => ("Total Size (bytes)", "Self (bytes)"),
        (Unit::Milliseconds, _) => ("Running Time (ms)", "Self (ms)"),
    }
}

fn arrow(expanded: bool, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            let corners = if expanded {
                [at(0.0, 4.0), at(10.0, 4.0), at(5.0, 12.0)]
            } else {
                [at(1.0, 3.0), at(9.0, 8.0), at(1.0, 13.0)]
            };
            polygon(&corners, color, window);
        },
    )
    .size_full()
}

impl Viewer {
    pub fn render_tree(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.focus.is_focused(window);
        let (total, own) = titles(self.state.profile.mode, self.state.profile.unit);
        let title = |width: f32, text: &'static str| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().whitespace_nowrap().child(text)
        };
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(23.0))
            .border_b_1()
            .border_color(theme.border)
            .child(title(PERCENT + TOTAL, total))
            .child(separator())
            .child(title(OWN, own))
            .child(separator())
            .child(div().w(px(ICON)).flex_none())
            .child(separator());
        let rows = self.tree.rows.len();
        let list = self.list.clone();
        let body = if rows == 0 {
            self.render_empty("The call tree is empty", &theme)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .capture_any_mouse_down(cx.listener(Self::on_tree_down))
                .on_scroll(cx.listener(Self::on_tree_scroll))
                .child(
                    uniform_list(
                        "tree",
                        rows,
                        cx.processor(move |this, visible: Range<usize>, _, cx| {
                            visible.map(|i| this.render_row(i, &theme, focused, cx)).collect()
                        }),
                    )
                    .track_scroll(&self.list)
                    .size_full(),
                )
                .child(
                    div().absolute().top_0().right_0().h_full().w(SCROLL_BAR).child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let scrolled = -list.0.borrow().base_handle.offset().y.as_f32();
                                let content = rows as f32 * ROW.as_f32();
                                scroll_bar(bounds, content, scrolled, &theme, window);
                            },
                        )
                        .size_full(),
                    ),
                )
                .into_any_element()
        };
        div().flex_1().min_h_0().w_full().flex().flex_col().child(header).child(body)
    }

    /// Say that a view is empty, and why.
    pub fn render_empty(&self, title: &str, theme: &Theme) -> AnyElement {
        let reason = if self.state.filter().is_some() {
            "No samples have a function that matches the filter"
        } else if !self.state.transforms().is_empty() {
            "The transforms left no samples"
        } else if self.timeline.shown().is_some() {
            "There are no samples in this time"
        } else {
            "This thread has no samples"
        };
        self.render_empty_because(title, reason, theme)
    }

    pub fn render_empty_because(
        &self,
        title: &str,
        reason: &'static str,
        theme: &Theme,
    ) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(40.0))
            .child(div().text_size(px(15.0)).pb(px(6.0)).child(title.to_owned()))
            .child(div().text_color(theme.dim_text).child(reason))
            .into_any_element()
    }

    fn render_row(
        &self,
        index: usize,
        theme: &Theme,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(&Row { func, depth, own, total, expandable, expanded, .. }) =
            self.tree.rows.get(index)
        else {
            return div().into_any_element();
        };
        let profile = &self.state.profile;
        let selected = index == self.tree.cursor.selected;
        let background = match (selected, focused) {
            (true, true) => theme.focused_row,
            (true, false) => theme.selected_row,
            _ if index % 2 == 1 => theme.odd_row,
            _ => theme.background,
        };
        let inverse = selected && focused;
        let color = if inverse { theme.focused_text } else { theme.text };
        let cell = |width: f32, text: String| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().child(text)
        };
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let weight = |weight: f64| match weight {
            0.0 => "—".to_owned(),
            weight => weight_text(weight, profile.unit),
        };
        let name = profile.funcs[func as usize].name.clone();
        let matches = self.state.filter().map_or(Vec::new(), |f| match_ranges(f, &name));
        let style = HighlightStyle {
            background_color: Some(theme.highlight),
            color: Some(theme.text),
            ..HighlightStyle::default()
        };
        let name =
            StyledText::new(name).with_highlights(matches.into_iter().map(|range| (range, style)));
        let category = theme.category(Category::of(profile.funcs[func as usize].kind), true);
        let toggle = cx.listener(move |this, e: &MouseDownEvent, window, cx| {
            if this.tree.rows.get(index).is_some_and(|row| row.expandable) {
                this.select_row(index, window, cx);
                let whole = e.modifiers.alt;
                this.run(if whole { Command::ExpandAll } else { Command::Toggle }, window, cx);
                cx.stop_propagation();
            }
        });
        let left: Pixels = px(depth as f32 * INDENT + 5.0 - self.scrolled_x);
        div()
            .id(index)
            .flex()
            .items_center()
            .w_full()
            .h(ROW)
            .bg(background)
            .text_color(color)
            .whitespace_nowrap()
            .child(cell(PERCENT, percent_text(self.state.percent(total))))
            .child(cell(TOTAL, weight(total)))
            .child(separator())
            .child(cell(OWN, weight(own)))
            .child(separator())
            .child(div().w(px(ICON)).flex_none())
            .child(separator())
            .child(
                div().flex_1().min_w_0().h_full().overflow_hidden().relative().child(
                    div()
                        .absolute()
                        .left(left)
                        .h_full()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .w(px(15.0))
                                .h_full()
                                .flex_none()
                                .on_mouse_down(MouseButton::Left, toggle)
                                .when(expandable, |this| {
                                    let faint = Hsla { a: 0.8, ..theme.focused_text };
                                    let color = if inverse { faint } else { theme.arrow };
                                    this.child(arrow(expanded, color))
                                }),
                        )
                        .child(div().size(px(9.0)).mr(px(4.0)).flex_none().bg(category))
                        .child(name)
                        .children(profile.place(func).map(|place| {
                            div().ml(px(10.0)).opacity(if inverse { 0.9 } else { 0.6 }).child(place)
                        })),
                ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.select_row(index, window, cx);
                    // As in the Firefox Profiler.
                    if e.click_count == 2 {
                        this.run(Command::ViewSource, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.select_row(index, window, cx);
                    this.open_menu(e.position);
                }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages() {
        let texts = [100.0, 81.6, 9.96, 6.67, 0.5, 0.034, 0.0].map(percent_text);
        assert_eq!(texts, ["100%", "82%", "10%", "6.7%", "0.5%", "0.03%", "0%"]);
    }
}
