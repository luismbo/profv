//! A field to type one line of text in.

use crate::theme::Theme;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, point, prelude::*, px, size,
};
use std::ops::Range;

pub enum InputEvent {
    Changed,
    /// The user is done with it: leave it.
    Done,
}

pub struct TextInput {
    pub focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    /// Where selecting began, and the cursor.
    anchor: usize,
    cursor: usize,
    /// What an input method is still composing.
    marked: Option<Range<usize>>,
    line: Option<(ShapedLine, Bounds<Pixels>)>,
    selecting: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: &str, cx: &mut Context<Self>) -> Self {
        TextInput {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.to_owned().into(),
            anchor: 0,
            cursor: 0,
            marked: None,
            line: None,
            selecting: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        (self.anchor, self.cursor) = (0, self.text.len());
        cx.notify();
    }

    fn selected(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
    }

    fn go(&mut self, to: usize, select: bool) {
        self.cursor = to;
        if !select {
            self.anchor = to;
        }
    }

    fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.text.replace_range(range.clone(), text);
        self.marked = None;
        self.go(range.start + text.len(), false);
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke.modifiers;
        let selected = self.selected();
        let command = keys.control || keys.platform;
        match e.keystroke.key.as_str() {
            "left" if !selected.is_empty() && !keys.shift => self.go(selected.start, false),
            "right" if !selected.is_empty() && !keys.shift => self.go(selected.end, false),
            "left" => self.go(self.before(self.cursor), keys.shift),
            "right" => self.go(self.after(self.cursor), keys.shift),
            "home" | "up" => self.go(0, keys.shift),
            "end" | "down" => self.go(self.text.len(), keys.shift),
            "backspace" if selected.is_empty() => {
                self.replace(self.before(self.cursor)..self.cursor, "", cx)
            }
            "delete" if selected.is_empty() => {
                self.replace(self.cursor..self.after(self.cursor), "", cx)
            }
            "backspace" | "delete" => self.replace(selected, "", cx),
            "escape" if !self.text.is_empty() => self.replace(0..self.text.len(), "", cx),
            "escape" | "enter" | "tab" => cx.emit(InputEvent::Done),
            "a" if command => self.select_all(cx),
            "c" | "x" if command => {
                if !selected.is_empty() {
                    let text = self.text[selected.clone()].to_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if e.keystroke.key == "x" {
                        self.replace(selected, "", cx);
                    }
                }
            }
            "v" if command => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.replace(selected, &text.replace(['\n', '\r'], " "), cx);
                }
            }
            // The rest comes as text.
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let line = self.line.as_ref().filter(|_| !self.text.is_empty());
        line.map_or(0, |(line, bounds)| line.closest_index_for_x(position.x - bounds.left()))
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selecting = true;
        if e.click_count > 1 {
            self.select_all(cx);
        } else {
            self.go(self.index_at(e.position), e.modifiers.shift);
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            self.go(self.index_at(e.position), true);
            cx.notify();
        }
    }

    fn to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let count = |end: usize| self.text[..end].encode_utf16().count();
        count(range.start)..count(range.end)
    }

    fn bytes_of(&self, range: &Range<usize>) -> Range<usize> {
        offset(&self.text, range.start)..offset(&self.text, range.end)
    }

    fn to_replace(&self, range: Option<Range<usize>>) -> Range<usize> {
        let range = range.map(|range| self.bytes_of(&range));
        range.or(self.marked.clone()).unwrap_or(self.selected())
    }

    fn shape(&self, theme: &Theme, window: &Window) -> ShapedLine {
        let style = window.text_style();
        let empty = self.text.is_empty();
        let text =
            if empty { self.placeholder.clone() } else { SharedString::from(self.text.clone()) };
        let run = |len: usize, marked: bool| TextRun {
            len,
            font: style.font(),
            color: if empty { theme.dim_text } else { theme.text },
            background_color: None,
            underline: marked.then(|| UnderlineStyle {
                color: Some(theme.text),
                thickness: px(1.0),
                wavy: false,
            }),
            strikethrough: None,
        };
        let marked = self.marked.clone().unwrap_or(0..0);
        let runs = [
            run(marked.start, false),
            run(marked.len(), true),
            run(text.len() - marked.end, false),
        ];
        let runs: Vec<_> = runs.into_iter().filter(|run| run.len > 0).collect();
        let size = style.font_size.to_pixels(window.rem_size());
        window.text_system().shape_line(text, size, &runs, None)
    }
}

/// The offset in bytes of one in UTF-16 units.
fn offset(text: &str, utf16: usize) -> usize {
    let mut count = 0;
    let end = text.char_indices().find(|(_, c)| {
        let found = count >= utf16;
        count += c.len_utf16();
        found
    });
    end.map_or(text.len(), |(i, _)| i)
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.bytes_of(&range);
        *actual = Some(self.to_utf16(&range));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = self.to_utf16(&self.selected());
        Some(UTF16Selection { range, reversed: self.cursor < self.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.to_replace(range), text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.to_replace(range.clone()).start;
        self.replace(self.to_replace(range), text, cx);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        if let Some(selected) = selected {
            self.anchor = start + offset(text, selected.start);
            self.cursor = start + offset(text, selected.end);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.bytes_of(&range);
        let (line, _) = self.line.as_ref()?;
        let x = |index| bounds.left() + line.x_for_index(index);
        Some(Bounds::from_corners(
            point(x(range.start), bounds.top()),
            point(x(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.index_at(position);
        Some(self.to_utf16(&(0..index)).end)
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let focused = self.focus.is_focused(window);
        let input = cx.entity();
        div()
            .size_full()
            .px(px(5.0))
            .py(px(1.0))
            .overflow_hidden()
            .rounded(px(2.0))
            .border_1()
            .border_color(if focused { theme.accent } else { theme.border })
            .bg(theme.input)
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let line = input.read(cx).shape(&theme, window);
                        let focus = input.read(cx).focus.clone();
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, input.clone()),
                            cx,
                        );
                        let (selected, cursor) = {
                            let this = input.read(cx);
                            let empty = this.text.is_empty();
                            (this.selected(), if empty { 0 } else { this.cursor })
                        };
                        let x = |index| bounds.left() + line.x_for_index(index);
                        if focused && !selected.is_empty() {
                            let area = Bounds::from_corners(
                                point(x(selected.start), bounds.top()),
                                point(x(selected.end), bounds.bottom()),
                            );
                            window.paint_quad(fill(area, theme.highlight));
                        }
                        let height = bounds.size.height;
                        let _ =
                            line.paint(bounds.origin, height, TextAlign::Left, None, window, cx);
                        if focused {
                            let area =
                                Bounds::new(point(x(cursor), bounds.top()), size(px(1.0), height));
                            window.paint_quad(fill(area, theme.text));
                        }
                        input.update(cx, |this, _| this.line = Some((line, bounds)));
                    },
                )
                .size_full(),
            )
    }
}
