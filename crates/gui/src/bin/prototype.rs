//! A prototype to see whether GPUI suits the GUI: a timeline, a call tree, a
//! flame graph and a stack chart of a made-up profile.
//!
//! Usage: prototype [--samples N] [--threads N] [--tab tree|flame|stack] [--bench]
//!                  [--frames N]
//!
//! `--bench` zooms and pans by itself, prints how long frames took, and exits.

use gpui::{
    App, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, TextAlign,
    TextRun, TitlebarOptions, Window, WindowOptions, canvas, div, fill, font, point, prelude::*,
    px, rgb, size, uniform_list,
};
use gpui_platform::application;
use model::layout::{Chart, activity};
use model::tree::CallTree;
use model::view::{View, ViewOptions};
use model::{NodeId, Profile, synthetic};
use std::cell::{Cell, OnceCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

const ROW: f32 = 16.0;
const TRACK: f32 = 32.0;
const LABEL: f32 = 120.0;
const FONT: &str = "DejaVu Sans";
const FONT_SIZE: f32 = 11.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Tree,
    Flame,
    Stack,
}

struct Options {
    samples: usize,
    threads: usize,
    tab: Tab,
    bench: bool,
    frames: usize,
}

impl Options {
    fn parse() -> Result<Self, String> {
        let mut options =
            Options { samples: 200_000, threads: 4, tab: Tab::Tree, bench: false, frames: 600 };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or(format!("{arg} needs a value"));
            match arg.as_str() {
                "--samples" => options.samples = number(&value()?)?,
                "--threads" => options.threads = number(&value()?)?,
                "--frames" => options.frames = number(&value()?)?,
                "--bench" => options.bench = true,
                "--tab" => {
                    options.tab = match value()?.as_str() {
                        "tree" => Tab::Tree,
                        "flame" => Tab::Flame,
                        "stack" => Tab::Stack,
                        other => return Err(format!("no such tab: {other}")),
                    }
                }
                _ => return Err(format!("unknown argument: {arg}")),
            }
        }
        Ok(options)
    }
}

fn number(text: &str) -> Result<usize, String> {
    text.parse().ok().filter(|&n| n > 0).ok_or(format!("not a positive number: {text}"))
}

#[derive(Default)]
struct Bench {
    frames: usize,
    /// Time to count samples and lay out the flame graph, in each frame.
    updates: Vec<Duration>,
    last: Option<Instant>,
    intervals: Vec<Duration>,
    /// Time to compute the layout and to paint the chart, in each frame.
    paint: Rc<Cell<Duration>>,
    paints: Vec<Duration>,
    /// Boxes drawn in the last frame, and in all of them.
    drawn: Rc<Cell<usize>>,
    all_drawn: usize,
    boxes: usize,
}

struct Viewer {
    profile: Rc<Profile>,
    nodes: Rc<View>,
    /// Made when first shown.
    stack_charts: Vec<OnceCell<Rc<Chart>>>,
    activity: Vec<Rc<Vec<f32>>>,
    thread: usize,
    tab: Tab,
    /// The time range that every view shows.
    view: Range<f64>,
    tree: CallTree,
    flame: Rc<Chart>,
    expanded: HashSet<NodeId>,
    rows: Vec<(NodeId, usize)>,
    selected: Option<NodeId>,
    hovered: Option<NodeId>,
    scroll_y: f32,
    /// Where a selection of time began, and where it is now.
    drag: Option<(f64, f64)>,
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    bench: Option<Bench>,
}

