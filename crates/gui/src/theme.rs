//! Colors and sizes, those of the Firefox Profiler.

use gpui::{App, Hsla, Pixels, SharedString, Window, WindowAppearance, px, rgb, rgba};
use model::markers::PageEvent;
use model::{Color, PhaseKind};

pub const FONT_SIZE: Pixels = px(11.0);
/// The height of a row of text.
pub const ROW: Pixels = px(16.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub text: Hsla,
    pub dim_text: Hsla,
    pub background: Hsla,
    pub odd_row: Hsla,
    /// Of bars and tracks.
    pub raised: Hsla,
    /// Of what is behind bars.
    pub lowered: Hsla,
    pub lowered_text: Hsla,
    pub border: Hsla,
    pub splitter: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub tab_hover: Hsla,
    pub tab_hover_line: Hsla,
    pub accent: Hsla,
    /// What is chosen of several, such as breadcrumbs.
    pub chosen: Hsla,
    pub selected_row: Hsla,
    pub focused_row: Hsla,
    pub focused_text: Hsla,
    pub arrow: Hsla,
    pub highlight: Hsla,
    pub selected_track: Hsla,
    /// Behind tracks of threads that are not the main one.
    pub local_tracks: Hsla,
    pub ruler_text: Hsla,
    pub dimmed_time: Hsla,
    pub hover_line: Hsla,
    pub time_label: Hsla,
    pub handle: Hsla,
    pub handle_border: Hsla,
    pub handle_hover: Hsla,
    pub zoom: Hsla,
    pub zoom_hover: Hsla,
    pub zoom_border: Hsla,
    pub sample: Hsla,
    pub selected_sample: Hsla,
    pub marker: Hsla,
    /// Requests over the network, and the one that the mouse is on.
    pub request: Hsla,
    pub hovered_request: Hsla,
    /// Behind the names of kinds of markers.
    pub kind_row: Hsla,
    pub input: Hsla,
    pub menu: Hsla,
    pub menu_border: Hsla,
}

impl Theme {
    pub fn of(window: &Window) -> Self {
        match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            _ => Self::light(),
        }
    }

    pub fn light() -> Self {
        let c = |hex: u32| Hsla::from(rgb(hex));
        let a = |hex: u32| Hsla::from(rgba(hex));
        Theme {
            dark: false,
            text: c(0x000000),
            dim_text: c(0x737373),
            background: c(0xffffff),
            odd_row: c(0xf5f5f5),
            raised: c(0xffffff),
            lowered: c(0xf9f9fa),
            lowered_text: c(0x000000),
            border: c(0xd7d7db),
            splitter: c(0xcccccc),
            hover: a(0x0000001a),
            pressed: a(0x00000033),
            tab_hover: c(0xededf0),
            tab_hover_line: c(0xb1b1b3),
            accent: c(0x0a84ff),
            chosen: c(0x0060df),
            selected_row: c(0xd7d7db),
            focused_row: c(0x0060df),
            focused_text: c(0xffffff),
            arrow: c(0x888888),
            highlight: c(0xcbe8fe),
            selected_track: c(0xedf6ff),
            local_tracks: c(0xededf0),
            ruler_text: c(0x737373),
            dimmed_time: a(0x0c0c0d1a),
            hover_line: a(0x00000066),
            time_label: c(0x999999),
            handle: c(0xaaaaaa),
            handle_border: c(0xffffff),
            handle_hover: c(0x888888),
            zoom: a(0xffffff99),
            zoom_hover: a(0xffffffe6),
            zoom_border: a(0x00000033),
            sample: c(0x45a1ff),
            selected_sample: c(0x003eaa),
            marker: c(0xb1b1b3),
            request: a(0x007fff4d),
            hovered_request: c(0x0069aa),
            kind_row: c(0xf0f0f4),
            input: c(0xffffff),
            menu: c(0xffffff),
            menu_border: a(0x00000033),
        }
    }

    pub fn dark() -> Self {
        let c = |hex: u32| Hsla::from(rgb(hex));
        let a = |hex: u32| Hsla::from(rgba(hex));
        Theme {
            dark: true,
            text: c(0xededf0),
            dim_text: c(0xb1b1b3),
            background: c(0x18181a),
            odd_row: c(0x232327),
            raised: c(0x232327),
            lowered: c(0x121213),
            lowered_text: c(0xb1b1b3),
            border: c(0x38383d),
            splitter: c(0x38383d),
            hover: a(0xffffff1a),
            pressed: a(0xffffff33),
            tab_hover: c(0x222225),
            tab_hover_line: c(0x4a4a4f),
            accent: c(0x0a84ff),
            chosen: c(0x45a1ff),
            selected_row: c(0x38383d),
            focused_row: c(0x0060df),
            focused_text: c(0xffffff),
            arrow: c(0x737373),
            highlight: c(0x1280b6),
            selected_track: c(0x2b2b30),
            local_tracks: c(0x0c0c0d),
            ruler_text: c(0xb1b1b3),
            dimmed_time: a(0x00000066),
            hover_line: a(0xededf066),
            time_label: c(0x38383d),
            handle: c(0xb1b1b3),
            handle_border: c(0xb1b1b3),
            handle_hover: c(0x4a4a4f),
            zoom: a(0x36395999),
            zoom_hover: a(0x363959e6),
            zoom_border: a(0xededf080),
            sample: c(0x0a84ff),
            selected_sample: c(0x0050c5),
            marker: c(0xb1b1b3),
            request: a(0x0a84ff66),
            hovered_request: c(0x45a1ff),
            kind_row: c(0x38383d),
            input: c(0x18181a),
            menu: c(0x2a2a2e),
            menu_border: c(0x4a4a4f),
        }
    }

    /// The color of a category, for what is selected or else for what is not.
    pub fn category(&self, color: Color, selected: bool) -> Hsla {
        let (light, dark) = match color {
            Color::Grey => (0xb1b1b3, 0x737373),
            Color::DarkGray => (0x737373, 0x5c5c5f),
            Color::Yellow => (0xffe129, 0xbe9b00),
            Color::Orange => (0xff9400, 0xd76e00),
            Color::Purple => (0x6200a4, 0x8a00eb),
            Color::Blue => (0x45a1ff, 0x45a1ff),
            Color::LightBlue => (0x75baff, 0x5a9fe6),
            Color::Green => (0x30e60b, 0x12bc00),
            Color::Red => (0xff0039, 0xd70022),
            Color::LightRed => (0xff6a75, 0xe5505b),
            Color::Brown => (0xb6763a, 0x8f5a2a),
            Color::Magenta => (0xed00b5, 0xc000a0),
            Color::Transparent => return Hsla::transparent_black(),
        };
        let color = Hsla::from(rgb(if self.dark { dark } else { light }));
        Hsla { a: if selected { 1.0 } else { 0.4 }, ..color }
    }
}

