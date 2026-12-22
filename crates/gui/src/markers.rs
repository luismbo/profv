//! Markers, such as collections of garbage, in a chart and in a table.

use crate::graphs::fitted;
use crate::paint::{Label, SCROLL_BAR, area, line, polygon, scroll_bar};
use crate::theme::{ROW, Theme};
use crate::timeline::{LABELS, MARGIN};
use crate::viewer::{Drag, Tab, Viewer, scroll_delta};
use gpui::{
    AnyElement, Bounds, ContentMask, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, ScrollEvent, SharedString, Window, canvas, div, fill, point, prelude::*, px,
    uniform_list,
};
use model::commands::Command;
use model::markers::{self, Sort};
use model::state::Selection;
use model::text::brief_length;
use model::{MarkerKind, Profile};
use std::ops::Range;

/// A row of the chart: the title of a kind of markers, or a lane of them.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ChartRow {
    Kind(MarkerKind),
    Lane(usize),
}

/// What the chart and the table show, and where.
#[derive(Default)]
pub struct MarkerViews {
    /// What the markers are of: the samples selected and the search.
    of: Option<(Selection, String)>,
    rows: Vec<ChartRow>,
    pub bounds: Bounds<Pixels>,
    /// How many pixels of rows are above those shown.
    scrolled: f32,
    pub mouse: Option<Point<Pixels>>,
    /// Where each marker shown is, the last drawn last.
    spots: Vec<(Bounds<Pixels>, usize)>,
    /// Changes whenever the markers to show do.
    generation: u64,
    /// The names to write, and what they depend on.
    laid: Option<Laid>,
    /// Whether to scroll to the selected marker.
    pub reveal: bool,
}

/// What the place of markers in the chart depends on.
#[derive(Debug, Clone, PartialEq)]
struct LayoutKey {
    generation: u64,
    range: (f64, f64),
    width: usize,
    selected: Option<usize>,
    scrolled: f32,
    bounds: Bounds<Pixels>,
}

/// The names of markers, and of rows, as they fit.
struct Laid {
    key: LayoutKey,
    names: Vec<(usize, Point<Pixels>, SharedString)>,
    titles: Vec<(Point<Pixels>, SharedString)>,
    /// Markers too thin to have an inside, with those that touch together.
    thin: Vec<Bounds<Pixels>>,
}

/// Whether a marker at `spot` is drawn as a box without an inside.
fn is_thin(spot: &Bounds<Pixels>) -> bool {
    spot.size.height < ROW && spot.size.width <= px(2.0)
}

fn kind_name(kind: MarkerKind) -> &'static str {
    match kind {
        MarkerKind::Gc => "GC",
        MarkerKind::Trace => "Traced calls",
        MarkerKind::Network => "Network request",
        MarkerKind::Ipc => "IPC message",
        MarkerKind::User => "Marked by the program",
    }
}

/// How long `marker` took, or "" for an instant.
pub fn duration_text(profile: &Profile, marker: &model::Marker) -> String {
    let times = markers::times(profile, marker);
    match marker.end {
        Some(_) if times.end == times.start => String::new(),
        Some(_) => brief_length(times.end - times.start),
        None => format!("{}+", brief_length(times.end - times.start)),
    }
}

/// The colors of a marker: inside, its border and its text.
pub fn colors(theme: &Theme, highlighted: bool) -> (Hsla, Hsla, Hsla) {
    let hsl = |h: f32, s: f32, l: f32| gpui::hsla(h / 360.0, s, l, 1.0);
    match (theme.dark, highlighted) {
        (true, true) => {
            (hsl(208.0, 0.81, 0.52), hsl(208.0, 0.82, 0.58), gpui::rgb(0x0c0c0d).into())
        }
        (true, false) => {
            (hsl(208.0, 0.88, 0.32), hsl(208.0, 0.71, 0.40), gpui::rgb(0xf0f0f4).into())
        }
        (false, true) => (gpui::rgb(0x0060df).into(), gpui::rgb(0x003eaa).into(), gpui::white()),
        (false, false) => (gpui::rgb(0x8ac4ff).into(), gpui::rgb(0x2c77d1).into(), gpui::black()),
    }
}

