//! The flame graph and the stack chart: their boxes, and what keys and the
//! mouse do to them.

use crate::markers::{Spots, colors, merge_thin, names_of, paint_spots, place_lane};
use crate::paint::area;
use crate::theme::{ROW, Theme};
use crate::timeline::{LABELS, MARGIN};
use crate::viewer::{Drag, Tab, Viewer, scroll_delta};
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, SharedString, TextAlign, TextRun, Window, canvas,
    div, fill, point, prelude::*, px,
};
use model::Color;
use model::commands::Command;
use model::flame::FlameGraph;
use model::markers::{self, Lane};
use model::stack::StackChart;
use model::state::Selection;
use model::{FuncId, NodeId, Profile};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

const TEXT: Pixels = px(10.0);
/// The narrowest text worth drawing.
const LEAST_TEXT: f32 = 12.0;

/// What the columns of the stack chart depend on: the version of the view, the
/// thread, the time and how many columns there are.
type ColumnsKey = (u64, usize, Range<f64>, usize);

/// The columns of each box shown, and its index in the row.
type Columns = Vec<(Range<usize>, usize)>;

/// What the place of markers above the stack chart depends on: their lanes,
/// the time from side to side, the pixels of the screen and of the window,
/// the marker selected and how far it is scrolled.
type MarkersKey = (usize, (f64, f64), usize, Bounds<Pixels>, Option<usize>, f32);

pub struct Graphs {
    pub flame: FlameGraph,
    pub stack: StackChart,
    /// How many pixels there are between the outermost functions and what is
    /// shown, in each graph.
    flame_scrolled: f32,
    stack_scrolled: f32,
    pub bounds: Bounds<Pixels>,
    /// Pixels of the screen in each of the window.
    pub scale: f32,
    pub mouse: Option<Point<Pixels>>,
    /// Whether to scroll to the selected box.
    pub reveal: bool,
    /// By depth, what each column shows.
    columns: HashMap<usize, Rc<Columns>>,
    columns_key: Option<ColumnsKey>,
    /// The lanes of markers above the stack chart, and what they are of.
    marker_lanes: Rc<Vec<Lane>>,
    marker_lanes_of: Option<(Selection, usize)>,
    marker_spots: Spots,
    marker_thin: Vec<Bounds<Pixels>>,
    /// The names to write on markers, as they fit.
    marker_names: Vec<(usize, Point<Pixels>, SharedString)>,
    /// What the place of markers depends on.
    markers_key: Option<MarkersKey>,
    /// The marker clicked in the stack chart.
    pub marker: Option<usize>,
}

/// A box to draw, or several that are a pixel wide and look like one.
pub struct Drawn {
    bounds: Bounds<Pixels>,
    depth: usize,
    /// Pixels of the screen from the left side.
    columns: Range<usize>,
    func: FuncId,
    category: Color,
    highlighted: bool,
}

/// What the mouse is on.
#[derive(Debug, Clone, PartialEq)]
pub struct Hovered {
    pub node: NodeId,
    /// When this call was, in the stack chart.
    pub span: Option<Range<f64>>,
}

impl Graphs {
    pub fn new() -> Self {
        let mut flame = FlameGraph::new();
        flame.flipped = true;
        // As in the Firefox Profiler, markers are not shown at first.
        let mut stack = StackChart::new();
        stack.markers = false;
        Graphs {
            flame,
            stack,
            flame_scrolled: 0.0,
            stack_scrolled: 0.0,
            bounds: Bounds::default(),
            scale: 1.0,
            mouse: None,
            reveal: true,
            columns: HashMap::new(),
            columns_key: None,
            marker_lanes: Rc::default(),
            marker_lanes_of: None,
            marker_spots: Vec::new(),
            marker_thin: Vec::new(),
            marker_names: Vec::new(),
            markers_key: None,
            marker: None,
        }
    }

    /// Where time goes in the stack chart, below the tracks.
    fn plot(&self) -> Bounds<Pixels> {
        let b = self.bounds;
        let width = (b.size.width - px(LABELS + MARGIN)).max(px(1.0));
        area(b.left() + px(LABELS), b.top(), width, b.size.height)
    }

    /// The time from side to side when the plot shows `shown`.
    fn range(&self, shown: &Range<f64>) -> Range<f64> {
        let pixel = (shown.end - shown.start) / self.plot().size.width.as_f32() as f64;
        shown.start - LABELS as f64 * pixel..shown.end + MARGIN as f64 * pixel
    }

