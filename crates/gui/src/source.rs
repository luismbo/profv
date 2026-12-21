//! The source of a function, with its samples by line, below the call tree or
//! the function list, as in the Firefox Profiler.

use crate::theme::{ROW, Theme};
use crate::viewer::{Tab, Viewer};
use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px, relative, uniform_list,
};
use model::source::Listing;
use model::state::Selection;
use model::text::weight_text;
use std::ops::Range;

const NUMBER: f32 = 70.0;
const LINE: f32 = 50.0;

pub struct SourceBox {
    pub listing: Listing,
    /// What it is of: the version of the view and the samples.
    of: (u64, Selection),
    pub selected: usize,
    pub list: UniformListScrollHandle,
}

/// The fonts for code that there may be.
const MONOSPACE: [&str; 5] =
    ["DejaVu Sans Mono", "Noto Sans Mono", "Ubuntu Mono", "Menlo", "Consolas"];

fn monospace(window: &Window) -> SharedString {
    let names = window.text_system().all_font_names();
    let found = MONOSPACE.into_iter().find(|font| names.iter().any(|name| name == font));
    found.unwrap_or("monospace").into()
}

impl Viewer {
    /// Show the source of the function selected, or hide it if it is shown.
    pub fn toggle_source(&mut self) {
        let Some((func, ..)) = self.target() else {
            self.message = Some("There is no function here".into());
            return;
        };
        if self.source.as_ref().is_some_and(|source| source.listing.func == func) {
            self.source = None;
        } else {
            self.show_source(func);
        }
    }

    /// Show the source of `func`, at its busiest line.
    pub fn show_source(&mut self, func: model::FuncId) {
        let listing = Listing::new(&self.state, func, &self.roots);
        if listing.annotation.total == 0.0 {
            self.message = Some(format!("{} has no samples here", self.state.label(func)));
            return;
        }
        self.message = listing.problem.clone();
        let selected = listing.hottest().unwrap_or(0);
        let list = UniformListScrollHandle::new();
        // Even if it is in sight.
        list.scroll_to_item_strict(selected, ScrollStrategy::Center);
        let of = (self.state.version(), self.state.selection().clone());
        self.source = Some(SourceBox { listing, of, selected, list });
    }

    /// Count the samples shown, if they changed.
    fn update_source(&mut self) {
        let of = (self.state.version(), self.state.selection().clone());
        if let Some(source) = self.source.as_mut().filter(|source| source.of != of) {
            source.listing = Listing::new(&self.state, source.listing.func, &self.roots);
            source.selected = source.selected.min(source.listing.rows.len().saturating_sub(1));
            source.of = of;
        }
    }

    pub fn render_source(
        &mut self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(self.tab, Tab::CallTree | Tab::FunctionList) {
            return None;
        }
        self.update_source();
        let source = self.source.as_ref()?;
        let listing = &source.listing;
        let func = &self.state.profile.funcs[listing.func as usize];
        let file = match &listing.path {
            Some(path) => path.display().to_string(),
            None => func.file.clone().unwrap_or_else(|| "no file".into()),
        };
        let title = format!("{}  —  {file}", self.state.label(listing.func));
        let title_cell = |width: f32, text: &'static str| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().child(text)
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
            .child(title_cell(NUMBER, "Total"))
            .child(separator())
            .child(title_cell(NUMBER, "Self"))
            .child(separator())
            .child(title_cell(LINE, ""))
            .child(separator());
        let rows = listing.rows.len();
        let font = monospace(window);
        let body = uniform_list(
            "source",
            rows,
            cx.processor(move |this, visible: Range<usize>, _, cx| {
                visible.map(|i| this.render_source_row(i, &theme, font.clone(), cx)).collect()
            }),
        )
        .track_scroll(&source.list)
        .flex_1()
        .min_h_0();
        let close = div()
            .id("close-source")
            .px(px(8.0))
            .cursor_pointer()
            .hover(|this| this.bg(theme.hover))
            .child("×")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.source = None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        Some(
            div()
                .flex_none()
                .h(relative(0.4))
                .w_full()
                .flex()
                .flex_col()
                .border_t_2()
                .border_color(theme.splitter)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .w_full()
                        .h(px(24.0))
                        .px(px(5.0))
                        .bg(theme.raised)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(title),
                        )
                        .child(close),
                )
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_source_row(
        &self,
        index: usize,
        theme: &Theme,
        font: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(source) = &self.source else { return div().into_any_element() };
        let row = &source.listing.rows[index];
        let unit = self.state.profile.unit;
        let weight = |weight: f64| match weight {
            0.0 => String::new(),
            weight => weight_text(weight, unit),
        };
        let selected = index == source.selected;
        let background = match () {
            _ if selected => theme.selected_row,
            _ if index % 2 == 1 => theme.odd_row,
            _ => theme.background,
        };
        let cell = |width: f32, text: String| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().child(text)
        };
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let line = row.line.map_or("?".into(), |line| line.to_string());
        let color = if row.weights.total == 0.0 { theme.dim_text } else { theme.text };
        div()
            .id(index)
            .flex()
            .items_center()
            .w_full()
            .h(ROW)
            .bg(background)
            .whitespace_nowrap()
            .child(cell(NUMBER, weight(row.weights.total)))
            .child(separator())
            .child(cell(NUMBER, weight(row.weights.own)))
            .child(separator())
            .child(
                div()
                    .w(px(LINE))
                    .flex_none()
                    .px(px(5.0))
                    .text_right()
                    .text_color(theme.dim_text)
                    .child(line),
            )
            .child(separator())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .pl(px(8.0))
                    .font_family(font)
                    .text_color(color)
                    .child(row.text.replace('\t', "    ")),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if let Some(source) = &mut this.source {
                        source.selected = index;
                    }
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}
