//! The timeline: a track per thread with how busy it was and with what, where
//! one chooses what time to show.

use crate::paint::{Label, SCROLL_BAR, area, line, polygon, scroll_bar};
use crate::theme::{ROW, Theme};
use gpui::{
    App, Bounds, ContentMask, Corners, Hsla, Pixels, Point, RenderImage, Window, fill, point, px,
    size,
};
use model::layout::activity_layers;
use model::markers::{PageEvent, page_events};
use model::state::State;
use model::text::{brief_length, brief_time, round_times};
use model::{CategoryId, Color};
use model::{Counter, MarkerKind, Profile};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

pub const RULER: f32 = 20.0;
pub const LABELS: f32 = 150.0;
/// To the right of the tracks, for their scroll bar.
pub const MARGIN: f32 = 15.0;
const INDENT: f32 = 15.0;
/// The width of what folds a process, left of its name.
const TWISTY: f32 = 18.0;
const TRACK: f32 = 44.0;
const MARKERS: f32 = 26.0;
/// The height of a band of screenshots.
const SHOTS: f32 = 50.0;
/// That of the track of a counter.
const COUNTER: f32 = 32.0;
/// The rows of requests over the network, as in the Firefox Profiler: those
/// after the last are drawn again from the first.
const REQUEST_ROWS: usize = 7;
const REQUEST: f32 = 5.0;
/// The least width of a request that the mouse finds.
const REQUEST_REACH: f32 = 5.0;
const GRAPH: f32 = 25.0;
const SAMPLES: f32 = 5.0;
/// How near one has to be to an end of the selection to take it.
const REACH: f32 = 5.0;
const ZOOM_BUTTON: f32 = 15.0;
/// The shortest time that can be shown, in milliseconds.
const SHORTEST: f64 = 1e-3;

pub struct Track {
    /// Or the main thread of the counter's process.
    pub thread: usize,
    /// That which it shows instead of a thread, from the profile's.
    pub counter: Option<usize>,
    /// Or else the thread's requests over the network, or its messages to
    /// other threads.
    requests: Option<Requests>,
    /// The first track of its process, if it is another: it is drawn
    /// under that, and hidden with it.
    pub head: Option<usize>,
    /// Whether the tracks of its process under it are folded away.
    pub collapsed: bool,
    /// Whether there are tracks of its process under it.
    pub parent: bool,
    title: String,
    details: Option<String>,
    /// Those to show above the graph.
    markers: Vec<Range<f64>>,
    /// The screenshots of each window of its process, in bands at the top.
    shots: Vec<Vec<usize>>,
    /// Whether one chose to hide it.
    pub hide: bool,
    /// Whether it is hidden, as it or its process was chosen to be.
    pub hidden: bool,
}

impl Track {
    pub fn height(&self) -> f32 {
        match () {
            _ if self.hidden => 0.0,
            _ if self.counter.is_some() => COUNTER,
            _ if self.requests.is_some() => REQUEST * REQUEST_ROWS as f32 + 4.0,
            _ if self.markers.is_empty() => TRACK + self.shots_height(),
            _ => TRACK + MARKERS + self.shots_height(),
        }
    }

    fn shots_height(&self) -> f32 {
        SHOTS * self.shots.len() as f32
    }

