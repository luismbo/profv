//! The source of a function, with its samples by line, or its machine code,
//! with them by instruction, below the call tree or the function list, as in
//! the Firefox Profiler.

use crate::theme::{ROW, Theme};
use crate::viewer::{Tab, Viewer};
use formats::assembly;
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
const ADDRESS: f32 = 90.0;

pub struct SourceBox {
    pub listing: Listing,
    /// What it is of: the version of the view and the samples.
    of: (u64, Selection),
    pub selected: usize,
    pub list: UniformListScrollHandle,
    /// Its code, once it was shown, and whether it is.
    pub assembly: Option<Code>,
    pub showing_assembly: bool,
}

/// The machine code of a function.
pub struct Code {
    pub listing: assembly::Listing,
    pub selected: usize,
    pub list: UniformListScrollHandle,
}

impl SourceBox {
    /// The code, if it is shown.
    pub fn shown_assembly(&self) -> Option<&Code> {
        self.assembly.as_ref().filter(|_| self.showing_assembly)
    }
}

/// A list scrolled to `row`, even if it is in sight.
fn centred(row: usize) -> UniformListScrollHandle {
    let list = UniformListScrollHandle::new();
    list.scroll_to_item_strict(row, ScrollStrategy::Center);
    list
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
        let list = centred(selected);
        let of = (self.state.version(), self.state.selection().clone());
        let showing_assembly = false;
        self.source =
            Some(SourceBox { listing, of, selected, list, assembly: None, showing_assembly });
    }

    /// Show the machine code of the function whose source is shown, or of
    /// the one selected, or its source if the code is shown.
    pub fn toggle_assembly(&mut self) {
        if self.source.is_none() {
            let Some((func, ..)) = self.target() else {
                self.message = Some("There is no function here".into());
                return;
            };
            self.show_source(func);
        }
        let Some(source) = &mut self.source else { return };
        source.showing_assembly = !source.showing_assembly;
        if source.showing_assembly && source.assembly.is_none() {
            let listing = assembly::Listing::new(&self.state, source.listing.func, &self.roots);
            let selected = listing.hottest().unwrap_or(0);
            source.assembly = Some(Code { listing, selected, list: centred(selected) });
        }
        self.message = match source.shown_assembly() {
            Some(code) => code.listing.problem.clone(),
            None => source.listing.problem.clone(),
        };
    }

    /// Count the samples shown, if they changed.
    fn update_source(&mut self) {
        let of = (self.state.version(), self.state.selection().clone());
        if let Some(source) = self.source.as_mut().filter(|source| source.of != of) {
            source.listing = Listing::new(&self.state, source.listing.func, &self.roots);
            source.selected = source.selected.min(source.listing.rows.len().saturating_sub(1));
            if let Some(code) = &mut source.assembly {
                code.listing = assembly::Listing::new(&self.state, code.listing.func, &self.roots);
                code.selected = code.selected.min(code.listing.rows.len().saturating_sub(1));
            }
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
        let code = source.shown_assembly();
        let file = match code {
            Some(code) => match (&code.listing.path, func.library) {
                (Some(path), _) => path.display().to_string(),
                (None, Some(library)) => {
                    self.state.profile.libraries[library as usize].path.clone()
                }
                (None, None) => "no binary".into(),
            },
            None => match &listing.path {
                Some(path) => path.display().to_string(),
                None => func.file.clone().unwrap_or_else(|| "no file".into()),
            },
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
            .children(code.map(|_| title_cell(ADDRESS, "Address")))
            .children(code.map(|_| separator()))
            .child(title_cell(LINE, if code.is_some() { "Line" } else { "" }))
            .child(separator());
        let rows = code.map_or(listing.rows.len(), |code| code.listing.rows.len());
        let list = code.map_or(&source.list, |code| &code.list);
        let font = monospace(window);
        let body = uniform_list(
            if code.is_some() { "assembly" } else { "source" },
            rows,
            cx.processor(move |this, visible: Range<usize>, _, cx| {
                visible.map(|i| this.render_source_row(i, &theme, font.clone(), cx)).collect()
            }),
        )
        .track_scroll(list)
        .flex_1()
        .min_h_0();
        let toggle = div()
            .id("assembly")
            .px(px(8.0))
            .mr(px(4.0))
            .rounded(px(3.0))
            .cursor_pointer()
            .when(code.is_some(), |this| this.bg(theme.selected_row))
            .hover(|this| this.bg(theme.hover))
            .child("Assembly")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.toggle_assembly();
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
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
                        .child(toggle)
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
        if source.showing_assembly {
            return self.render_assembly_row(index, theme, font, cx);
        }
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

    fn render_assembly_row(
        &self,
        index: usize,
        theme: &Theme,
        font: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(code) = self.source.as_ref().and_then(|s| s.assembly.as_ref()) else {
            return div().into_any_element();
        };
        let Some(row) = code.listing.rows.get(index) else { return div().into_any_element() };
        let unit = self.state.profile.unit;
        let weight = |weight: f64| match weight {
            0.0 => String::new(),
            weight => weight_text(weight, unit),
        };
        let background = match () {
            _ if index == code.selected => theme.selected_row,
            _ if index % 2 == 1 => theme.odd_row,
            _ => theme.background,
        };
        let cell = |width: f32, text: String| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().child(text)
        };
        let dim = |width: f32, text: String| cell(width, text).text_color(theme.dim_text);
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let address = row.address.map_or(String::new(), |address| format!("{address:x}"));
        let color = if row.address.is_some() && row.weights.total == 0.0 {
            theme.dim_text
        } else {
            theme.text
        };
        let text = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .pl(px(8.0))
            .font_family(font.clone())
            .text_color(color)
            .child(row.text.clone());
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
            .child(dim(ADDRESS, address).font_family(font))
            .child(separator())
            .child(dim(LINE, row.source.clone().unwrap_or_default()))
            .child(separator())
            .child(if row.address.is_none() {
                text.font_weight(gpui::FontWeight::BOLD)
            } else {
                text
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if let Some(code) = this.source.as_mut().and_then(|s| s.assembly.as_mut()) {
                        code.selected = index;
                    }
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}