/// Where each marker is.
pub type Spots = Vec<(Bounds<Pixels>, usize)>;

/// Place the markers of `lane` in a row whose left side and top are `at`,
/// with `columns` pixels of the screen, `scale` to each of the window, for
/// `range`.
pub fn place_lane(
    profile: &Profile,
    lane: &markers::Lane,
    range: &Range<f64>,
    (columns, scale): (usize, f32),
    selected: Option<usize>,
    at: (Pixels, Pixels),
    spots: &mut Spots,
) {
    let (side, top) = at;
    for (columns, marker) in markers::cells(profile, lane, range, columns, selected) {
        let left = side + px(columns.start as f32 / scale);
        let length = px(columns.len() as f32 / scale);
        let times = markers::times(profile, &profile.markers[marker]);
        let bounds = if times.start == times.end {
            // A diamond half as wide as a row.
            area(left - ROW / 4.0, top, ROW / 2.0, ROW)
        } else {
            area(left, top + px(1.0), length.max(px(1.0 / scale)), ROW - px(2.0))
        };
        spots.push((bounds, marker));
    }
}

/// The names to write on markers wide enough, inside `plot`: the marker,
/// where, how wide, and the text, which has the name too if `with_name`.
pub fn names_of(
    profile: &Profile,
    spots: &[(Bounds<Pixels>, usize)],
    plot: &Bounds<Pixels>,
    with_name: bool,
) -> Vec<(usize, Point<Pixels>, f32, String)> {
    let mut names = Vec::new();
    for &(spot, marker) in spots {
        // Names stay in sight when their marker starts before the left.
        let left = spot.left().max(plot.left()) + px(3.0);
        let width = (spot.right().min(plot.right()) - left - px(3.0)).as_f32();
        if spot.size.height == ROW - px(2.0) && width >= 12.0 {
            let text = markers::text(&profile.markers[marker], with_name);
            names.push((marker, point(left, spot.top() - px(1.0)), width, text));
        }
    }
    names
}

/// Thin markers that touch, put together to draw at once.
pub fn merge_thin(spots: &[(Bounds<Pixels>, usize)]) -> Vec<Bounds<Pixels>> {
    let mut thin: Vec<Bounds<Pixels>> = Vec::new();
    for (spot, _) in spots.iter().filter(|(spot, _)| is_thin(spot)) {
        match thin.last_mut() {
            Some(last) if last.top() == spot.top() && last.right() >= spot.left() => {
                last.size.width = last.size.width.max(spot.right() - last.left());
            }
            _ => thin.push(*spot),
        }
    }
    thin
}

/// Draw markers at `spots`, those in `thin` together, and those in
/// `highlighted` apart.
pub fn paint_spots(
    spots: &[(Bounds<Pixels>, usize)],
    thin: &[Bounds<Pixels>],
    highlighted: [Option<usize>; 2],
    theme: &Theme,
    window: &mut Window,
) {
    let (plain, highlight) = (colors(theme, false), colors(theme, true));
    for &run in thin {
        window.paint_quad(fill(run, plain.1));
    }
    for &(spot, marker) in spots {
        let highlighted = highlighted.contains(&Some(marker));
        if is_thin(&spot) && !highlighted {
            continue;
        }
        let (inside, border, _) = if highlighted { highlight } else { plain };
        if spot.size.height == ROW {
            let (x, y, h) = (spot.center().x, spot.top(), ROW.as_f32());
            let corners = [
                point(x - px(h / 4.0), y + px(h / 2.0)),
                point(x, y + px(1.5)),
                point(x + px(h / 4.0), y + px(h / 2.0)),
                point(x, y + px(h - 1.5)),
            ];
            polygon(&corners, inside, window);
            let mut closed = corners.to_vec();
            closed.push(corners[0]);
            line(&closed, 1.0, border, window);
        } else if spot.size.width <= px(2.0) {
            window.paint_quad(fill(spot, border));
        } else {
            window.paint_quad(fill(spot, inside).border_widths(px(1.0)).border_color(border));
        }
    }
}