    /// Whether it belongs to the process of a track above.
    pub fn local(&self) -> bool {
        self.head.is_some()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The title, with the thread of a counter.
    pub fn long_title(&self, tracks: &[Track]) -> String {
        let thread = tracks.iter().find(|t| t.thread == self.thread && t.of_samples());
        match (self.counter.is_some() || self.requests.is_some(), thread) {
            (true, Some(thread)) => format!("{} — {}", self.title, thread.title),
            _ => self.title.clone(),
        }
    }

    /// Whether it shows the samples of its thread.
    pub fn of_samples(&self) -> bool {
        self.counter.is_none() && self.requests.is_none()
    }
}

/// A picture, encoded as JPEG or PNG, as GPUI draws it.
fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut image = image::load_from_memory(bytes).ok()?.into_rgba8();
    // GPUI's are in BGRA.
    image.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

/// The requests over the network of a thread, or its messages.
struct Requests {
    kind: MarkerKind,
    /// In rows that they don't overlap in, each with its start, end and
    /// marker.
    rows: Vec<Vec<(f64, f64, usize)>>,
    /// When its pages loaded, drawn as lines across.
    events: Vec<(f64, PageEvent)>,
}

/// The markers of `kind`, requests over the network or messages, of
/// `thread`, if it has some.
fn requests(profile: &Profile, thread: usize, kind: MarkerKind) -> Option<Requests> {
    let mut rows: Vec<Vec<(f64, f64, usize)>> = Vec::new();
    let markers = profile.markers.iter().enumerate();
    let mut requests: Vec<_> = markers
        .filter(|(_, m)| m.kind == kind && m.thread == Some(thread))
        .map(|(i, m)| (m.start, m.end.unwrap_or(profile.range.end), i))
        .collect();
    requests.sort_by(|a, b| a.0.total_cmp(&b.0));
    for request in requests {
        match rows.iter_mut().find(|row| row.last().is_none_or(|last| last.1 <= request.0)) {
            Some(row) => row.push(request),
            None => rows.push(vec![request]),
        }
    }
    let events = match kind {
        MarkerKind::Network => page_events(profile, &[thread]),
        _ => Vec::new(),
    };
    (!rows.is_empty()).then_some(Requests { kind, rows, events })
}

/// The threads of `profile`, each process together, starting with its main one.
/// Those where nothing happened are left out.
pub fn tracks(profile: &Profile) -> Vec<Track> {
    let mut processes: Vec<Vec<usize>> = Vec::new();
    let mut known = HashMap::new();
    for (i, thread) in profile.threads.iter().enumerate() {
        let has_markers = || profile.markers.iter().any(|m| m.thread == Some(i));
        if thread.stacks.iter().all(Option::is_none) && !has_markers() {
            continue;
        }
        let process = *known.entry((&thread.pid, &thread.process)).or_insert(processes.len());
        if process == processes.len() {
            processes.push(Vec::new());
        }
        if thread.tid.is_some() && thread.tid == thread.pid {
            processes[process].insert(0, i);
        } else {
            processes[process].push(i);
        }
    }
    let mut tracks = Vec::new();
    for threads in processes {
        let head = tracks.len();
        for (place, &i) in threads.iter().enumerate() {
            let thread = &profile.threads[i];
            let details = thread.pid.as_ref().filter(|_| place == 0);
            tracks.push(Track {
                thread: i,
                head: (place > 0).then_some(head),
                collapsed: false,
                parent: false,
                title: thread.name.clone(),
                details: details.map(|pid| format!("PID: {pid}")),
                counter: None,
                requests: None,
                markers: Vec::new(),
                shots: Vec::new(),
                hide: false,
                hidden: false,
            });
            // As in the Firefox Profiler, those of messages are hidden at
            // first, as there are many.
            for (kind, title) in [(MarkerKind::Network, "Network"), (MarkerKind::Ipc, "IPC")] {
                if let Some(requests) = requests(profile, i, kind) {
                    tracks.push(Track {
                        thread: i,
                        counter: None,
                        requests: Some(requests),
                        head: Some(head),
                        collapsed: false,
                        parent: false,
                        title: title.into(),
                        details: None,
                        markers: Vec::new(),
                        shots: Vec::new(),
                        hide: kind == MarkerKind::Ipc,
                        hidden: kind == MarkerKind::Ipc,
                    });
                }
            }
        }
        // Those of the process, after its threads.
        for (i, counter) in profile.counters.iter().enumerate() {
            if threads.contains(&counter.thread) {
                tracks.push(Track {
                    thread: counter.thread,
                    counter: Some(i),
                    requests: None,
                    head: Some(head),
                    collapsed: false,
                    parent: false,
                    title: counter.name.clone(),
                    details: None,
                    markers: Vec::new(),
                    shots: Vec::new(),
                    hide: false,
                    hidden: false,
                });
            }
        }
    }
    for i in 0..tracks.len() {
        if let Some(head) = tracks[i].head {
            tracks[head].parent = true;
        }
    }
    // In the first track of the process that drew them.
    let mut windows: Vec<(usize, &str)> = Vec::new();
    for (i, shot) in profile.screenshots.iter().enumerate() {
        let pid = &profile.threads[shot.thread].pid;
        let of_process = |t: &Track| t.of_samples() && &profile.threads[t.thread].pid == pid;
        let Some(track) = tracks.iter().position(of_process) else {
            continue;
        };
        let band = match windows.iter().position(|&w| w == (track, shot.window.as_str())) {
            Some(band) => band,
            None => {
                windows.push((track, &shot.window));
                tracks[track].shots.push(Vec::new());
                windows.len() - 1
            }
        };
        let within = windows[..band].iter().filter(|(t, _)| *t == track).count();
        tracks[track].shots[within].push(i);
    }
    for marker in profile.markers.iter().filter(|m| m.kind == MarkerKind::Gc) {
        // Those of the whole program go at the top.
        let track = match marker.thread {
            Some(thread) => {
                tracks.iter_mut().find(|track| track.thread == thread && track.of_samples())
            }
            None => tracks.first_mut(),
        };
        if let Some(track) = track {
            track.markers.push(marker.start..marker.end.unwrap_or(marker.start));
        }
    }
    tracks
}

/// The samples to tell apart in some tracks: those in some call nodes.
pub struct Highlight {
    /// Different for each highlight.
    pub id: u64,
    pub threads: Vec<usize>,
    /// For each call node.
    pub nodes: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq)]
struct GraphKey {
    range: Range<f64>,
    bins: usize,
    version: u64,
    highlight: Option<u64>,
}

/// How to draw the samples of a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    Normal,
    Faded,
    /// They are not in the view.
    Absent,
}

const LOOKS: [Look; 3] = [Look::Normal, Look::Faded, Look::Absent];

/// What a track shows, along pixels of the screen.
struct Graph {
    key: GraphKey,
    /// From the bottom up, with the top of each layer in each pixel.
    layers: Vec<(Color, Look, Vec<f32>)>,
    /// Where there are samples, and whether they are highlighted.
    samples: Vec<(Range<usize>, bool)>,
    markers: Vec<Range<f32>>,
    /// Of a counter, its level in each pixel, from 0 to 1, or NaN where it
    /// has none.
    line: Vec<f32>,
}

/// Averages over `radius` values to each side.
fn blur(values: &mut [f32], radius: usize) {
    let source = values.to_vec();
    let last = source.len() as isize - 1;
    let at = |i: isize| source[i.clamp(0, last) as usize] as f64;
    let radius = radius as isize;
    let mut sum: f64 = (-radius - 1..radius).map(at).sum();
    for (i, value) in values.iter_mut().enumerate() {
        let i = i as isize;
        sum += at(i + radius) - if i == 0 { at(-radius - 1) } else { at(i - radius - 1) };
        *value = (sum / (2 * radius + 1) as f64).max(0.0) as f32;
    }
}

/// The runs of equal values that are not 0.
fn runs(values: &[u8]) -> Vec<(Range<usize>, u8)> {
    let mut runs = Vec::new();
    let mut start = 0;
    for part in values.chunk_by(|a, b| a == b) {
        if part[0] != 0 {
            runs.push((start..start + part.len(), part[0]));
        }
        start += part.len();
    }
    runs
}

impl Graph {
    /// That of `counter`, whose time before the first sample is `interval`.
    fn of_counter(counter: &Counter, key: GraphKey, interval: f64) -> Self {
        let values = counter.values(interval);
        let (least, most) = counter.scale(&values, &key.range);
        let times = &counter.times;
        let width = (key.range.end - key.range.start) / key.bins as f64;
        let line = (0..key.bins).map(|bin| {
            let start = key.range.start + width * bin as f64;
            let (first, end) = (
                times.partition_point(|&t| t < start),
                times.partition_point(|&t| t < start + width),
            );
            let value = if first < end {
                values[first..end].iter().copied().fold(f64::NEG_INFINITY, f64::max)
            } else {
                // The value it had all through.
                match counter.sample_at(start + width / 2.0, interval) {
                    Some(i) if i < values.len() => values[i],
                    _ => f64::NAN,
                }
            };
            if most > least { ((value - least) / (most - least)) as f32 } else { 0.0 }
        });
        let line = line.collect();
        Graph { key, layers: Vec::new(), samples: Vec::new(), markers: Vec::new(), line }
    }