impl Viewer {
    fn new(
        profile: Profile,
        options: &Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let started = Instant::now();
        let stack_charts = vec![OnceCell::new(); profile.threads.len()];
        let nodes = Rc::new(View::new(&profile, &ViewOptions::default()));
        let activity = profile
            .threads
            .iter()
            .map(|t| Rc::new(activity(&profile, t, &profile.range, 2000)))
            .collect();
        let view = profile.range.clone();
        let tree = CallTree::new(&profile, &nodes, &[0], Some(&view));
        let mut viewer = Viewer {
            flame: Rc::default(),
            nodes,
            profile: Rc::new(profile),
            stack_charts,
            activity,
            thread: 0,
            tab: options.tab,
            view,
            tree,
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            hovered: None,
            scroll_y: 0.0,
            drag: None,
            timeline_bounds: Rc::default(),
            chart_bounds: Rc::default(),
            focus,
            bench: options.bench.then(|| Bench { frames: options.frames, ..Bench::default() }),
        };
        viewer.expand_hot_path();
        viewer.update_samples();
        eprintln!("made the views in {:.0?}", started.elapsed());
        viewer
    }

    fn expand_hot_path(&mut self) {
        let mut next = self.tree.children(None).first().copied();
        while let Some(stack) = next {
            self.expanded.insert(stack);
            next = self.tree.children(Some(stack)).first().copied();
        }
    }

    fn update_rows(&mut self) {
        self.rows.clear();
        let mut pending: Vec<_> =
            self.tree.children(None).into_iter().rev().map(|stack| (stack, 0)).collect();
        while let Some((stack, depth)) = pending.pop() {
            self.rows.push((stack, depth));
            if self.expanded.contains(&stack) {
                let children = self.tree.children(Some(stack)).into_iter().rev();
                pending.extend(children.map(|child| (child, depth + 1)));
            }
        }
    }

    /// Count the samples again, after a change of thread or time.
    fn update_samples(&mut self) {
        // The stack chart doesn't show counts.
        if self.tab == Tab::Stack {
            return;
        }
        self.tree = CallTree::new(&self.profile, &self.nodes, &[self.thread], Some(&self.view));
        if self.tab == Tab::Flame {
            // Leave out what is narrower than half a pixel.
            let width = self.chart_bounds.get().size.width.as_f32().max(1000.0) as f64;
            let least = self.tree.weight / width / 2.0;
            self.flame = Rc::new(Chart::flame_graph(&self.tree, least));
        } else {
            self.update_rows();
        }
    }

    fn set_view(&mut self, start: f64, end: f64) {
        let full = &self.profile.range;
        let length = (end - start).clamp(1.0, full.end - full.start);
        let start = start.clamp(full.start, full.end - length);
        self.view = start..start + length;
        self.update_samples();
    }

    fn chart(&self) -> (Rc<Chart>, Range<f64>) {
        match self.tab {
            Tab::Flame => (self.flame.clone(), 0.0..self.tree.weight.max(1.0)),
            _ => {
                let chart = self.stack_charts[self.thread].get_or_init(|| {
                    let thread = &self.profile.threads[self.thread];
                    Rc::new(Chart::stack_chart(&self.profile, &self.nodes, thread))
                });
                (chart.clone(), self.view.clone())
            }
        }
    }

    fn timeline_time(&self, position: Point<Pixels>) -> f64 {
        let bounds = self.timeline_bounds.get();
        let width = bounds.size.width.as_f32() - LABEL;
        let x = (position.x - bounds.origin.x).as_f32() - LABEL;
        let full = &self.profile.range;
        full.start + (x / width).clamp(0.0, 1.0) as f64 * (full.end - full.start)
    }

