//! The network chart: a row for each request over the network, with its
//! parts, and lines when pages loaded, as in the Firefox Profiler.

use crate::graphs::fitted_from;
use crate::paint::{Label, area};
use crate::theme::{ROW, Theme};
use crate::timeline::{LABELS, MARGIN};
use crate::viewer::{Drag, Viewer, scroll_delta};
use gpui::TruncateFrom::Start;
use gpui::{
    AnyElement, Bounds, ContentMask, Context, Corners, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, ScrollEvent, Window, canvas, div, fill, point, prelude::*, px,
};
use model::commands::Command;
use model::markers::{self, PageEvent, page_events};
use model::state::Selection;
use model::text::brief_length;
use model::{MarkerKind, Profile};
use std::ops::Range;

/// How near the mouse has to be to the line of a page loading.
const LINE_REACH: f32 = 3.0;

/// What the chart shows, and where.
#[derive(Default)]
pub struct NetworkView {
    /// What the requests are of: the samples selected and the search.
    of: Option<(Selection, String)>,
    /// The requests, as markers, in order of their start.
    pub rows: Vec<usize>,
    /// When pages loaded in the threads selected.
    events: Vec<(f64, PageEvent)>,
    pub bounds: Bounds<Pixels>,
    /// How many pixels of rows are above those shown.
    scrolled: f32,
    pub mouse: Option<Point<Pixels>>,
    /// Whether to scroll to the selected request.
    pub reveal: bool,
}

/// What to call a request in its row: its address, without the number that
/// Firefox gives it, nor the scheme.
fn address(name: &str) -> &str {
    let address = match name.split_once(": ") {
        Some((load, address)) if load.starts_with("Load ") => address,
        _ => name,
    };
    address.split_once("://").map_or(address, |(_, rest)| rest)
}

/// Whether there are requests over the network in `profile`, to show the
/// tab of them.
pub fn has_requests(profile: &Profile) -> bool {
    profile.markers.iter().any(|m| m.kind == MarkerKind::Network)
}

impl Viewer {
    /// Find the requests to show, if what they depend on changed.
    pub fn update_requests(&mut self, cx: &gpui::App) {
        self.update_markers(cx);
        let search = self.marker_filter.read(cx).text().trim().to_owned();
        let of = (self.state.selection().clone(), search);
        if self.network.of.as_ref() == Some(&of) {
            return;
        }
        let profile = &self.state.profile;
        let mut rows: Vec<usize> = self.markers.rows.clone();
        rows.retain(|&i| profile.markers[i].kind == MarkerKind::Network);
        rows.sort_by(|&a, &b| {
            let (a, b) = (&profile.markers[a], &profile.markers[b]);
            a.start.total_cmp(&b.start)
        });
        self.network.rows = rows;
        self.network.events = page_events(profile, &of.0.threads);
        self.network.of = Some(of);
    }

    /// The index of the selected request, if one is.
    fn selected_request(&self) -> Option<usize> {
        let selected = self.markers.selected()?;
        self.network.rows.iter().position(|&i| i == selected)
    }

    /// Do `command` to the requests, and return whether it is one for them.
    pub fn run_in_network(&mut self, command: Command, cx: &gpui::App) -> bool {
        self.update_requests(cx);
        let rows = self.network.rows.len();
        if rows == 0 {
            return false;
        }
        let page = self.network_page();
        let index = self.selected_request();
        let go = |by: isize| match index {
            Some(index) => index.saturating_add_signed(by).min(rows - 1),
            None => 0,
        };
        let index = match command {
            Command::Down => go(1),
            Command::Up => go(-1),
            Command::PageDown => go(page),
            Command::PageUp => go(-page),
            Command::First => 0,
            Command::Last => rows - 1,
            _ => return self.run_in_markers(command, cx),
        };
        self.markers.select(self.network.rows[index]);
        self.markers.settle();
        self.network.reveal = true;
        true
    }

    /// How many whole rows are shown.
    pub fn network_page(&self) -> isize {
        ((self.network.bounds.size.height / ROW) as isize - 1).max(1)
    }

    /// Where time goes in the chart, right of the addresses.
    fn network_plot(&self) -> Bounds<Pixels> {
        let b = self.network.bounds;
        let width = (b.size.width - px(LABELS + MARGIN)).max(px(1.0));
        area(b.left() + px(LABELS), b.top(), width, b.size.height)
    }