    fn new(state: &State, track: &Track, key: GraphKey, below: Option<&[bool]>) -> Self {
        let (profile, view) = (&state.profile, &state.view);
        let thread = &profile.threads[track.thread];
        let layer = |category: CategoryId, look: Look| category as usize * 3 + look as usize;
        let of_sample = |i: usize| match view.node(thread.stacks[i]) {
            Some(node) => {
                let faded = below.is_some_and(|below| !below[node as usize]);
                layer(view.category(node), if faded { Look::Faded } else { Look::Normal })
            }
            None if thread.stacks[i].is_some() => layer(0, Look::Absent),
            None => layer(0, Look::Normal),
        };
        let bins = key.bins;
        let count = profile.category_count() * 3;
        let parts = activity_layers(profile, thread, &key.range, bins, count, of_sample);
        let mut layers = Vec::new();
        let mut top = vec![0f32; bins];
        for (i, mut part) in parts.into_iter().enumerate() {
            let color = profile.category((i / 3) as CategoryId).color;
            // What waited, which isn't drawn.
            if color == Color::Transparent || part.iter().all(|&share| share == 0.0) {
                continue;
            }
            for radius in [3, 2, 2] {
                blur(&mut part, radius);
            }
            top.iter_mut().zip(&part).for_each(|(top, share)| *top += share);
            layers.push((color, LOOKS[i % 3], top.clone()));
        }

        let scale = bins as f64 / (key.range.end - key.range.start);
        let mut present = vec![0u8; bins];
        for i in thread.samples_in(Some(&key.range)) {
            let Some(node) = view.node(thread.stacks[i]) else { continue };
            let span = thread.span(i, profile.range.start);
            let start = ((span.start - key.range.start) * scale).max(0.0) as usize;
            let end = ((span.end - key.range.start) * scale) as usize;
            let mark = 1 + below.is_some_and(|below| below[node as usize]) as u8;
            let (start, end) = (start.min(bins - 1), end.min(bins));
            for present in &mut present[start..end.max(start + 1)] {
                *present = mark.max(*present);
            }
        }
        let samples = runs(&present).into_iter().map(|(run, mark)| (run, mark == 2)).collect();

        let mut markers: Vec<Range<f32>> = Vec::new();
        for marker in &track.markers {
            if marker.start >= key.range.end || marker.end < key.range.start {
                continue;
            }
            let x = |time: f64| {
                ((time.clamp(key.range.start, key.range.end) - key.range.start) * scale) as f32
            };
            let (start, end) = (x(marker.start), x(marker.end));
            match markers.last_mut() {
                Some(last) if start < last.end + 1.0 => last.end = last.end.max(end),
                _ => markers.push(start..end),
            }
        }
        Graph { key, layers, samples, markers, line: Vec::new() }
    }
}

/// What is at some point of the timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spot {
    Start,
    End,
    /// The selection, in the ruler.
    Grip,
    ZoomButton,
    Ruler,
    /// An index into the tracks.
    Graph(usize),
    Label(usize),
    /// What folds the tracks of a process, or unfolds them.
    Twisty(usize),
    /// What chooses which tracks to show.
    TracksButton,
    ScrollBar,
    Nothing,
}

#[derive(Default)]
pub struct Timeline {
    pub tracks: Vec<Track>,
    /// The ranges zoomed into, each inside the one before.
    pub zooms: Vec<Range<f64>>,
    /// The time selected, which the views show.
    pub selection: Option<Range<f64>>,
    pub mouse: Option<Point<Pixels>>,
    /// How many pixels of tracks are above those shown.
    pub scrolled: f32,
    pub bounds: Bounds<Pixels>,
    /// The track to scroll to once the timeline knows where it is.
    pub reveal: Option<usize>,
    graphs: Vec<Option<Rc<Graph>>>,
    /// The times and pictures of the profile's screenshots.
    shots: Vec<(f64, Arc<[u8]>)>,
    counters: Vec<Counter>,
    /// The time before the first sample of a counter.
    interval: f64,
    /// That of the profile.
    full: Range<f64>,
    /// Those decoded, once drawn, or `None` if they can't be.
    images: RefCell<HashMap<usize, Option<Arc<RenderImage>>>>,
}

impl Timeline {
    pub fn new(profile: &Profile) -> Self {
        let tracks = if profile.is_timed() { tracks(profile) } else { Vec::new() };
        let shots = profile.screenshots.iter().map(|s| (s.time, s.image.clone())).collect();
        let graphs = tracks.iter().map(|_| None).collect();
        let (counters, interval) = (profile.counters.clone(), profile.interval.unwrap_or(1.0));
        let full = profile.range.clone();
        Timeline { graphs, tracks, shots, counters, interval, full, ..Timeline::default() }
    }

    /// The counter whose track the mouse is on, at `at`, and its sample there.
    pub fn counter_sample(&self, full: &Range<f64>, at: Point<Pixels>) -> Option<(usize, usize)> {
        let Spot::Graph(track) = self.spot(full, at) else { return None };
        let counter = self.tracks[track].counter?;
        let i = self.counters[counter].sample_at(self.time_at(full, at.x), self.interval)?;
        Some((counter, i))
    }

    /// Screenshot `i`, decoded.
    pub fn image(&self, i: usize) -> Option<Arc<RenderImage>> {
        let mut images = self.images.borrow_mut();
        images.entry(i).or_insert_with(|| decode(&self.shots[i].1)).clone()
    }

    /// When screenshot `i` was taken.
    pub fn shot_time(&self, i: usize) -> f64 {
        self.shots[i].0
    }