    /// How many pixels of the screen are from side to side.
    fn width(&self) -> usize {
        (self.bounds.size.width.as_f32() * self.scale).round().max(1.0) as usize
    }

    fn scrolled(&mut self, tab: Tab) -> &mut f32 {
        if tab == Tab::FlameGraph { &mut self.flame_scrolled } else { &mut self.stack_scrolled }
    }

    fn depths(&self, tab: Tab) -> usize {
        if tab == Tab::FlameGraph { self.flame.rows.len() } else { self.stack.depths() }
    }

    /// Whether the outermost functions are at the bottom.
    fn upwards(&self, tab: Tab) -> bool {
        tab == Tab::FlameGraph && self.flame.flipped
    }

    /// How many pixels markers take above the stack chart.
    fn above(&self, tab: Tab) -> f32 {
        let shown = tab == Tab::StackChart && self.stack.markers;
        if shown { self.marker_lanes.len() as f32 * ROW.as_f32() } else { 0.0 }
    }

    /// Scroll by `pixels` away from the outermost functions, as far as there
    /// is something to show.
    fn scroll(&mut self, tab: Tab, pixels: f32) {
        let content = self.depths(tab) as f32 * ROW.as_f32() + self.above(tab);
        let most = content - self.bounds.size.height.as_f32();
        let scrolled = self.scrolled(tab);
        *scrolled = (*scrolled + pixels).min(most).max(0.0);
    }

    fn show_depth(&mut self, tab: Tab, depth: usize) {
        let start = depth as f32 * ROW.as_f32() + self.above(tab);
        let height = self.bounds.size.height.as_f32();
        let scrolled = self.scrolled(tab);
        *scrolled = scrolled.max(start + ROW.as_f32() - height).min(start);
    }

    /// The top of the row at `depth`.
    fn top(&self, tab: Tab, depth: usize) -> Pixels {
        let start = ROW * depth as f32;
        if self.upwards(tab) {
            self.bounds.bottom() + px(self.flame_scrolled) - start - ROW
        } else {
            let scrolled =
                if tab == Tab::FlameGraph { self.flame_scrolled } else { self.stack_scrolled };
            self.bounds.top() - px(scrolled) + start + px(self.above(tab))
        }
    }

    fn depth_at(&self, tab: Tab, y: Pixels) -> Option<usize> {
        let from_first = y - self.top(tab, 0);
        let depth = if self.upwards(tab) {
            ((ROW - from_first) / ROW).ceil() - 1.0
        } else {
            (from_first / ROW).floor()
        };
        (depth >= 0.0).then_some(depth as usize)
    }

    /// The depths on the screen.
    fn shown_depths(&self, tab: Tab) -> Range<usize> {
        let scrolled =
            if tab == Tab::FlameGraph { self.flame_scrolled } else { self.stack_scrolled };
        let first = ((scrolled - self.above(tab)).max(0.0) / ROW.as_f32()) as usize;
        let count = (self.bounds.size.height / ROW) as usize + 2;
        first..(first + count).min(self.depths(tab))
    }
}

/// Shorten `text` to `width`, if some of it fits.
pub fn fitted(text: &str, width: f32, font: &gpui::Font, window: &Window) -> Option<SharedString> {
    fitted_from(text, width, font, window, gpui::TruncateFrom::End)
}

/// `text` as it fits in `width`, cut at `from`, or `None` if little would be
/// left.
pub fn fitted_from(
    text: &str,
    width: f32,
    font: &gpui::Font,
    window: &Window,
    from: gpui::TruncateFrom,
) -> Option<SharedString> {
    if width < LEAST_TEXT {
        return None;
    }
    let mut wrapper = window.text_system().line_wrapper(font.clone(), TEXT);
    // No letter is so thin that more of them fit.
    let count = text.chars().count();
    let text = match from {
        gpui::TruncateFrom::End => {
            let most = text.char_indices().nth(width as usize).map_or(text.len(), |(i, _)| i);
            &text[..most]
        }
        gpui::TruncateFrom::Start => {
            let skip = count.saturating_sub(width as usize);
            &text[text.char_indices().nth(skip).map_or(text.len(), |(i, _)| i)..]
        }
        gpui::TruncateFrom::Middle => text,
    };
    let (text, _) = wrapper.truncate_line(text.to_owned().into(), px(width), "…", &[], from);
    (text.as_ref() != "…").then_some(text)
}

