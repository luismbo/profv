//! Drawing of text, shapes and scroll bars.

use crate::theme::{FONT_SIZE, ROW, Theme};
use gpui::{
    App, Bounds, Font, Hsla, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window,
    fill, point, px, size,
};

/// Text to draw in the font and size that `window` has now.
pub struct Label {
    pub text: SharedString,
    pub size: Pixels,
    pub color: Hsla,
}

impl Label {
    pub fn new(text: impl Into<SharedString>, color: Hsla) -> Self {
        Label { text: text.into(), size: FONT_SIZE, color }
    }

    pub fn small(self, size: f32) -> Self {
        Label { size: px(size), ..self }
    }

    fn shape(&self, font: &Font, window: &Window) -> gpui::ShapedLine {
        let run = TextRun {
            len: self.text.len(),
            font: font.clone(),
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(self.text.clone(), self.size, &[run], None)
    }

    pub fn width(&self, font: &Font, window: &Window) -> Pixels {
        self.shape(font, window).width
    }

    /// Draw it in a line of text whose top left is `origin`.
    pub fn paint(&self, origin: Point<Pixels>, font: &Font, window: &mut Window, cx: &mut App) {
        let line = self.shape(font, window);
        // A letter that can't be drawn is not worth stopping for.
        let _ = line.paint(origin, ROW, TextAlign::Left, None, window, cx);
    }
}

pub fn area(x: Pixels, y: Pixels, width: Pixels, height: Pixels) -> Bounds<Pixels> {
    Bounds::new(point(x, y), size(width, height))
}

pub fn polygon(points: &[Point<Pixels>], color: Hsla, window: &mut Window) {
    let mut path = PathBuilder::fill();
    path.add_polygon(points, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub fn line(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
    path.add_polygon(points, false);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The part of a scroll bar of `length` that shows where one is, as its start
/// and length, if there is more than fits.
pub fn scroll_thumb(length: f32, shown: f32, content: f32, scrolled: f32) -> Option<(f32, f32)> {
    if content <= shown + 0.5 || length <= 0.0 {
        return None;
    }
    let thumb = (length * shown / content).clamp(20f32.min(length), length);
    let share = (scrolled / (content - shown)).clamp(0.0, 1.0);
    Some(((length - thumb) * share, thumb))
}

/// How much is scrolled when the thumb starts at `start`.
pub fn scrolled_at(start: f32, length: f32, shown: f32, content: f32) -> f32 {
    let Some((_, thumb)) = scroll_thumb(length, shown, content, 0.0) else { return 0.0 };
    let share = if length > thumb { start / (length - thumb) } else { 0.0 };
    share.clamp(0.0, 1.0) * (content - shown)
}

pub const SCROLL_BAR: Pixels = px(12.0);

pub fn scroll_bar(
    bounds: Bounds<Pixels>,
    content: f32,
    scrolled: f32,
    theme: &Theme,
    window: &mut Window,
) {
    let height = bounds.size.height.as_f32();
    if let Some((start, length)) = scroll_thumb(height, height, content, scrolled) {
        let x = bounds.right() - SCROLL_BAR + px(2.0);
        let thumb = area(x, bounds.top() + px(start + 1.0), px(8.0), px(length - 2.0));
        window.paint_quad(fill(thumb, Hsla { a: 0.6, ..theme.arrow }).corner_radii(px(4.0)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_bars() {
        assert_eq!(scroll_thumb(100.0, 100.0, 90.0, 0.0), None);
        assert_eq!(scroll_thumb(100.0, 100.0, 400.0, 0.0), Some((0.0, 25.0)));
        assert_eq!(scroll_thumb(100.0, 100.0, 400.0, 300.0), Some((75.0, 25.0)));
        assert_eq!(scrolled_at(75.0, 100.0, 100.0, 400.0), 300.0);
        assert_eq!(scrolled_at(200.0, 100.0, 100.0, 400.0), 300.0);
        // Never too small to grab.
        assert_eq!(scroll_thumb(100.0, 100.0, 1e6, 0.0), Some((0.0, 20.0)));
    }
}