    /// The screenshots that each band of `track` shows, from the left, each
    /// with where it is.
    fn filmstrip(
        &self,
        track: &Track,
        band: usize,
        range: &Range<f64>,
    ) -> Vec<(usize, Bounds<Pixels>)> {
        let plot = self.plot();
        let shots = &track.shots[band];
        let Some(first) = shots.first().and_then(|&i| self.image(i)) else { return Vec::new() };
        let size = first.size(0);
        let height = SHOTS - 4.0;
        let width = height * size.width.0 as f32 / size.height.0.max(1) as f32;
        let mut strip = Vec::new();
        let mut x = plot.left();
        while x < plot.right() && width >= 1.0 {
            // That which the window showed in the middle of it.
            let time = self.time_at_in(range, x + px(width / 2.0));
            let shown = shots.partition_point(|&i| self.shots[i].0 <= time);
            if let Some(&i) = shown.checked_sub(1).map(|at| &shots[at]) {
                strip.push((i, area(x, px(0.0), px(width), px(height))));
            }
            x += px(width);
        }
        strip
    }

    /// The screenshot that the mouse is on, at `at`.
    pub fn screenshot_at(&self, full: &Range<f64>, at: Point<Pixels>) -> Option<usize> {
        let Spot::Graph(index) = self.spot(full, at) else { return None };
        let track = &self.tracks[index];
        let above: f32 = self.tracks[..index].iter().map(Track::height).sum();
        let top = self.tracks_area().top() - px(self.scrolled) + px(above + 1.0);
        let band = ((at.y - top).as_f32() / SHOTS).floor();
        if band < 0.0 || band as usize >= track.shots.len() {
            return None;
        }
        let strip = self.filmstrip(track, band as usize, &self.range(full));
        strip.iter().find(|(_, b)| at.x >= b.left() && at.x < b.right()).map(|(i, _)| *i)
    }

    /// The time that the tracks show.
    pub fn range(&self, full: &Range<f64>) -> Range<f64> {
        self.zooms.last().unwrap_or(full).clone()
    }

    /// The time that the views show, or `None` for all of it.
    pub fn shown(&self) -> Option<Range<f64>> {
        self.selection.as_ref().or(self.zooms.last()).cloned()
    }

    pub fn content_height(&self) -> f32 {
        self.tracks.iter().map(Track::height).sum()
    }

    fn tracks_area(&self) -> Bounds<Pixels> {
        let b = self.bounds;
        area(b.left(), b.top() + px(RULER), b.size.width, (b.size.height - px(RULER)).max(px(0.0)))
    }

    /// Where time goes, in the ruler and in the tracks.
    fn plot(&self) -> Bounds<Pixels> {
        let b = self.bounds;
        let width = (b.size.width - px(LABELS + MARGIN)).max(px(1.0));
        area(b.left() + px(LABELS), b.top(), width, b.size.height)
    }

    fn x(&self, range: &Range<f64>, time: f64) -> Pixels {
        let plot = self.plot();
        let share = ((time - range.start) / (range.end - range.start)).clamp(0.0, 1.0);
        plot.left() + plot.size.width * share as f32
    }

    /// The time at `x`, or at the nearest end.
    pub fn time_at(&self, full: &Range<f64>, x: Pixels) -> f64 {
        self.time_at_in(&self.range(full), x)
    }

    /// The same, if the tracks show `range`.
    fn time_at_in(&self, range: &Range<f64>, x: Pixels) -> f64 {
        let plot = self.plot();
        let share = ((x - plot.left()).as_f32() / plot.size.width.as_f32()).clamp(0.0, 1.0);
        range.start + share as f64 * (range.end - range.start)
    }

    fn zoom_button(&self, range: &Range<f64>) -> Option<Point<Pixels>> {
        let selection = self.selection.as_ref()?;
        let (start, end) = (self.x(range, selection.start), self.x(range, selection.end));
        let tracks = self.tracks_area();
        Some(point(start + (end - start) / 2.0, tracks.top() + tracks.size.height / 2.0))
    }

    /// The track at `y`, and where in it.
    fn track_at(&self, y: Pixels) -> Option<usize> {
        let mut top = self.tracks_area().top() - px(self.scrolled);
        self.tracks.iter().position(|track| {
            top += px(track.height());
            y < top
        })
    }

    /// Whether `y` is in the graph of how busy `track` was.
    pub fn in_graph(&self, track: usize, y: Pixels) -> bool {
        let above: f32 = self.tracks[..track].iter().map(Track::height).sum();
        let top = self.tracks_area().top() - px(self.scrolled) + px(above);
        let base = top + px(self.tracks[track].height() - SAMPLES - 1.0);
        y >= base - px(GRAPH) && y < base + px(SAMPLES)
    }

    pub fn spot(&self, full: &Range<f64>, at: Point<Pixels>) -> Spot {
        let (plot, tracks, range) = (self.plot(), self.tracks_area(), self.range(full));
        if !self.bounds.contains(&at) || self.tracks.is_empty() {
            return Spot::Nothing;
        }
        if at.x < plot.left() && at.y < tracks.top() {
            return Spot::TracksButton;
        }
        if at.x >= self.bounds.right() - SCROLL_BAR && tracks.contains(&at) {
            return Spot::ScrollBar;
        }
        if let Some(center) = self.zoom_button(&range)
            && (at.x - center.x).as_f32().hypot((at.y - center.y).as_f32()) <= ZOOM_BUTTON
        {
            return Spot::ZoomButton;
        }
        let in_plot = at.x >= plot.left() && at.x < plot.right();
        if tracks.contains(&at) {
            return match self.track_at(at.y) {
                Some(track) if in_plot => Spot::Graph(track),
                Some(track)
                    if self.tracks[track].parent && at.x < self.bounds.left() + px(TWISTY) =>
                {
                    Spot::Twisty(track)
                }
                Some(track) if at.x < plot.left() => Spot::Label(track),
                _ => Spot::Nothing,
            };
        }
        if let Some(selection) = &self.selection {
            let (start, end) = (self.x(&range, selection.start), self.x(&range, selection.end));
            let (to_start, to_end) = ((at.x - start).abs(), (at.x - end).abs());
            if to_start.min(to_end) <= px(REACH) {
                return if to_start < to_end { Spot::Start } else { Spot::End };
            }
            if at.x > start && at.x < end {
                return Spot::Grip;
            }
        }
        if in_plot { Spot::Ruler } else { Spot::Nothing }
    }