/// Boxes to draw, with those that look like one put together.
pub struct Boxes {
    pub drawn: Vec<Drawn>,
    bounds: Bounds<Pixels>,
    scale: f32,
    /// The depth and column of the mouse.
    mouse: Option<(usize, usize)>,
    selected: Option<NodeId>,
}

impl Boxes {
    pub fn new(
        bounds: Bounds<Pixels>,
        scale: f32,
        mouse: Option<(usize, usize)>,
        selected: Option<NodeId>,
    ) -> Self {
        Boxes { drawn: Vec::new(), bounds, scale, mouse, selected }
    }

    /// Add the box of `node` at `depth`, whose row has its top at `top`, in
    /// `columns`, pixels of the screen from the left side.
    pub fn add(
        &mut self,
        category: Color,
        depth: usize,
        top: Pixels,
        columns: Range<usize>,
        node: NodeId,
        func: FuncId,
    ) {
        let scale = self.scale;
        let hovered =
            self.mouse.is_some_and(|(row, column)| row == depth && columns.contains(&column));
        let highlighted = hovered || Some(node) == self.selected;
        // There is no space between boxes of a pixel, so those that look the
        // same are one to draw. There can be very many.
        if columns.len() == 1
            && !highlighted
            && let Some(last) = self.drawn.last_mut()
            && (last.depth, last.columns.end) == (depth, columns.start)
            && (last.category, last.highlighted) == (category, false)
            && last.bounds.size.width == px(last.columns.len() as f32 / scale)
        {
            last.columns.end = columns.end;
            last.bounds.size.width = px(last.columns.len() as f32 / scale);
            return;
        }
        let least = if columns.len() > 1 { columns.len() - 1 } else { 1 };
        // Rows start at pixels of the screen too.
        let top = px((top.as_f32() * scale).round() / scale);
        let left = self.bounds.left() + px(columns.start as f32 / scale);
        let size = (px(least as f32 / scale), ROW - px(1.0 / scale));
        let bounds = area(left, top, size.0, size.1);
        self.drawn.push(Drawn { bounds, depth, columns, func, category, highlighted });
    }
}

/// Draw the boxes in `drawn`, inside `bounds`, and return the names to write
/// on them, which need all of the app.
pub fn paint_boxes(
    drawn: Vec<Drawn>,
    bounds: Bounds<Pixels>,
    scale: f32,
    profile: &Profile,
    theme: &Theme,
    window: &mut Window,
) -> Vec<Text> {
    let font = window.text_style().font();
    let mut texts = Vec::new();
    for Drawn { bounds: area, columns, func, category, highlighted, .. } in drawn {
        let (color, text_color) = theme.box_colors(category, highlighted);
        window.paint_quad(fill(area, color));
        if area.size.width == px(columns.len() as f32 / scale) {
            continue;
        }
        // Names stay in sight when their box starts before the left side.
        let left = area.left().max(bounds.left()) + px(3.0);
        let width = (area.right() - left).as_f32();
        let name = &profile.funcs[func as usize].name;
        if let Some(text) = fitted(name, width, &font, window) {
            texts.push(Text { text, origin: point(left, area.top()), color: text_color });
        }
    }
    texts
}

impl Viewer {
    /// The time that the views show.
    fn shown_time(&self) -> Range<f64> {
        self.timeline.shown().unwrap_or_else(|| self.state.profile.range.clone())
    }

    /// The thread of the stack chart: the first selected that did something.
    pub fn chart_thread(&self) -> usize {
        let threads = &self.state.selection().threads;
        let busy = |&&thread: &&usize| self.state.profile.threads[thread].total() > 0.0;
        threads.iter().find(busy).or(threads.first()).copied().unwrap_or(0)
    }

    /// Know which call node is selected in graphs: the one in the tree, or if
    /// it is inverted, one that it stands for.
    pub fn update_path(&mut self) {
        let selected = self.tree.selected_path();
        if !self.tree.is_inverted() {
            self.path = selected;
        } else if !(self.path.len() >= selected.len()
            && self.path.iter().rev().zip(&selected).all(|(a, b)| a == b))
        {
            let func = selected.first().copied();
            let node = func.and_then(|func| self.state.main_node(func));
            self.path = node.map_or(Vec::new(), |node| self.state.view.nodes.items(node));
        }
    }