impl Viewer {
    /// Find the markers to show, if what they depend on changed.
    pub fn update_markers(&mut self, cx: &gpui::App) {
        let search = self.marker_filter.read(cx).text().trim().to_owned();
        let of = (self.state.selection().clone(), search);
        if self.marker_views.of.as_ref() == Some(&of) {
            return;
        }
        let search = Some(of.1.as_str()).filter(|search| !search.is_empty());
        self.markers.update(&self.state, search);
        self.marker_views.of = Some(of);
        self.marker_views.generation += 1;
        let profile = &self.state.profile;
        let mut rows = Vec::new();
        for (i, lane) in self.markers.lanes.iter().enumerate() {
            let kind = profile.markers[lane.markers[0]].kind;
            if !lane.title.is_empty() && !rows.contains(&ChartRow::Kind(kind)) {
                rows.push(ChartRow::Kind(kind));
            }
            rows.push(ChartRow::Lane(i));
        }
        self.marker_views.rows = rows;
    }

    /// Say why there are no markers to show, if there are none.
    fn markers_missing(&self, title: &str, theme: &Theme) -> Option<AnyElement> {
        if !self.markers.rows.is_empty() {
            return None;
        }
        let reason = match () {
            _ if self.state.profile.markers.is_empty() => {
                match self.state.profile.records_markers {
                    true => "This profile has no markers",
                    false => "The profiler, or the format of the file, has no markers",
                }
            }
            _ if self.marker_views.of.as_ref().is_some_and(|of| !of.1.is_empty()) => {
                "No markers match the filter"
            }
            _ if self.timeline.shown().is_some() => "There are no markers in this time",
            _ => "The threads selected have no markers",
        };
        Some(self.render_empty_because(title, reason, theme))
    }

    /// Do `command` to the markers, and return whether it is one for them.
    pub fn run_in_markers(&mut self, command: Command, cx: &gpui::App) -> bool {
        self.update_markers(cx);
        let chart = self.tab == Tab::MarkerChart;
        let rows = self.markers.rows.len();
        let page = self.page();
        let profile = &self.state.profile;
        let cursor = &mut self.markers.cursor;
        match command {
            Command::Down if chart => self.markers.go_to_lane(profile, 1),
            Command::Up if chart => self.markers.go_to_lane(profile, -1),
            Command::NextBox | Command::PreviousBox if chart => {
                self.markers.go_aside(command == Command::NextBox)
            }
            Command::Down => cursor.go(1, rows),
            Command::Up => cursor.go(-1, rows),
            Command::PageDown => cursor.go(page, rows),
            Command::PageUp => cursor.go(-page, rows),
            Command::First => cursor.selected = 0,
            Command::Last => cursor.selected = rows.saturating_sub(1),
            Command::Sort => self.markers.cycle_sort(profile),
            Command::ZoomIntoMarker
            | Command::SelectMarkerTime
            | Command::SelectFromStart
            | Command::SelectFromEnd
            | Command::SelectToStart
            | Command::SelectToEnd => self.use_marker(command),
            Command::UndoTime => {
                self.stale |= self.timeline.undo();
                if !self.stale {
                    self.message = Some("This is all the time there is".into());
                }
            }
            _ => return false,
        }
        self.markers.settle();
        self.marker_views.reveal = true;
        self.show_selected();
        true
    }

    /// Choose the time to show from that of the selected marker.
    fn use_marker(&mut self, command: Command) {
        let Some(marker) = self.markers.selected() else {
            self.message = Some("There is no marker here".into());
            return;
        };
        self.use_marker_time(command, marker);
    }