    fn on_timeline_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let y = (e.position.y - self.timeline_bounds.get().origin.y).as_f32();
        self.thread = ((y / TRACK) as usize).min(self.profile.threads.len() - 1);
        let time = self.timeline_time(e.position);
        self.drag = Some((time, time));
        self.update_samples();
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((a, b)) = self.drag.take() {
            let full = self.profile.range.clone();
            let pixel = (full.end - full.start) / 1000.0;
            if (a - b).abs() > pixel {
                self.set_view(a.min(b), a.max(b));
            }
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((start, _)) = self.drag {
            self.drag = Some((start, self.timeline_time(e.position)));
            cx.notify();
            return;
        }
        let bounds = self.chart_bounds.get();
        let hovered = if self.tab != Tab::Tree && bounds.contains(&e.position) {
            let (chart, range) = self.chart();
            let x = (e.position.x - bounds.origin.x) / bounds.size.width;
            let y = (e.position.y - bounds.origin.y).as_f32() + self.scroll_y;
            let position = range.start + x as f64 * (range.end - range.start);
            chart.at((y / ROW) as usize, position).map(|span| span.node)
        } else {
            None
        };
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    /// Scroll, zoom with Control, or pan sideways, as the Firefox Profiler does.
    fn on_chart_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = match e.delta {
            ScrollDelta::Pixels(p) => (p.x.as_f32(), p.y.as_f32()),
            ScrollDelta::Lines(p) => (p.x * 3.0 * ROW, p.y * 3.0 * ROW),
        };
        let bounds = self.chart_bounds.get();
        let width = bounds.size.width.as_f32().max(1.0);
        let length = self.view.end - self.view.start;
        if e.modifiers.control && self.tab == Tab::Stack {
            let at = ((e.position.x - bounds.origin.x).as_f32() / width) as f64;
            let center = self.view.start + at * length;
            let length = length * (1.0 - dy as f64 * 0.005).clamp(0.5, 2.0);
            self.set_view(center - at * length, center + (1.0 - at) * length);
        } else {
            if dx != 0.0 && self.tab == Tab::Stack {
                let by = -(dx / width) as f64 * length;
                self.set_view(self.view.start + by, self.view.end + by);
            }
            let height = self.chart().0.rows.len() as f32 * ROW;
            let most = (height - bounds.size.height.as_f32()).max(0.0);
            self.scroll_y = (self.scroll_y - dy).clamp(0.0, most);
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "1" => self.set_tab(Tab::Tree),
            "2" => self.set_tab(Tab::Flame),
            "4" => self.set_tab(Tab::Stack),
            "backspace" => self.set_view(self.profile.range.start, self.profile.range.end),
            "q" => cx.quit(),
            _ => return,
        }
        cx.notify();
    }

    fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.scroll_y = 0.0;
        self.hovered = None;
        self.update_samples();
    }

    /// Record the frame before this one, and move the view for the next.
    fn bench_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut bench) = self.bench.take() else { return };
        let now = Instant::now();
        if let Some(last) = bench.last.replace(now) {
            bench.intervals.push(now - last);
            bench.paints.push(bench.paint.get());
            bench.all_drawn += bench.drawn.get();
        }
        let frame = bench.intervals.len();
        if frame >= bench.frames {
            bench.report(self, window);
            cx.quit();
            return;
        }
        // Zoom in and out around a moving point, always with much to draw.
        let full = self.profile.range.end - self.profile.range.start;
        let phase = frame as f64 / bench.frames as f64 * std::f64::consts::TAU;
        let length = full * (0.75 + 0.25 * (phase * 4.0).cos());
        let start = (full - length) * (0.5 + 0.5 * phase.sin());
        let started = Instant::now();
        self.set_view(start, start + length);
        bench.updates.push(started.elapsed());
        bench.boxes += boxes_in(&self.chart().0, &self.view);
        self.bench = Some(bench);
        window.request_animation_frame();
    }

    fn render_timeline(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let names: Vec<SharedString> =
            self.profile.threads.iter().map(|t| t.name.clone().into()).collect();
        let (activity, thread) = (self.activity.clone(), self.thread);
        let (full, view) = (self.profile.range.clone(), self.view.clone());
        let drag = self.drag.map(|(a, b)| a.min(b)..a.max(b));
        let shared = self.timeline_bounds.clone();
        let height = px(TRACK * self.profile.threads.len() as f32);
        div()
            .id("timeline")
            .h(height)
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(rgb(0xd7d7db))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_timeline_down))
            .child(
                canvas(
                    move |bounds, _, _| shared.set(bounds),
                    move |bounds, _, window, cx| {
                        let left = bounds.origin.x + px(LABEL);
                        let width = bounds.size.width - px(LABEL);
                        let x = |time: f64| {
                            left + width * ((time - full.start) / (full.end - full.start)) as f32
                        };
                        for (i, (name, busy)) in names.iter().zip(&activity).enumerate() {
                            let top = bounds.origin.y + px(i as f32 * TRACK);
                            let track = |x: Pixels, w: Pixels| {
                                Bounds::new(point(x, top), size(w, px(TRACK - 1.0)))
                            };
                            let label = if i == thread { 0xcce4ff } else { 0xf9f9fa };
                            window.paint_quad(fill(track(bounds.origin.x, px(LABEL)), rgb(label)));
                            text(name, point(bounds.origin.x + px(8.0), top + px(8.0)), window, cx);
                            let columns = width.as_f32().max(1.0) as usize;
                            for column in 0..columns {
                                let bins = column * busy.len() / columns
                                    ..((column + 1) * busy.len()).div_ceil(columns);
                                let part = &busy[bins];
                                let level = part.iter().sum::<f32>() / part.len() as f32;
                                let h = px(level * (TRACK - 4.0));
                                let origin =
                                    point(left + px(column as f32), top + px(TRACK - 1.0) - h);
                                let bar = Bounds::new(origin, size(px(1.0), h));
                                window.paint_quad(fill(bar, rgb(0x4b9fea)));
                            }
                        }
                        let mut shade = |range: Range<f64>, color: Hsla| {
                            let (start, end) = (x(range.start), x(range.end));
                            let origin = point(start, bounds.origin.y);
                            let area = Bounds::new(origin, size(end - start, bounds.size.height));
                            window.paint_quad(fill(area, color));
                        };
                        let grey = Hsla { a: 0.15, ..rgb(0x0c0c0d).into() };
                        shade(full.start..view.start, grey);
                        shade(view.end..full.end, grey);
                        if let Some(drag) = drag {
                            shade(drag, Hsla { a: 0.25, ..rgb(0x0a84ff).into() });
                        }
                    },
                )
                .size_full(),
            )
    }

    fn render_chart(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (chart, range) = self.chart();
        let (profile, nodes) = (self.profile.clone(), self.nodes.clone());
        let (hovered, scroll) = (self.hovered, self.scroll_y);
        let shared = self.chart_bounds.clone();
        let timer = self.bench.as_ref().map(|b| (b.paint.clone(), b.drawn.clone()));
        div()
            .id("chart")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_scroll(cx.listener(Self::on_chart_scroll))
            .child(
                canvas(
                    move |bounds, _, _| shared.set(bounds),
                    move |bounds, _, window, cx| {
                        let started = Instant::now();
                        let count = paint_chart(
                            &profile, &nodes, &chart, &range, hovered, scroll, bounds, window, cx,
                        );
                        if let Some((timer, drawn)) = timer {
                            timer.set(started.elapsed());
                            drawn.set(count);
                        }
                    },
                )
                .size_full(),
            )
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        uniform_list(
            "tree",
            self.rows.len(),
            cx.processor(|this, visible: Range<usize>, _, cx| {
                let mut lines = Vec::new();
                for i in visible {
                    let (stack, depth) = this.rows[i];
                    let total = this.tree.total[stack as usize];
                    let own = this.tree.own[stack as usize];
                    let func = this.nodes.func(stack);
                    let name = this.profile.funcs[func as usize].name.clone();
                    let arrow = match () {
                        _ if !this.tree.has_children(stack) => "",
                        _ if this.expanded.contains(&stack) => "▼",
                        _ => "▶",
                    };
                    let background = if this.selected == Some(stack) {
                        rgb(0xcce4ff)
                    } else if i % 2 == 1 {
                        rgb(0xf5f5f7)
                    } else {
                        rgb(0xffffff)
                    };
                    let percent = 100.0 * total / this.tree.weight.max(1.0);
                    let cell = |width: f32, text: String| {
                        div().w(px(width)).flex_none().text_right().child(text)
                    };
                    lines.push(
                        div()
                            .id(i)
                            .flex()
                            .items_center()
                            .h(px(ROW))
                            .bg(background)
                            .child(cell(56.0, format!("{percent:.1}%")))
                            .child(cell(72.0, total.to_string()))
                            .child(cell(72.0, if own > 0.0 { own.to_string() } else { "—".into() }))
                            .child(div().w(px(16.0 + 10.0 * depth as f32)).flex_none())
                            .child(div().w(px(14.0)).flex_none().child(arrow))
                            .child(
                                div().size(px(9.0)).mr(px(5.0)).flex_none().bg(color(func, false)),
                            )
                            .child(div().whitespace_nowrap().child(name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected = Some(stack);
                                if !this.expanded.remove(&stack) {
                                    this.expanded.insert(stack);
                                }
                                this.update_rows();
                                cx.notify();
                            })),
                    );
                }
                lines
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
    }

    fn status(&self) -> String {
        let hovered = self.hovered.map(|stack| {
            let name = &self.profile.funcs[self.nodes.func(stack) as usize].name;
            match self.tab {
                Tab::Flame => format!("{name}: {} samples", self.tree.total[stack as usize]),
                _ => name.clone(),
            }
        });
        hovered.unwrap_or_else(|| {
            format!(
                "{:.3}–{:.3} s    1 call tree, 2 flame graph, 4 stack chart, Backspace all times, \
                 Ctrl+wheel zooms the stack chart, q quits",
                self.view.start / 1000.0,
                self.view.end / 1000.0
            )
        })
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bench_step(window, cx);
        let tabs =
            [(Tab::Tree, "Call Tree"), (Tab::Flame, "Flame Graph"), (Tab::Stack, "Stack Chart")];
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x0c0c0d))
            .font_family(FONT)
            .text_size(px(FONT_SIZE))
            .line_height(px(ROW))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(self.render_timeline(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(26.0))
                    .bg(rgb(0xf9f9fa))
                    .border_b_1()
                    .border_color(rgb(0xd7d7db))
                    .children(tabs.map(|(tab, name)| {
                        div()
                            .id(name)
                            .px_3()
                            .pt(px(4.0))
                            .when(tab == self.tab, |tab| {
                                tab.border_b_2()
                                    .border_color(rgb(0x0a84ff))
                                    .text_color(rgb(0x0060df))
                            })
                            .child(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_tab(tab);
                                cx.notify();
                            }))
                    })),
            )
            .child(match self.tab {
                Tab::Tree => self.render_tree(cx).into_any_element(),
                _ => self.render_chart(cx).into_any_element(),
            })
            .child(
                div()
                    .flex_none()
                    .h(px(22.0))
                    .px_2()
                    .pt(px(3.0))
                    .bg(rgb(0xf9f9fa))
                    .child(self.status()),
            )
    }
}