    pub fn graph_node(&self) -> Option<NodeId> {
        self.state.nearest_node(&self.path)
    }

    /// Select `node`, of the graphs, in all views.
    pub fn select_node(&mut self, node: NodeId) {
        self.path = self.state.view.nodes.items(node);
        let mut path: Vec<FuncId> = self.path.clone();
        if self.tree.is_inverted() {
            path.reverse();
        }
        self.tree.select_path(&self.state, &path);
        self.changed_selection();
    }

    fn update_stack(&mut self) {
        if self.state.profile.threads.is_empty() || !self.state.profile.is_timed() {
            return;
        }
        let of = (self.state.selection().clone(), self.chart_thread());
        if self.graphs.stack.markers && self.graphs.marker_lanes_of.as_ref() != Some(&of) {
            self.graphs.marker_lanes = markers::lanes_of_thread(&self.state, of.1).into();
            self.graphs.marker_lanes_of = Some(of);
        }
        let scale = self.graphs.scale;
        let width = (self.graphs.plot().size.width.as_f32() * scale).max(1.0) as usize;
        self.graphs.stack.set_width(width);
        self.graphs.stack.update(&self.state, self.chart_thread(), self.shown_time());
    }

    /// Select in the graph shown what is selected in other views.
    fn follow_selection(&mut self) {
        let node = self.graph_node();
        if self.tab == Tab::FlameGraph {
            if self.graphs.flame.selected != node {
                self.graphs.flame.select(&self.state, node);
            }
            self.graphs.flame.update(&self.state);
        } else {
            self.update_stack();
            if let Some(node) = node.filter(|&node| self.graphs.stack.node() != Some(node)) {
                self.graphs.stack.select(&self.state, node);
            }
        }
    }

    /// Do `command` in the graph shown, and return whether it is one for it.
    pub fn run_in_graph(&mut self, command: Command) -> bool {
        self.follow_selection();
        let flame = self.tab == Tab::FlameGraph;
        let page = ((self.graphs.bounds.size.height / ROW) as usize).max(2) - 1;
        let (steps, down) = match command {
            Command::Down => (1, true),
            Command::Up => (1, false),
            Command::PageDown => (page, true),
            Command::PageUp => (page, false),
            Command::Last => (usize::MAX, true),
            Command::First => (usize::MAX, false),
            _ => (0, true),
        };
        let Graphs { flame: graph, stack, .. } = &mut self.graphs;
        let problem = match command {
            _ if steps > 0 && flame => {
                let deeper = down != graph.flipped;
                for _ in 0..steps {
                    if !graph.go_deeper(&self.state, deeper) {
                        break;
                    }
                }
                None
            }
            _ if steps > 0 => {
                let steps = steps.min(stack.depths()) as isize;
                stack.go_deeper(if down { steps } else { -steps });
                None
            }
            Command::NextBox | Command::PreviousBox => {
                let forward = command == Command::NextBox;
                if flame {
                    graph.go_aside(&self.state, forward);
                } else {
                    stack.go_aside(forward);
                }
                None
            }
            Command::ZoomIn => (!graph.zoom_in()).then_some("This already takes all the width"),
            Command::ZoomOut => (!graph.zoom_out(&self.state)).then_some("This is the whole graph"),
            Command::ResetZoom => (!graph.reset_zoom()).then_some("This is the whole graph"),
            Command::ZoomBack => (!graph.go_back(false)).then_some("There is no earlier zoom"),
            Command::ZoomForward => (!graph.go_back(true)).then_some("There is no later zoom"),
            Command::Flip => {
                graph.flipped = !graph.flipped;
                None
            }
            Command::ZoomIntoBox => match stack.span() {
                Some(span) => {
                    let zoomed = self.timeline.zoom_into(&self.state.profile.range, &span);
                    self.stale |= zoomed;
                    (!zoomed).then_some("This takes all the time shown")
                }
                None => Some("There is no call here"),
            },
            Command::UndoTime => {
                self.stale |= self.timeline.undo();
                (!self.stale).then_some("This is all the time there is")
            }
            Command::ChartMarkers if !flame => {
                stack.markers = !stack.markers;
                None
            }
            _ => return false,
        };
        self.message = problem.map(str::to_owned);
        let selected = if flame { self.graphs.flame.selected } else { self.graphs.stack.node() };
        if let Some(node) = selected.filter(|&node| self.graph_node() != Some(node)) {
            self.select_node(node);
        }
        self.graphs.reveal = true;
        true
    }