    /// Choose the time to show from that of `marker`.
    pub fn use_marker_time(&mut self, command: Command, marker: usize) {
        let profile = &self.state.profile;
        let marker = markers::times(profile, &profile.markers[marker]);
        let shown = self.timeline.shown().unwrap_or(profile.range.clone());
        let full = self.timeline.range(&profile.range);
        let range = match command {
            Command::SelectFromStart => marker.start..shown.end,
            Command::SelectFromEnd => marker.end..shown.end,
            Command::SelectToStart => shown.start..marker.start,
            Command::SelectToEnd => shown.start..marker.end,
            _ => marker,
        };
        let range = range.start.max(full.start)..range.end.min(full.end);
        if range.is_empty() {
            self.message = Some("That would leave no time to show".into());
        } else if command == Command::ZoomIntoMarker {
            if self.timeline.zoom_into(&profile.range, &range) {
                self.stale = true;
            } else {
                self.message = Some("This takes all the time shown".into());
            }
        } else {
            self.timeline.select(&profile.range, range.start, range.end);
            self.stale = true;
        }
    }

    fn select_marker(&mut self, marker: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.menu = None;
        self.message = None;
        self.markers.select(marker);
        self.markers.settle();
        cx.notify();
    }

    // The chart

    /// Where time goes in the chart, right of the names of markers.
    fn marker_plot(&self) -> Bounds<Pixels> {
        let b = self.marker_views.bounds;
        let width = (b.size.width - px(LABELS + MARGIN)).max(px(1.0));
        area(b.left() + px(LABELS), b.top(), width, b.size.height)
    }

    /// The marker that the mouse is on in the chart.
    pub fn hovered_marker(&self) -> Option<usize> {
        let mouse =
            self.marker_views.mouse.filter(|_| self.drag.is_none() && self.menu.is_none())?;
        if !self.marker_plot().contains(&mouse) {
            return None;
        }
        let mut spots = self.marker_views.spots.iter().rev();
        spots.find(|(bounds, _)| bounds.contains(&mouse)).map(|&(_, marker)| marker)
    }

    pub fn render_marker_chart(&mut self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        self.update_markers(cx);
        if let Some(missing) = self.markers_missing("The marker chart is empty", &theme) {
            return missing;
        }
        let (viewer, painter) = (cx.entity(), cx.entity());
        div()
            .id("marker-chart")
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
                    this.marker_views.mouse = Some(e.position);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.marker_views.mouse = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::on_marker_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        viewer.update(cx, |this, _| {
                            this.layout_markers(bounds, scale, &theme, window)
                        })
                    },
                    move |bounds, texts: Vec<(Point<Pixels>, Label)>, window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let font = window.text_style().font();
                            painter.read(cx).paint_markers(&theme, window);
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

    /// The top of the row at `index`.
    fn marker_row_top(&self, index: usize) -> Pixels {
        self.marker_views.bounds.top() - px(self.marker_views.scrolled) + ROW * index as f32
    }

    fn scroll_markers(&mut self, pixels: f32) {
        let views = &mut self.marker_views;
        let content = views.rows.len() as f32 * ROW.as_f32();
        let most = (content - views.bounds.size.height.as_f32()).max(0.0);
        views.scrolled = (views.scrolled + pixels).clamp(0.0, most);
    }