    /// Select the time from `a` to `b`, inside what the tracks show.
    pub fn select(&mut self, full: &Range<f64>, a: f64, b: f64) {
        let range = self.range(full);
        let start = a.min(b).clamp(range.start, range.end);
        let end = a.max(b).clamp(range.start, range.end);
        self.selection = (end - start > SHORTEST.min(range.end - range.start) / 2.0)
            .then(|| start..end.max(start + SHORTEST).min(range.end));
    }

    /// Put the selection, of the length it has, at `start`, or as near as it can.
    pub fn move_selection(&mut self, full: &Range<f64>, start: f64) {
        let range = self.range(full);
        if let Some(selection) = &mut self.selection {
            let length = selection.end - selection.start;
            let start = start.clamp(range.start, (range.end - length).max(range.start));
            *selection = start..start + length;
        }
    }

    /// Show only the selected time, and return whether there is one.
    pub fn zoom(&mut self) -> bool {
        let selection = self.selection.take();
        let zoomed = selection.is_some();
        self.zooms.extend(selection);
        zoomed
    }

    /// Show only the time in `span`, as far as the tracks show it, and return
    /// whether that is less than they did.
    pub fn zoom_into(&mut self, full: &Range<f64>, span: &Range<f64>) -> bool {
        let before = self.selection.clone();
        self.select(full, span.start, span.end);
        if self.selection.is_none() || self.selection == Some(self.range(full)) {
            self.selection = before;
            return false;
        }
        self.zoom()
    }

    /// Undo the selection, or else the last zoom, and return whether there was
    /// one.
    pub fn undo(&mut self) -> bool {
        self.selection.take().or_else(|| self.zooms.pop()).is_some()
    }

    /// Make the time selected, or all there is, `factor` times as long, with
    /// what is at the share `center` of it staying there.
    pub fn scale_selection(&mut self, full: &Range<f64>, center: f64, factor: f64) {
        let range = self.range(full);
        let all = range.end - range.start;
        let shown = self.selection.clone().unwrap_or(range.clone());
        let before = shown.end - shown.start;
        let length = (before * factor).clamp(SHORTEST.min(all), all);
        let start = shown.start + (before - length) * center;
        let start = start.clamp(range.start, (range.end - length).max(range.start));
        self.selection = None;
        if length < all {
            self.select(full, start, start + length);
        }
    }