    /// The time shown, and where in the plot `time` is.
    pub fn network_x(&self) -> impl Fn(f64) -> Pixels + use<> {
        let shown = self.timeline.shown().unwrap_or(self.state.profile.range.clone());
        let plot = self.network_plot();
        move |time| {
            let at = (time - shown.start) / (shown.end - shown.start);
            plot.left() + plot.size.width * at as f32
        }
    }

    fn network_row_top(&self, index: usize) -> Pixels {
        self.network.bounds.top() - px(self.network.scrolled) + ROW * index as f32
    }

    /// The rows on the screen.
    fn shown_requests(&self) -> Range<usize> {
        let view = &self.network;
        let first = (view.scrolled / ROW.as_f32()) as usize;
        let count = (view.bounds.size.height / ROW) as usize + 2;
        first.min(view.rows.len())..(first + count).min(view.rows.len())
    }

    fn scroll_requests(&mut self, pixels: f32) {
        let view = &mut self.network;
        let content = view.rows.len() as f32 * ROW.as_f32();
        let most = (content - view.bounds.size.height.as_f32()).max(0.0);
        view.scrolled = (view.scrolled + pixels).clamp(0.0, most);
    }

    /// The request whose row the mouse is on.
    pub fn hovered_request(&self) -> Option<usize> {
        let mouse = self.network.mouse.filter(|_| self.drag.is_none() && self.menu.is_none())?;
        if !self.network.bounds.contains(&mouse) {
            return None;
        }
        let y = mouse.y - self.network.bounds.top() + px(self.network.scrolled);
        self.network.rows.get((y / ROW) as usize).copied()
    }

    /// The moment of a page loading whose line the mouse is on, if it isn't
    /// on a request.
    pub fn hovered_page_event(&self) -> Option<(f64, PageEvent)> {
        let mouse = self.network.mouse.filter(|_| self.drag.is_none() && self.menu.is_none())?;
        if !self.network_plot().contains(&mouse) {
            return None;
        }
        let x = self.network_x();
        let near = |(time, _): &&(f64, PageEvent)| (x(*time) - mouse.x).abs() <= px(LINE_REACH);
        self.network.events.iter().find(near).copied()
    }

    pub fn render_network_chart(&mut self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        self.update_requests(cx);
        if self.network.rows.is_empty() {
            let reason = match self.marker_filter.read(cx).text().trim().is_empty() {
                false => "No requests match the filter",
                _ if self.timeline.shown().is_some() => "There are no requests in this time",
                _ => "The threads selected made no requests over the network",
            };
            return self.render_empty_because("The network chart is empty", reason, &theme);
        }
        let (viewer, painter) = (cx.entity(), cx.entity());
        div()
            .id("network-chart")
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.menu = None;
                    this.drag = Some(Drag::Graph { last: e.position, moved: false });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    this.network.mouse = Some(e.position);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.network.mouse = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::on_network_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        viewer.update(cx, |this, _| {
                            this.layout_requests(bounds, scale, &theme, window)
                        })
                    },
                    move |bounds, texts: Vec<(Point<Pixels>, Label)>, window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let font = window.text_style().font();
                            painter.read(cx).paint_requests(&theme, window);
                            for (origin, label) in texts {
                                label.paint(origin, &font, window, cx);
                            }
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    /// Know where the rows are in `bounds`, and return the addresses to
    /// write.
    fn layout_requests(
        &mut self,
        bounds: Bounds<Pixels>,
        scale: f32,
        theme: &Theme,
        window: &Window,
    ) -> Vec<(Point<Pixels>, Label)> {
        self.network.bounds = bounds;
        self.graphs.bounds = bounds;
        self.graphs.scale = scale;
        if std::mem::take(&mut self.network.reveal)
            && let Some(index) = self.selected_request()
        {
            let start = index as f32 * ROW.as_f32();
            let height = bounds.size.height.as_f32();
            let view = &mut self.network;
            view.scrolled = view.scrolled.max(start + ROW.as_f32() - height).min(start);
        }
        self.scroll_requests(0.0);
        let font = window.text_style().font();
        let profile = &self.state.profile;
        let mut texts = Vec::new();
        for index in self.shown_requests() {
            let marker = &profile.markers[self.network.rows[index]];
            let top = self.network_row_top(index);
            if let Some(text) =
                fitted_from(address(&marker.name), LABELS - 10.0, &font, window, Start)
            {
                let label = Label::new(text, theme.text).small(10.0);
                texts.push((point(bounds.left() + px(5.0), top), label));
            }
        }
        texts
    }