    /// Know where markers go in `bounds`, and return the texts to write.
    fn layout_markers(
        &mut self,
        bounds: Bounds<Pixels>,
        scale: f32,
        theme: &Theme,
        window: &Window,
    ) -> Vec<(Point<Pixels>, Label)> {
        self.marker_views.bounds = bounds;
        self.graphs.bounds = bounds;
        self.graphs.scale = scale;
        let selected = self.markers.selected();
        if std::mem::take(&mut self.marker_views.reveal)
            && let Some((lane, _)) = self.markers.place()
        {
            let index = self.marker_views.rows.iter().position(|&r| r == ChartRow::Lane(lane));
            let start = index.unwrap_or(0) as f32 * ROW.as_f32();
            let height = bounds.size.height.as_f32();
            let views = &mut self.marker_views;
            views.scrolled = views.scrolled.max(start + ROW.as_f32() - height).min(start);
        }
        self.scroll_markers(0.0);
        let plot = self.marker_plot();
        let shown = self.timeline.shown().unwrap_or(self.state.profile.range.clone());
        let pixel = (shown.end - shown.start) / plot.size.width.as_f32() as f64;
        let range = shown.start - LABELS as f64 * pixel..shown.end + MARGIN as f64 * pixel;
        let width = (bounds.size.width.as_f32() * scale).round().max(1.0) as usize;
        let key = LayoutKey {
            generation: self.marker_views.generation,
            range: (range.start, range.end),
            width,
            selected,
            scrolled: self.marker_views.scrolled,
            bounds,
        };
        // Only the mouse moved, as it does often: there can be very many.
        if self.marker_views.laid.as_ref().is_none_or(|laid| laid.key != key) {
            let laid = self.lay_out_markers(key, range, scale, window);
            self.marker_views.laid = Some(laid);
        }
        let hovered = self.hovered_marker();
        let laid = self.marker_views.laid.as_ref().unwrap();
        let names = laid.names.iter().map(|(marker, origin, text)| {
            let highlighted = Some(*marker) == selected || Some(*marker) == hovered;
            (*origin, Label::new(text.clone(), colors(theme, highlighted).2).small(10.0))
        });
        let titles = laid
            .titles
            .iter()
            .map(|(origin, text)| (*origin, Label::new(text.clone(), theme.text).small(10.0)));
        names.chain(titles).collect()
    }

    /// Find where the markers shown are, and fit their names.
    fn lay_out_markers(
        &mut self,
        key: LayoutKey,
        range: Range<f64>,
        scale: f32,
        window: &Window,
    ) -> Laid {
        let (bounds, width, selected) = (key.bounds, key.width, key.selected);
        let plot = self.marker_plot();
        let profile = &self.state.profile;
        let font = window.text_style().font();
        let mut spots = Vec::new();
        // The names of markers, and of rows.
        let mut names = Vec::new();
        let mut titles = Vec::new();
        for (index, row) in self.shown_marker_rows() {
            let top = self.marker_row_top(index);
            let lane = match row {
                ChartRow::Kind(kind) => {
                    titles.push((point(plot.left() + px(5.0), top), kind_name(kind).to_owned()));
                    continue;
                }
                ChartRow::Lane(lane) => &self.markers.lanes[lane],
            };
            titles.push((point(bounds.left() + px(5.0), top), lane.title.clone()));
            let first = spots.len();
            let at = (bounds.left(), top);
            place_lane(profile, lane, &range, (width, scale), selected, at, &mut spots);
            let with_name = lane.title.is_empty();
            names.extend(names_of(profile, &spots[first..], &plot, with_name));
        }
        let thin = merge_thin(&spots);
        self.marker_views.spots = spots;
        let names = names.into_iter().filter_map(|(marker, origin, width, text)| {
            Some((marker, origin, fitted(&text, width, &font, window)?))
        });
        let titles = titles.into_iter().filter_map(|(origin, text)| {
            let width = if origin.x > plot.left() { plot.size.width } else { px(LABELS) };
            Some((origin, fitted(&text, width.as_f32() - 10.0, &font, window)?))
        });
        Laid { key, names: names.collect(), titles: titles.collect(), thin }
    }

    /// The rows on the screen, with their indices.
    fn shown_marker_rows(&self) -> Vec<(usize, ChartRow)> {
        let views = &self.marker_views;
        let first = (views.scrolled / ROW.as_f32()) as usize;
        let count = (views.bounds.size.height / ROW) as usize + 2;
        views.rows.iter().copied().enumerate().skip(first).take(count).collect()
    }