impl Bench {
    fn report(&mut self, viewer: &Viewer, window: &Window) {
        let bounds = viewer.timeline_bounds.get().size;
        println!(
            "{:?}: {} frames, {} boxes in the visible range and {} drawn on average, {} px wide at scale {}",
            viewer.tab,
            self.intervals.len(),
            self.boxes / self.intervals.len(),
            self.all_drawn / self.intervals.len(),
            bounds.width.as_f32(),
            window.scale_factor(),
        );
        let stalls = self.intervals.iter().enumerate().filter(|(_, t)| t.as_millis() > 50);
        let stalls: Vec<_> = stalls.map(|(i, t)| format!("{i}: {} ms", t.as_millis())).collect();
        println!("  stalls, by frame: {}", stalls.join(", "));
        percentiles("time between frames", &mut self.intervals);
        percentiles("counting samples", &mut self.updates);
        percentiles("chart layout and paint", &mut self.paints);
    }
}

fn percentiles(name: &str, times: &mut [Duration]) {
    times.sort_unstable();
    let at = |p: usize| times[(times.len() - 1) * p / 100].as_secs_f64() * 1000.0;
    println!(
        "  {name}: median {:.1} ms, 95% {:.1} ms, 99% {:.1} ms, most {:.1} ms",
        at(50),
        at(95),
        at(99),
        at(100)
    );
}