    fn paint_requests(&self, theme: &Theme, window: &mut Window) {
        let view = &self.network;
        let bounds = view.bounds;
        let plot = self.network_plot();
        let profile = &self.state.profile;
        let (selected, hovered) = (self.markers.selected(), self.hovered_request());
        let x = self.network_x();
        for index in self.shown_requests() {
            let marker = view.rows[index];
            let top = self.network_row_top(index);
            let row = area(bounds.left(), top, bounds.size.width, ROW);
            let background = match () {
                _ if Some(marker) == selected => theme.selected_row,
                _ if Some(marker) == hovered => theme.hover,
                _ if index % 2 == 1 => theme.odd_row,
                _ => theme.background,
            };
            window.paint_quad(fill(row, background));
            let m = &profile.markers[marker];
            let times = markers::times(profile, m);
            window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
                let bar = |start: f64, end: f64| {
                    let (left, right) = (x(start), x(end));
                    area(left, top + px(4.0), (right - left).max(px(1.0)), ROW - px(8.0))
                };
                if m.phases.is_empty() {
                    let color = theme.phase(model::PhaseKind::Waiting);
                    window.paint_quad(fill(bar(times.start, times.end), color));
                }
                for phase in &m.phases {
                    let color = theme.phase(phase.kind);
                    window.paint_quad(fill(bar(phase.start, phase.end), color));
                }
                if Some(marker) == selected || Some(marker) == hovered {
                    let whole = bar(times.start, times.end);
                    let outline = fill(whole, gpui::transparent_black())
                        .border_widths(px(1.0))
                        .border_color(theme.hovered_request)
                        .corner_radii(Corners::all(px(1.0)));
                    window.paint_quad(outline);
                }
            });
        }
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            for &(time, event) in &view.events {
                let line = area(x(time), bounds.top(), px(1.0), bounds.size.height);
                window.paint_quad(fill(line, theme.page_event(event)));
            }
        });
        let side = area(plot.left() - px(1.0), bounds.top(), px(1.0), bounds.size.height);
        window.paint_quad(fill(side, theme.border));
    }

    /// Select the request clicked, and on a double click, zoom into its time.
    pub fn click_request(&mut self, position: Point<Pixels>, count: usize) {
        self.network.mouse = Some(position);
        let Some(marker) = self.hovered_request() else { return };
        self.markers.select(marker);
        self.markers.settle();
        if count == 2 {
            self.use_marker_time(Command::ZoomIntoMarker, marker);
        }
    }

    fn on_network_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = scroll_delta(e);
        let keys = &e.modifiers;
        let before = self.timeline.selection.clone();
        if keys.control || keys.platform || keys.shift {
            let by = if dy == 0.0 { dx } else { dy };
            let speed = if keys.shift { 0.003 } else { 0.006 };
            let plot = self.network_plot();
            let center = ((e.position.x - plot.left()) / plot.size.width).clamp(0.0, 1.0) as f64;
            let factor = (-by as f64 * speed).exp();
            self.timeline.scale_selection(&self.state.profile.range, center, factor);
        } else {
            self.pan_graph(point(px(dx), px(dy)));
        }
        self.stale |= self.timeline.selection != before;
        cx.notify();
    }

    /// Scroll the chart along with the mouse.
    pub fn pan_requests(&mut self, by: Point<Pixels>) {
        self.scroll_requests(-by.y.as_f32());
    }

    /// The tooltip's parts for the line of a page loading that the mouse is
    /// on: when, what, and where.
    pub fn page_event_details(
        &self,
        (time, event): (f64, PageEvent),
    ) -> (String, String, Vec<(String, String)>) {
        let profile = &self.state.profile;
        let at = brief_length(time - profile.range.start);
        (at, event.name().into(), vec![("Kind".into(), "Page loading".into())])
    }
}