    fn paint_markers(&self, theme: &Theme, window: &mut Window) {
        let views = &self.marker_views;
        let bounds = views.bounds;
        let plot = self.marker_plot();
        let separator = theme.odd_row;
        let selected = self.markers.selected();
        let hovered = self.hovered_marker();
        for (index, row) in self.shown_marker_rows() {
            let top = self.marker_row_top(index);
            let row_area = area(bounds.left(), top, bounds.size.width, ROW);
            match row {
                ChartRow::Kind(_) => {
                    window.paint_quad(fill(row_area, theme.kind_row));
                }
                ChartRow::Lane(_) => {
                    let line_area =
                        area(bounds.left(), top + ROW - px(1.0), bounds.size.width, px(1.0));
                    window.paint_quad(fill(line_area, separator));
                }
            }
        }
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            let thin = views.laid.as_ref().map_or(&[][..], |laid| &laid.thin);
            paint_spots(&views.spots, thin, [selected, hovered], theme, window);
        });
        let side = area(plot.left() - px(1.0), bounds.top(), px(1.0), bounds.size.height);
        window.paint_quad(fill(side, theme.border));
    }

    /// Select the marker clicked, and on a double click, zoom into its time.
    pub fn click_marker(&mut self, position: Point<Pixels>, count: usize) {
        self.marker_views.mouse = Some(position);
        let Some(marker) = self.hovered_marker() else { return };
        self.markers.select(marker);
        self.markers.settle();
        if count == 2 {
            self.use_marker(Command::ZoomIntoMarker);
        }
    }

    fn on_marker_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = scroll_delta(e);
        let keys = &e.modifiers;
        let before = self.timeline.selection.clone();
        if keys.control || keys.platform || keys.shift {
            let by = if dy == 0.0 { dx } else { dy };
            let speed = if keys.shift { 0.003 } else { 0.006 };
            let plot = self.marker_plot();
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
    pub fn pan_markers(&mut self, by: Point<Pixels>) {
        self.scroll_markers(-by.y.as_f32());
    }

    // The table

    fn sort_markers(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.markers.set_sort(&self.state.profile, sort);
        self.show_selected();
        cx.notify();
    }

    pub fn render_marker_table(
        &mut self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.update_markers(cx);
        if let Some(missing) = self.markers_missing("The marker table is empty", &theme) {
            return missing;
        }
        let focused = self.focus.is_focused(window);
        let sort = self.markers.sort;
        let title = |id: &'static str, width: Option<f32>, text: &'static str, by: Option<Sort>| {
            let mark = if by == Some(sort) { " ▼" } else { "" };
            div()
                .id(id)
                .map(|this| match width {
                    Some(width) if by != Some(Sort::Name) => {
                        this.w(px(width)).flex_none().justify_end()
                    }
                    Some(width) => this.w(px(width)).flex_none(),
                    None => this.flex_1(),
                })
                .h_full()
                .flex()
                .items_center()
                .px(px(5.0))
                .whitespace_nowrap()
                .child(format!("{text}{mark}"))
                .when_some(by, |this, by| {
                    this.hover(|this| this.bg(theme.hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.sort_markers(by, cx)))
                })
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
            .child(title("start", Some(START), "Start", Some(Sort::Start)))
            .child(separator())
            .child(title("duration", Some(DURATION), "Duration", Some(Sort::Duration)))
            .child(separator())
            .child(title("name", Some(NAME), "Name", Some(Sort::Name)))
            .child(separator())
            .child(title("details", None, "Details", None));
        let rows = self.markers.rows.len();
        let list = self.marker_list.clone();
        let body = div()
            .flex_1()
            .min_h_0()
            .relative()
            .capture_any_mouse_down(cx.listener(Self::on_tree_down))
            .child(
                uniform_list(
                    "markers",
                    rows,
                    cx.processor(move |this, visible: Range<usize>, _, cx| {
                        visible.map(|i| this.render_marker_row(i, &theme, focused, cx)).collect()
                    }),
                )
                .track_scroll(&self.marker_list)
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
            );
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_marker_row(
        &self,
        index: usize,
        theme: &Theme,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(&marker) = self.markers.rows.get(index) else {
            return div().into_any_element();
        };
        let profile = &self.state.profile;
        let m = &profile.markers[marker];
        let selected = index == self.markers.cursor.selected;
        let background = match (selected, focused) {
            (true, true) => theme.focused_row,
            (true, false) => theme.selected_row,
            _ if index % 2 == 1 => theme.odd_row,
            _ => theme.background,
        };
        let inverse = selected && focused;
        let cell = |width: f32, text: String| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().child(text)
        };
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let thread = match m.thread {
            Some(thread) if self.state.selection().threads.len() > 1 => {
                Some(profile.threads[thread].name.clone())
            }
            _ => None,
        };
        div()
            .id(index)
            .flex()
            .items_center()
            .w_full()
            .h(ROW)
            .bg(background)
            .text_color(if inverse { theme.focused_text } else { theme.text })
            .whitespace_nowrap()
            .child(cell(START, brief_length(m.start - profile.range.start)))
            .child(separator())
            .child(cell(DURATION, duration_text(profile, m)))
            .child(separator())
            .child(div().w(px(NAME)).flex_none().px(px(5.0)).truncate().child(m.name.clone()))
            .child(separator())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(5.0))
                    .flex()
                    .gap(px(10.0))
                    .overflow_hidden()
                    .children(m.details.clone().map(|details| div().truncate().child(details)))
                    .children(thread.map(|thread| {
                        div().flex_none().opacity(if inverse { 0.9 } else { 0.6 }).child(thread)
                    })),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.select_marker(marker, window, cx);
                    if e.click_count == 2 {
                        this.run(Command::ZoomIntoMarker, window, cx);
                    }
                }),
            )
            .into_any_element()
    }
}