    /// What is at `position` of the graph shown.
    pub fn hovered(&self, position: Point<Pixels>) -> Option<Hovered> {
        let graphs = &self.graphs;
        if !graphs.bounds.contains(&position) {
            return None;
        }
        let depth = graphs.depth_at(self.tab, position.y)?;
        let x = ((position.x - graphs.bounds.left()).as_f32() * graphs.scale) as usize;
        if self.tab == Tab::FlameGraph {
            let node = graphs.flame.at(depth, x / 2)?;
            return Some(Hovered { node, span: None });
        }
        if self.hovered_stack_marker().is_some() {
            return None;
        }
        let (_, thread, range, _) = graphs.columns_key.as_ref()?;
        if *thread != self.chart_thread() {
            return None;
        }
        let pixel = (range.end - range.start) / graphs.width() as f64;
        let time = range.start + (x as f64 + 0.5) * pixel;
        let limits = self.timeline.range(&self.state.profile.range);
        let span = limits.contains(&time).then(|| graphs.stack.chart().at(depth, time))??;
        Some(Hovered { node: span.node, span: Some(span.start..span.end) })
    }

    /// Find what to draw at `bounds`.
    fn layout_graph(&mut self, bounds: Bounds<Pixels>, scale: f32, window: &Window) -> Vec<Drawn> {
        self.graphs.bounds = bounds;
        self.graphs.scale = scale;
        let tab = self.tab;
        if tab == Tab::FlameGraph {
            // Its columns are as narrow as a box can be: one pixel, and one to
            // tell it from the next.
            self.graphs.flame.set_width((self.graphs.width() / 2).max(1));
            self.follow_selection();
        } else {
            self.update_stack();
        }
        if std::mem::take(&mut self.graphs.reveal) && !self.path.is_empty() {
            self.graphs.show_depth(tab, self.path.len() - 1);
        }
        self.graphs.scroll(tab, 0.0);

        let selected = self.graph_node();
        let depths = self.graphs.shown_depths(tab);
        let mouse = self.graphs.mouse.filter(|_| self.drag.is_none() && self.menu.is_none());
        let mouse = mouse.filter(|mouse| bounds.contains(mouse)).and_then(|mouse| {
            let column = ((mouse.x - bounds.left()).as_f32() * scale) as usize;
            Some((self.graphs.depth_at(tab, mouse.y)?, column))
        });
        let mut boxes = Boxes::new(bounds, scale, mouse, selected);
        let (profile, view) = (&self.state.profile, &self.state.view);
        let mut draw = |graphs: &Graphs, depth: usize, columns: Range<usize>, node: NodeId| {
            let (func, color) = (view.func(node), profile.category(view.category(node)).color);
            boxes.add(color, depth, graphs.top(tab, depth), columns, node, func);
        };
        if tab == Tab::FlameGraph {
            for depth in depths {
                for cell in &self.graphs.flame.rows[depth] {
                    draw(&self.graphs, depth, cell.start * 2..cell.end * 2, cell.node);
                }
            }
            return boxes.drawn;
        }
        let range = self.graphs.range(&self.shown_time());
        let width = self.graphs.width();
        let key = (self.state.version(), self.chart_thread(), range.clone(), width);
        if self.graphs.columns_key.as_ref() != Some(&key) {
            self.graphs.columns.clear();
            self.graphs.columns_key = Some(key);
        }
        // There is nothing outside of the time zoomed into.
        let limits = self.timeline.range(&self.state.profile.range);
        let column = |time: f64| {
            let share = (time - range.start) / (range.end - range.start);
            (share * width as f64).clamp(0.0, width as f64).round() as usize
        };
        let limits = column(limits.start)..column(limits.end);
        let lanes = Rc::as_ptr(&self.graphs.marker_lanes) as usize;
        let scrolled = self.graphs.stack_scrolled;
        let key = (lanes, (range.start, range.end), width, bounds, self.graphs.marker, scrolled);
        let changed = self.graphs.markers_key.as_ref() != Some(&key);
        if !self.graphs.stack.markers {
            self.graphs.marker_spots.clear();
            self.graphs.markers_key = None;
        } else if changed {
            self.graphs.markers_key = Some(key);
            let mut spots = Vec::new();
            let lanes = self.graphs.marker_lanes.clone();
            for (i, lane) in lanes.iter().enumerate() {
                let top = bounds.top() - px(self.graphs.stack_scrolled) + ROW * i as f32;
                if top + ROW >= bounds.top() && top < bounds.bottom() {
                    let at = (bounds.left(), top);
                    let profile = &self.state.profile;
                    let marker = self.graphs.marker;
                    place_lane(profile, lane, &range, (width, scale), marker, at, &mut spots);
                }
            }
            self.graphs.marker_thin = merge_thin(&spots);
            let plot = self.graphs.plot();
            let font = window.text_style().font();
            let names = names_of(&self.state.profile, &spots, &plot, true);
            let names = names.into_iter().filter_map(|(marker, origin, width, text)| {
                Some((marker, origin, fitted(&text, width, &font, window)?))
            });
            self.graphs.marker_names = names.collect();
            self.graphs.marker_spots = spots;
        }
        for depth in depths {
            let chart = self.graphs.stack.chart();
            let columns = self.graphs.columns.entry(depth);
            let columns = columns.or_insert_with(|| chart.columns(depth, &range, width).into());
            for (columns, index) in columns.clone().iter() {
                let columns = columns.start.max(limits.start)..columns.end.min(limits.end);
                if !columns.is_empty() {
                    let node = self.graphs.stack.chart().rows[depth][*index].node;
                    draw(&self.graphs, depth, columns, node);
                }
            }
        }
        boxes.drawn
    }