fn boxes_in(chart: &Chart, range: &Range<f64>) -> usize {
    let count = |row: &Vec<model::layout::Span>| {
        row.partition_point(|s| s.start < range.end) - row.partition_point(|s| s.end <= range.start)
    };
    chart.rows.iter().map(count).sum()
}

/// The colors of categories, alike those of the Firefox Profiler.
fn color(category: u32, strong: bool) -> Hsla {
    let pale = [0xa0c8f0, 0xf5dd8a, 0xb8e0a0, 0xd8b8ec, 0xf5bd90, 0xc8c8cc];
    let bright = [0x45a1ff, 0xffcb00, 0x70c040, 0xb060e0, 0xff9040, 0x98989c];
    rgb(if strong { bright } else { pale }[category as usize % 6]).into()
}

fn text(text: &str, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let run = TextRun {
        len: text.len(),
        font: font(FONT),
        color: rgb(0x0c0c0d).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(text.to_owned().into(), px(FONT_SIZE), &[run], None);
    if let Err(error) = line.paint(origin, px(ROW), TextAlign::Left, None, window, cx) {
        eprintln!("can't draw {text:?}: {error}");
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_chart(
    profile: &Profile,
    nodes: &View,
    chart: &Chart,
    range: &Range<f64>,
    hovered: Option<NodeId>,
    scroll: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let mut count = 0;
    let width = bounds.size.width.as_f32();
    let first = (scroll / ROW) as usize;
    let last = ((scroll + bounds.size.height.as_f32()) / ROW).ceil() as usize;
    let mut labels = Vec::new();
    for row in first..last.min(chart.rows.len()) {
        let y = bounds.origin.y + px(row as f32 * ROW - scroll);
        for v in chart.visible(row, range, width, 2.0) {
            let stack = chart.rows[row][v.first].node;
            let func = nodes.func(stack);
            let origin = point(bounds.origin.x + px(v.x), y);
            let gap = if v.width > 3.0 { 1.0 } else { 0.0 };
            let area = Bounds::new(origin, size(px(v.width - gap), px(ROW - 1.0)));
            // Several calls have no one color.
            let category = if v.count == 1 { func } else { 5 };
            window.paint_quad(fill(area, color(category, hovered == Some(stack))));
            count += 1;
            // About 6 pixels per character, to leave out what doesn't fit.
            let fits = ((v.width - 6.0) / 6.0).max(0.0) as usize;
            if v.count == 1 && fits >= 3 {
                let name = &profile.funcs[func as usize].name;
                let label = match name.char_indices().nth(fits) {
                    Some((end, _)) => format!("{}…", &name[..end]),
                    None => name.clone(),
                };
                labels.push((label, point(origin.x + px(3.0), origin.y - px(1.0))));
            }
        }
    }
    for (label, origin) in labels {
        text(&label, origin, window, cx);
    }
    count
}

fn main() {
    let started = Instant::now();
    let options = Options::parse().unwrap_or_else(|error| {
        eprintln!("prototype: {error}");
        std::process::exit(2);
    });
    let profile = synthetic::profile(options.threads, options.samples);
    let loaded = Instant::now();
    eprintln!("made the profile in {:.0?}", loaded - started);
    application().run(move |cx: &mut App| {
        let window_options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Profile viewer prototype".into()),
                ..TitlebarOptions::default()
            }),
            app_id: Some("profile-viewer-prototype".into()),
            ..WindowOptions::default()
        };
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let window = cx.open_window(window_options, move |window, cx| {
            // After the first frame is drawn.
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |_, _| {
                    eprintln!("second frame {:.0?} after making the profile", loaded.elapsed());
                });
            });
            cx.new(|cx| Viewer::new(profile, &options, window, cx))
        });
        cx.spawn(async move |_| {
            if let Err(error) = window.await {
                eprintln!("could not open a window: {error:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
}