/// Labels and what they label.
pub type Details = Vec<(String, String)>;

const START: f32 = 80.0;
const DURATION: f32 = 80.0;
const NAME: f32 = 150.0;

impl Viewer {
    /// The tooltip's parts for the marker that the mouse is on: how long it
    /// took, its name, and details with their labels.
    pub fn marker_tooltip(&self) -> Option<(Point<Pixels>, String, String, Details)> {
        let (mouse, marker) = match self.tab {
            Tab::MarkerChart => (self.marker_views.mouse?, self.hovered_marker()?),
            Tab::StackChart => (self.graphs.mouse?, self.hovered_stack_marker()?),
            Tab::NetworkChart => {
                let mouse = self.network.mouse?;
                let Some(marker) = self.hovered_request() else {
                    let (amount, name, details) =
                        self.page_event_details(self.hovered_page_event()?);
                    return Some((mouse, amount, name, details));
                };
                (mouse, marker)
            }
            _ => return None,
        };
        let (amount, name, details) = self.marker_details(marker);
        Some((mouse, amount, name, details))
    }

    /// What there is to say about `marker`: how long it took, its name, and
    /// details with their labels.
    pub fn marker_details(&self, marker: usize) -> (String, String, Details) {
        let profile = &self.state.profile;
        let m = &profile.markers[marker];
        let duration = duration_text(profile, m);
        let amount = if duration.is_empty() { "Instant".into() } else { duration };
        let thread = match m.thread {
            Some(thread) => profile.threads[thread].name.clone(),
            None => "Every thread".into(),
        };
        let mut details = Vec::new();
        details.extend(m.details.clone().map(|details| ("Details".to_owned(), details)));
        details.push(("Start".into(), brief_length(m.start - profile.range.start)));
        details.push(("Thread".into(), thread));
        details.push(("Kind".into(), kind_name(m.kind).into()));
        details.extend(
            m.phases
                .iter()
                .map(|phase| (phase.kind.name().to_owned(), brief_length(phase.end - phase.start))),
        );
        (amount, m.name.clone(), details)
    }
}