impl Theme {
    /// That of the line of a moment when a page loaded.
    pub fn page_event(&self, event: PageEvent) -> Hsla {
        match event {
            PageEvent::FirstContentfulPaint => self.category(Color::Green, true),
            PageEvent::DomContentLoaded => self.category(Color::Blue, true),
            PageEvent::Load => self.category(Color::Red, true),
        }
    }

    /// That of a part of a request over the network: waiting is grey, making
    /// a connection is in colors, and the request and response are blue.
    pub fn phase(&self, kind: PhaseKind) -> Hsla {
        match kind {
            PhaseKind::Dns => self.category(Color::Green, true),
            PhaseKind::Tcp => self.category(Color::Orange, true),
            PhaseKind::Tls => self.category(Color::Magenta, true),
            PhaseKind::Waiting => self.category(Color::LightBlue, true),
            PhaseKind::Response => self.category(Color::Blue, true),
            _ => self.category(Color::Grey, false),
        }
    }

    /// The colors of a box and of its text.
    pub fn box_colors(&self, color: Color, highlighted: bool) -> (Hsla, Hsla) {
        // What isn't drawn in graphs, as waiting, is in boxes.
        let color = if color == Color::Transparent { Color::Grey } else { color };
        let category = self.category(color, true);
        if highlighted {
            let white = matches!(
                color,
                Color::Purple
                    | Color::Orange
                    | Color::Red
                    | Color::Magenta
                    | Color::Brown
                    | Color::DarkGray
            );
            return (category, if white { gpui::white() } else { self.text });
        }
        let alpha = match (color, self.dark) {
            (Color::Yellow, true) => 0x85,
            (Color::Yellow, false) | (Color::Purple, true) => 0x70,
            _ => 0x60,
        };
        let color = category;
        (Hsla { a: alpha as f32 / 255.0, ..color }, self.text)
    }
}

/// The font for all text: that of the system, if it is a usual one.
pub fn font_name(cx: &App) -> SharedString {
    let names = cx.text_system().all_font_names();
    let usual = ["Noto Sans", "Cantarell", "Ubuntu", "Segoe UI", "Open Sans", "DejaVu Sans"];
    let found = usual.into_iter().find(|usual| names.iter().any(|name| name == usual));
    found.unwrap_or(".SystemUIFont").into()
}