    pub fn render_graph(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.state.tree.weight == 0.0 {
            let name = if self.tab == Tab::FlameGraph { "flame graph" } else { "stack chart" };
            return self.render_empty(&format!("The {name} is empty"), &theme);
        }
        let stack = self.tab == Tab::StackChart;
        if stack && !self.state.profile.is_timed() {
            return self.render_empty_because(
                "The stack chart is empty",
                "Nobody knows when these samples were",
                &theme,
            );
        }
        let (viewer, painter) = (cx.entity(), cx.entity());
        div()
            .id("graph")
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_graph_down))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.menu = None;
                    if let Some(hovered) = this.hovered(e.position) {
                        this.select_box(&hovered, e.position);
                        this.open_menu(e.position);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    this.graphs.mouse = Some(e.position);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.graphs.mouse = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::on_graph_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        viewer.update(cx, |this, _| this.layout_graph(bounds, scale, window))
                    },
                    move |bounds, drawn, window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let viewer = painter.read(cx);
                            let plot = viewer.graphs.plot();
                            let profile = &viewer.state.profile;
                            let scale = viewer.graphs.scale;
                            let texts = paint_boxes(drawn, bounds, scale, profile, &theme, window);
                            let mut names = Vec::new();
                            if stack {
                                for x in [plot.left() - px(1.0), plot.right()] {
                                    let side = area(x, bounds.top(), px(1.0), bounds.size.height);
                                    window.paint_quad(fill(side, theme.border));
                                }
                                names = viewer.paint_chart_markers(&theme, window);
                            }
                            for text in texts {
                                text.paint(window, cx);
                            }
                            window.with_content_mask(
                                Some(ContentMask { bounds: plot }),
                                |window| {
                                    for name in names {
                                        name.paint(window, cx);
                                    }
                                },
                            );
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    /// The marker that the mouse is on above the stack chart.
    pub fn hovered_stack_marker(&self) -> Option<usize> {
        let mouse = self.graphs.mouse.filter(|_| self.drag.is_none() && self.menu.is_none())?;
        if self.tab != Tab::StackChart || !self.graphs.plot().contains(&mouse) {
            return None;
        }
        let mut spots = self.graphs.marker_spots.iter().rev();
        spots.find(|(spot, _)| spot.contains(&mouse)).map(|&(_, marker)| marker)
    }

    /// Draw the markers above the stack chart, and return their names to
    /// write.
    fn paint_chart_markers(&self, theme: &Theme, window: &mut Window) -> Vec<Text> {
        let graphs = &self.graphs;
        if !graphs.stack.markers || graphs.marker_lanes.is_empty() {
            return Vec::new();
        }
        let plot = graphs.plot();
        let bottom = graphs.bounds.top() - px(graphs.stack_scrolled) + px(graphs.above(self.tab));
        let line = area(graphs.bounds.left(), bottom - px(1.0), graphs.bounds.size.width, px(1.0));
        window.paint_quad(fill(line, theme.border));
        let highlighted = [graphs.marker, self.hovered_stack_marker()];
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            paint_spots(&graphs.marker_spots, &graphs.marker_thin, highlighted, theme, window);
        });
        let names = graphs.marker_names.iter().map(|(marker, origin, text)| {
            let color = colors(theme, highlighted.contains(&Some(*marker))).2;
            Text { text: text.clone(), origin: *origin, color }
        });
        names.collect()
    }

    /// Select the box that is at `position`.
    fn select_box(&mut self, hovered: &Hovered, position: Point<Pixels>) {
        self.message = None;
        if self.tab == Tab::StackChart
            && let Some(span) = &hovered.span
        {
            // Among the calls of this node, this one.
            self.graphs.stack.depth = self.graphs.depth_at(self.tab, position.y).unwrap_or(0);
            let shown = self.shown_time();
            let (start, end) = (span.start.max(shown.start), span.end.min(shown.end));
            self.graphs.stack.time = (start + end) / 2.0;
        }
        if self.graph_node() != Some(hovered.node) {
            self.select_node(hovered.node);
        }
    }

    // The mouse

    fn on_graph_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.menu = None;
        self.drag = Some(Drag::Graph { last: e.position, moved: false });
        cx.notify();
    }

    /// It was a click, and not a drag.
    pub fn click_graph_box(&mut self, position: Point<Pixels>, count: usize) {
        self.refresh();
        self.graphs.mouse = Some(position);
        if let Some(marker) = self.hovered_stack_marker() {
            self.graphs.marker = Some(marker);
            if count == 2 {
                self.use_marker_time(Command::ZoomIntoMarker, marker);
            }
            return;
        }
        let Some(hovered) = self.hovered(position) else { return };
        self.select_box(&hovered, position);
        // What is selected can already be seen.
        self.graphs.reveal = false;
        if count == 2 {
            let flame = self.tab == Tab::FlameGraph;
            self.run_in_graph(if flame { Command::ZoomIn } else { Command::ZoomIntoBox });
        }
    }

    /// Move what the graph shows along with the mouse.
    pub fn pan_graph(&mut self, by: Point<Pixels>) {
        let upwards = self.graphs.upwards(self.tab);
        let dy = by.y.as_f32();
        if self.tab == Tab::MarkerChart {
            self.pan_markers(by);
        } else if self.tab == Tab::NetworkChart {
            self.pan_requests(by);
        } else {
            self.graphs.scroll(self.tab, if upwards { dy } else { -dy });
        }
        if matches!(self.tab, Tab::StackChart | Tab::MarkerChart | Tab::NetworkChart)
            && let Some(selection) = &self.timeline.selection
        {
            let width = self.graphs.plot().size.width.as_f32() as f64;
            let pixel = (selection.end - selection.start) / width;
            let start = selection.start - by.x.as_f32() as f64 * pixel;
            self.timeline.move_selection(&self.state.profile.range, start);
        }
    }

    fn on_graph_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = scroll_delta(e);
        let keys = &e.modifiers;
        let before = self.timeline.selection.clone();
        if self.tab == Tab::StackChart && (keys.control || keys.platform || keys.shift) {
            // Some systems turn the wheel sideways with Shift.
            let by = if dy == 0.0 { dx } else { dy };
            let speed = if keys.shift { 0.003 } else { 0.006 };
            let plot = self.graphs.plot();
            let center = ((e.position.x - plot.left()) / plot.size.width).clamp(0.0, 1.0) as f64;
            let factor = (-by as f64 * speed).exp();
            self.timeline.scale_selection(&self.state.profile.range, center, factor);
        } else {
            self.pan_graph(point(px(dx), px(dy)));
        }
        self.stale |= self.timeline.selection != before;
        cx.notify();
    }
}

/// Text to draw over boxes.
pub struct Text {
    text: SharedString,
    origin: Point<Pixels>,
    color: Hsla,
}

impl Text {
    pub fn paint(&self, window: &mut Window, cx: &mut App) {
        let run = TextRun {
            len: self.text.len(),
            font: window.text_style().font(),
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(self.text.clone(), TEXT, &[run], None);
        let _ = line.paint(self.origin, ROW - px(1.0), TextAlign::Left, None, window, cx);
    }
}