    /// Hide the tracks that were chosen to be, and those of processes
    /// hidden or folded.
    pub fn settle(&mut self) {
        for i in 0..self.tracks.len() {
            let head = self.tracks[i].head.map(|head| &self.tracks[head]);
            let hidden = self.tracks[i].hide || head.is_some_and(|h| h.hide || h.collapsed);
            self.tracks[i].hidden = hidden;
        }
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_height() - self.tracks_area().size.height.as_f32()).max(0.0)
    }

    pub fn scroll_to(&mut self, scrolled: f32) {
        self.scrolled = scrolled.clamp(0.0, self.max_scroll());
    }

    /// Know where it is drawn, and find what to draw there.
    pub fn layout(
        &mut self,
        state: &State,
        bounds: Bounds<Pixels>,
        scale: f32,
        highlight: Option<&Highlight>,
    ) {
        self.bounds = bounds;
        if let Some(track) = self.reveal.take() {
            let bottom: f32 = self.tracks[..=track].iter().map(Track::height).sum();
            let shown = self.tracks_area().size.height.as_f32();
            self.scrolled = self.scrolled.max(bottom - shown);
        }
        self.scroll_to(self.scrolled);
        let range = self.range(&state.profile.range);
        let bins = (self.plot().size.width.as_f32() * scale).round().max(1.0) as usize;
        if range.is_empty() {
            return;
        }
        let area = self.tracks_area();
        let mut top = -self.scrolled;
        for (i, track) in self.tracks.iter().enumerate() {
            let bottom = top + track.height();
            let seen = bottom > 0.0 && top < area.size.height.as_f32() && !track.hidden;
            top = bottom;
            if !seen {
                continue;
            }
            let highlight = highlight.filter(|h| h.threads.contains(&track.thread));
            let key = GraphKey {
                range: range.clone(),
                bins,
                version: state.version(),
                highlight: highlight.map(|h| h.id),
            };
            if track.requests.is_some() {
                continue;
            }
            if self.graphs[i].as_ref().is_none_or(|graph| graph.key != key) {
                let below = highlight.map(|h| &*h.nodes);
                let graph = match track.counter {
                    Some(c) => Graph::of_counter(&self.counters[c], key, self.interval),
                    None => Graph::new(state, track, key, below),
                };
                self.graphs[i] = Some(Rc::new(graph));
            }
        }
    }

    pub fn paint(
        &self,
        threads: &[usize],
        full: &Range<f64>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut App,
    ) {
        let range = self.range(full);
        let tracks = self.tracks_area();
        window.paint_quad(fill(tracks, theme.lowered));
        window.with_content_mask(Some(ContentMask { bounds: tracks }), |window| {
            let mut top = tracks.top() - px(self.scrolled);
            for (track, graph) in self.tracks.iter().zip(&self.graphs) {
                let height = px(track.height());
                if !track.hidden && top + height > tracks.top() && top < tracks.bottom() {
                    let bounds = area(tracks.left(), top, tracks.size.width, height);
                    let selected = track.of_samples() && threads.contains(&track.thread);
                    let graph = graph.as_deref();
                    self.paint_track(track, graph, selected, bounds, &range, theme, window, cx);
                }
                top += height;
            }
            scroll_bar(tracks, self.content_height(), self.scrolled, theme, window);
        });
        self.paint_ruler(&range, theme, window, cx);
        self.paint_selection(full, &range, theme, window, cx);
    }

    fn paint_ruler(&self, range: &Range<f64>, theme: &Theme, window: &mut Window, cx: &mut App) {
        let font = window.text_style().font();
        let (b, plot) = (self.bounds, self.plot());
        window.paint_quad(fill(area(b.left(), b.top(), b.size.width, px(RULER)), theme.raised));
        let count = self.tracks.len();
        let shown = self.tracks.iter().filter(|track| !track.hidden).count();
        let text = match count {
            1 => "1 track".into(),
            _ if shown < count => format!("{shown} / {count} tracks ▾"),
            _ => format!("{count} tracks ▾"),
        };
        Label::new(text, theme.text).paint(
            point(b.left() + px(8.0), b.top() + px(2.0)),
            &font,
            window,
            cx,
        );
        let least = 55.0 / plot.size.width.as_f32() as f64 * (range.end - range.start);
        let (times, step) = round_times(range, least);
        for time in times {
            let x = self.x(range, time);
            if x <= plot.left() {
                continue;
            }
            window.paint_quad(fill(area(x, b.top(), px(1.0), px(RULER)), theme.border));
            let label = Label::new(brief_time(time, step), theme.ruler_text).small(9.0);
            let left = x - px(5.0) - label.width(&font, window);
            if left > plot.left() {
                label.paint(point(left, b.top() + px(2.0)), &font, window, cx);
            }
        }
        let line = |x, y, w, h, window: &mut Window| {
            window.paint_quad(fill(area(x, y, w, h), theme.border))
        };
        line(b.left(), b.top() + px(RULER - 1.0), b.size.width, px(1.0), window);
        line(plot.left() - px(1.0), b.top(), px(1.0), px(RULER), window);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_track(
        &self,
        track: &Track,
        graph: Option<&Graph>,
        selected: bool,
        bounds: Bounds<Pixels>,
        range: &Range<f64>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut App,
    ) {
        let font = window.text_style().font();
        let plot = self.plot();
        let (top, height) = (bounds.top(), bounds.size.height);
        let left = bounds.left() + px(if track.local() { INDENT } else { 0.0 });
        if track.local() {
            window
                .paint_quad(fill(area(bounds.left(), top, px(INDENT), height), theme.local_tracks));
        }
        let color = if selected { theme.selected_track } else { theme.raised };
        window.paint_quad(fill(area(left, top, plot.right() - left, height), color));
        window.paint_quad(fill(area(left, top, plot.right() - left, px(1.0)), theme.border));
        window.paint_quad(fill(area(plot.left() - px(1.0), top, px(1.0), height), theme.border));
        window.paint_quad(fill(area(plot.right(), top, px(1.0), height), theme.border));
        let edge = if selected { (px(3.0), theme.chosen) } else { (px(1.0), theme.border) };
        if selected || track.local() {
            window.paint_quad(fill(area(left, top, edge.0, height), edge.1));
        }

        for band in 0..track.shots.len() {
            let y = top + px(1.0 + SHOTS * band as f32 + 2.0);
            let plot = area(plot.left(), y, plot.size.width, px(SHOTS - 4.0));
            for (i, at) in self.filmstrip(track, band, range) {
                let Some(image) = self.image(i) else { continue };
                let at = area(at.left(), y, at.size.width, at.size.height);
                let _ = window.paint_image(plot, at, Corners::default(), image, 0, false);
                window.paint_quad(fill(
                    area(at.right() - px(1.0), y, px(1.0), at.size.height),
                    theme.border,
                ));
            }
        }
        if !track.shots.is_empty() {
            let y = top + px(1.0 + track.shots_height());
            window.paint_quad(fill(
                area(plot.left(), y - px(1.0), plot.size.width, px(1.0)),
                theme.border,
            ));
        }
        // Next to the graph, below any screenshots.
        let (top, height) = (top + px(track.shots_height()), height - px(track.shots_height()));
        let label = area(left, top, plot.left() - left - px(4.0), height);
        window.with_content_mask(Some(ContentMask { bounds: label }), |window| {
            let lines = if track.details.is_some() { 2.0 } else { 1.0 };
            let mut at = point(left + px(10.0), top + (height - ROW * lines * 0.9) / 2.0);
            if track.parent {
                // Pointing down when the tracks under it are shown.
                let (x, y) = (left + px(5.0), at.y + ROW / 2.0 - px(1.0));
                let corners = match track.collapsed {
                    false => [
                        point(x, y - px(3.0)),
                        point(x + px(8.0), y - px(3.0)),
                        point(x + px(4.0), y + px(3.0)),
                    ],
                    true => [
                        point(x + px(1.5), y - px(4.0)),
                        point(x + px(7.5), y),
                        point(x + px(1.5), y + px(4.0)),
                    ],
                };
                polygon(&corners, theme.dim_text, window);
                at.x = left + px(TWISTY);
            }
            Label::new(track.title.clone(), theme.text).paint(at, &font, window, cx);
            if let Some(details) = &track.details {
                at.y += px(14.0);
                Label::new(details.clone(), theme.dim_text)
                    .small(10.0)
                    .paint(at, &font, window, cx);
            }
        });

        if let Some(requests) = &track.requests {
            self.paint_requests(requests, bounds, range, theme, window);
            return;
        }
        let Some(graph) = graph else { return };
        let pixel = plot.size.width / graph.key.bins as f32;
        let x = |bin: f32| plot.left() + pixel * bin;
        if let Some(counter) = track.counter {
            self.paint_counter(counter, graph, bounds, range, theme, window);
            return;
        }
        let base = bounds.bottom() - px(SAMPLES + 1.0);
        for marker in &graph.markers {
            let width = (pixel * (marker.end - marker.start)).max(px(3.0));
            let pill = area(x(marker.start), base - px(GRAPH + 20.0), width, px(6.0));
            let round = Corners::all((width / 2.0).min(px(3.0)));
            window.paint_quad(fill(pill, theme.marker).corner_radii(round));
        }
        let mut below: Option<&Vec<f32>> = None;
        for (category, look, tops) in &graph.layers {
            let color = match look {
                Look::Normal => theme.category(*category, true),
                Look::Faded => theme.category(*category, false),
                Look::Absent => Hsla { a: 0.25, ..theme.category(Color::Grey, true) },
            };
            let floor = |i: usize| below.map_or(0.0, |below| below[i]);
            let y = |level: f32| base - px(GRAPH * level.min(1.0));
            let filled = |i: &usize| tops[*i] - floor(*i) > 0.002;
            let mut next = 0;
            while let Some(start) = (next..tops.len()).find(filled) {
                let end = (start..tops.len()).find(|i| !filled(i)).unwrap_or(tops.len());
                next = end;
                // Straight lines need only their ends.
                let along = |level: &dyn Fn(usize) -> f32| -> Vec<Point<Pixels>> {
                    let inner = |i: usize| i > start && i + 1 < end;
                    let straight = |i: usize| {
                        (level(i) * 2.0 - level(i - 1) - level(i + 1)).abs() < 1e-4
                            && (level(i) - level(i - 1)).abs() < 1e-4
                    };
                    let bins = (start..end).filter(|&i| !(inner(i) && straight(i)));
                    let mut points = vec![point(x(start as f32), y(level(start)))];
                    points.extend(bins.map(|i| point(x(i as f32 + 0.5), y(level(i)))));
                    points.push(point(x(end as f32), y(level(end - 1))));
                    points
                };
                let mut points = along(&|i| tops[i]);
                points.extend(along(&floor).into_iter().rev());
                polygon(&points, color, window);
            }
            below = Some(tops);
        }
        for (run, highlighted) in &graph.samples {
            let color = if *highlighted { theme.selected_sample } else { theme.sample };
            let width = pixel * run.len() as f32;
            let strip = area(x(run.start as f32), base + px(1.0), width, px(SAMPLES));
            window.paint_quad(fill(strip, color));
        }
    }

    /// The request over the network that the mouse is on, at `at`, as the
    /// marker it is: of those under it, the one that started last.
    pub fn request_at(&self, full: &Range<f64>, at: Point<Pixels>) -> Option<usize> {
        let Spot::Graph(index) = self.spot(full, at) else { return None };
        let rows = &self.tracks[index].requests.as_ref()?.rows;
        let above: f32 = self.tracks[..index].iter().map(Track::height).sum();
        let top = self.tracks_area().top() - px(self.scrolled) + px(above + 2.0);
        let row = ((at.y - top).as_f32() / REQUEST).floor();
        if row < 0.0 || row as usize >= REQUEST_ROWS {
            return None;
        }
        let range = self.range(full);
        let time = self.time_at(full, at.x);
        let reach = REQUEST_REACH as f64 / self.plot().size.width.as_f32() as f64
            * (range.end - range.start);
        let rows = rows.iter().skip(row as usize).step_by(REQUEST_ROWS);
        let found = rows.filter_map(|row| {
            let i = row.partition_point(|r| r.0 <= time).checked_sub(1)?;
            let (start, end, marker) = row[i];
            (end.max(start + reach) >= time).then_some((start, marker))
        });
        found.max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, marker)| marker)
    }

    /// The requests of a track, in `bounds`, with the one the mouse is on
    /// darker, and the lines of its pages loading.
    fn paint_requests(
        &self,
        requests: &Requests,
        bounds: Bounds<Pixels>,
        range: &Range<f64>,
        theme: &Theme,
        window: &mut Window,
    ) {
        let full = self.full.clone();
        let hovered = self.mouse.and_then(|mouse| self.request_at(&full, mouse));
        let plot = self.plot();
        let (color, hovered_color) = match requests.kind {
            MarkerKind::Ipc => {
                (theme.category(Color::Orange, false), theme.category(Color::Orange, true))
            }
            _ => (theme.request, theme.hovered_request),
        };
        let mut later = None;
        for &(time, event) in &requests.events {
            if range.contains(&time) {
                let line = area(self.x(range, time), bounds.top(), px(1.0), bounds.size.height);
                window.paint_quad(fill(line, theme.page_event(event)));
            }
        }
        for (i, row) in requests.rows.iter().enumerate() {
            let y = bounds.top() + px(2.0 + REQUEST * (i % REQUEST_ROWS) as f32 + 0.6);
            let shown = row.iter().filter(|r| r.1 >= range.start && r.0 <= range.end);
            for &(start, end, marker) in shown {
                let (left, right) = (self.x(range, start), self.x(range, end));
                let bar = area(left, y, (right - left).max(px(REQUEST * 0.75)), px(REQUEST * 0.75));
                let bar = bar.intersect(&plot);
                if Some(marker) == hovered {
                    later = Some(bar);
                    continue;
                }
                let round = Corners::all(px(REQUEST * 0.375));
                window.paint_quad(fill(bar, color).corner_radii(round));
            }
        }
        if let Some(bar) = later {
            let round = Corners::all(px(REQUEST * 0.375));
            window.paint_quad(fill(bar, hovered_color).corner_radii(round));
        }
    }

    /// The graph of `counter`, as `graph` has it, in `bounds`.
    fn paint_counter(
        &self,
        counter: usize,
        graph: &Graph,
        bounds: Bounds<Pixels>,
        range: &Range<f64>,
        theme: &Theme,
        window: &mut Window,
    ) {
        let plot = self.plot();
        let color = self.counters[counter].color;
        let (fill_color, stroke) = (theme.category(color, false), theme.category(color, true));
        let pixel = plot.size.width / graph.key.bins as f32;
        let x = |bin: usize| plot.left() + pixel * bin as f32;
        let (base, height) = (bounds.bottom() - px(2.0), bounds.size.height - px(6.0));
        let y = |level: f32| base - height * level.clamp(0.0, 1.0);
        let line_ = &graph.line;
        let mut next = 0;
        while let Some(start) = (next..line_.len()).find(|&i| !line_[i].is_nan()) {
            let end = (start..line_.len()).find(|&i| line_[i].is_nan()).unwrap_or(line_.len());
            next = end;
            let mut top = vec![point(x(start), y(line_[start]))];
            top.extend((start..end).map(|i| point(x(i) + pixel / 2.0, y(line_[i]))));
            top.push(point(x(end), y(line_[end - 1])));
            let mut area = top.clone();
            area.extend([point(x(end), base), point(x(start), base)]);
            polygon(&area, fill_color, window);
            line(&top, 1.5, stroke, window);
        }
        // A dot where the mouse is.
        let Some(mouse) = self.mouse.filter(|m| bounds.contains(m) && plot.contains(m)) else {
            return;
        };
        let c = &self.counters[counter];
        let values = c.values(self.interval);
        let (least, most) = c.scale(&values, range);
        let Some(i) = c.sample_at(self.time_at_in(range, mouse.x), self.interval) else { return };
        let level = if most > least { ((values[i] - least) / (most - least)) as f32 } else { 0.0 };
        let share = ((c.times[i] - range.start) / (range.end - range.start)).clamp(0.0, 1.0);
        let center = point(plot.left() + plot.size.width * share as f32, y(level));
        let dot = Bounds::new(center - point(px(4.0), px(4.0)), size(px(8.0), px(8.0)));
        window.paint_quad(fill(dot, stroke).corner_radii(Corners::all(px(4.0))));
    }

    fn paint_selection(
        &self,
        full: &Range<f64>,
        range: &Range<f64>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut App,
    ) {
        let font = window.text_style().font();
        let (b, plot) = (self.bounds, self.plot());
        let spot = self.mouse.map_or(Spot::Nothing, |at| self.spot(full, at));
        if let Some(selection) = &self.selection {
            let (start, end) = (self.x(range, selection.start), self.x(range, selection.end));
            let mut dim = |from: Pixels, to: Pixels| {
                window.paint_quad(fill(
                    area(from, b.top(), to - from, b.size.height),
                    theme.dimmed_time,
                ));
            };
            dim(plot.left(), start);
            dim(end, plot.right());
            for (x, this) in [(start, Spot::Start), (end, Spot::End)] {
                let color = if spot == this { theme.handle_hover } else { theme.handle };
                let handle = area(x - px(4.0), b.top(), px(8.0), px(RULER));
                let handle = fill(handle, color).corner_radii(px(4.0));
                window.paint_quad(handle.border_widths(px(1.0)).border_color(theme.handle_border));
            }
            // How long it is.
            let label = Label::new(brief_length(selection.end - selection.start), gpui::white());
            let width = label.width(&font, window) + px(16.0);
            let middle = start + (end - start) / 2.0;
            let left =
                (middle - width / 2.0).clamp(plot.left(), (plot.right() - width).max(plot.left()));
            let round = Corners {
                top_left: px(0.0),
                top_right: px(0.0),
                bottom_left: px(4.0),
                bottom_right: px(4.0),
            };
            let tag = area(left, b.top() + px(RULER), width, px(24.0));
            window.paint_quad(fill(tag, theme.accent).corner_radii(round));
            label.paint(tag.origin + point(px(8.0), px(4.0)), &font, window, cx);
        }
        if let Some(center) = self.zoom_button(range) {
            let hovered = spot == Spot::ZoomButton;
            let radius = px(ZOOM_BUTTON);
            let circle = Bounds::new(
                point(center.x - radius, center.y - radius),
                size(radius * 2.0, radius * 2.0),
            );
            let color = if hovered { theme.zoom_hover } else { theme.zoom };
            window.paint_quad(
                fill(circle, color)
                    .corner_radii(radius)
                    .border_widths(px(1.0))
                    .border_color(theme.zoom_border),
            );
            // A magnifying glass, with a plus.
            let at = |x: f32, y: f32| point(center.x + px(x), center.y + px(y));
            let lens = Bounds::new(at(-7.0, -7.0), size(px(11.0), px(11.0)));
            let clear = Hsla { a: 0.0, ..theme.text };
            window.paint_quad(
                fill(lens, clear)
                    .corner_radii(px(5.5))
                    .border_widths(px(1.5))
                    .border_color(theme.text),
            );
            line(&[at(2.6, 2.6), at(7.0, 7.0)], 2.0, theme.text, window);
            line(&[at(-4.0, -1.5), at(1.0, -1.5)], 1.2, theme.text, window);
            line(&[at(-1.5, -4.0), at(-1.5, 1.0)], 1.2, theme.text, window);
        }
        if let (Some(mouse), Spot::Graph(_) | Spot::Ruler | Spot::Grip) = (self.mouse, spot) {
            window
                .paint_quad(fill(area(mouse.x, b.top(), px(1.0), b.size.height), theme.hover_line));
            let time = self.time_at(full, mouse.x);
            let pixel = (range.end - range.start) / plot.size.width.as_f32() as f64;
            let label = Label::new(brief_time(time, pixel * 5.0), gpui::white());
            let width = label.width(&font, window) + px(12.0);
            // To the other side if there is no room.
            let room = mouse.x + width < b.right();
            let left = if room { mouse.x + px(1.0) } else { mouse.x - width };
            let tag = area(left, b.top(), width, px(RULER - 1.0));
            window.paint_quad(fill(tag, theme.time_label).corner_radii(px(3.0)));
            label.paint(tag.origin + point(px(6.0), px(1.5)), &font, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurring_keeps_what_there_is() {
        let mut values = vec![0.0; 21];
        values[10] = 1.0;
        blur(&mut values, 3);
        assert!((values.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!((values[7] - 1.0 / 7.0).abs() < 1e-6 && values[6].abs() < 1e-6, "{values:?}");
        let mut flat = vec![0.5; 4];
        blur(&mut flat, 3);
        assert!(flat.iter().all(|v| (v - 0.5).abs() < 1e-6), "{flat:?}");
    }

    #[test]
    fn runs_of_values() {
        assert_eq!(runs(&[0, 1, 1, 2, 0, 1]), [(1..3, 1), (3..4, 2), (5..6, 1)]);
        assert!(runs(&[]).is_empty());
    }
}
