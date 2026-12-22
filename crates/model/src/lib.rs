//! Profiles, what to show of them, and the layouts of their views, for any
//! interface to draw.
//!
//! A `Profile` has what a profiler recorded. A `View` has its stacks after
//! transforms and filters, and a `CallTree` the samples of some threads and
//! time, over the nodes of a view.

pub mod commands;
pub mod cursor;
pub mod diff;
pub mod flame;
pub mod functions;
pub mod inverted;
pub mod layout;
pub mod markers;
pub mod paths;
pub mod source;
pub mod stack;
pub mod state;
pub mod stats;
pub mod synthetic;
pub mod text;
pub mod tree;
pub mod treeview;
pub mod view;

pub use paths::PathTable;

use std::collections::HashMap;
use std::ops::Range;

pub type FuncId = u32;
pub type FrameId = u32;
/// A path of frames, in a profile's `stacks`.
pub type StackId = u32;
/// A path of functions, in a view's `nodes`.
pub type NodeId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Kind {
    /// The program's own code.
    #[default]
    Code,
    /// Code in another language, or the kernel's.
    Foreign,
    Assembly,
    Gc,
    /// The profiler couldn't tell what was running.
    Unknown,
    /// Stands for the collapsed functions of a group.
    Group,
}

impl Kind {
    /// The category of code of this kind, in `Profile::category`.
    pub fn category(self) -> CategoryId {
        match self {
            Kind::Unknown | Kind::Group => 0,
            Kind::Code => 1,
            Kind::Foreign => 2,
            Kind::Gc => 3,
            Kind::Assembly => 4,
        }
    }
}

/// An index of `Profile::category`.
pub type CategoryId = u16;

/// The colors of categories, as the Firefox Profiler names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Color {
    #[default]
    Grey,
    DarkGray,
    Yellow,
    Orange,
    Purple,
    Blue,
    LightBlue,
    Green,
    Red,
    LightRed,
    Brown,
    Magenta,
    /// For what is not drawn, as waiting.
    Transparent,
}

impl Color {
    pub fn named(name: &str) -> Self {
        match name {
            "darkgray" | "darkgrey" => Color::DarkGray,
            "yellow" => Color::Yellow,
            "orange" => Color::Orange,
            "purple" => Color::Purple,
            "blue" => Color::Blue,
            "lightblue" => Color::LightBlue,
            "green" => Color::Green,
            "red" => Color::Red,
            "lightred" => Color::LightRed,
            "brown" => Color::Brown,
            "magenta" => Color::Magenta,
            "transparent" => Color::Transparent,
            _ => Color::Grey,
        }
    }
}

/// What code was doing, as the profiler says.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Category {
    pub name: String,
    pub color: Color,
    /// Whether it is waiting, which doesn't count as work.
    pub idle: bool,
}

/// The categories of the kinds of code, which every profile has.
fn kind_categories() -> &'static [Category] {
    use std::sync::OnceLock;
    static CATEGORIES: OnceLock<Vec<Category>> = OnceLock::new();
    CATEGORIES.get_or_init(|| {
        let category = |name: &str, color| Category { name: name.to_owned(), color, idle: false };
        vec![
            category("Unknown", Color::Grey),
            category("Code", Color::Yellow),
            category("Foreign code", Color::Purple),
            category("GC", Color::Orange),
            category("Assembly", Color::Blue),
        ]
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Func {
    pub name: String,
    pub kind: Kind,
    /// The library, package, module or file it belongs to.
    pub group: Option<String>,
    pub file: Option<String>,
    /// Where it starts, from 1.
    pub line: Option<u32>,
    /// The binary that its code is in, in the profile's `libraries`.
    pub library: Option<u32>,
    /// Whether it is foreign code that shows with the program's own when
    /// only that is shown, as the functions of the DOM that JavaScript calls.
    pub with_code: bool,
}

/// A binary that code ran from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Library {
    pub path: String,
    /// In hexadecimal.
    pub build_id: Option<String>,
    /// If the addresses of frames are where it was in memory, and not its
    /// own: where it was, and the offset of its file there.
    pub loaded: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    pub func: FuncId,
    /// The line that was running, or of the call to the next frame.
    pub line: Option<u32>,
    pub address: Option<u64>,
    /// What it was doing, if the profiler says, or else by its function's
    /// kind.
    pub category: Option<CategoryId>,
}

/// Samples in order of time, if it is known. Each one stands for the time
/// since the one before, or since its `starts`.
#[derive(Debug, Default, Clone)]
pub struct Thread {
    pub name: String,
    pub process: Option<String>,
    pub pid: Option<String>,
    pub tid: Option<String>,
    /// In milliseconds since the start of the profile, or empty if unknown.
    pub times: Vec<f64>,
    /// `None` when the thread was idle.
    pub stacks: Vec<Option<StackId>>,
    /// In the profile's unit, or empty if each sample counts as one.
    pub weights: Vec<f64>,
    /// The CPU time that the thread used since the sample before, in
    /// milliseconds, or empty if unknown.
    pub cpu: Vec<Option<f64>>,
    /// When the time that each sample stands for starts: see
    /// `Profile::find_starts`. If empty, at the sample before.
    pub starts: Vec<f64>,
}

impl Thread {
    /// The samples whose time overlaps `range`, or all if times are unknown.
    pub fn samples_in(&self, range: Option<&Range<f64>>) -> Range<usize> {
        let Some(range) = range.filter(|_| self.is_timed()) else {
            return 0..self.stacks.len();
        };
        let start = self.times.partition_point(|&t| t <= range.start);
        let mut end = self.times.partition_point(|&t| t < range.end);
        // The next one, if what it stands for began before the end.
        if end < self.times.len() && self.start(end).is_none_or(|start| start < range.end) {
            end += 1;
        }
        start..end.max(start)
    }

    /// When the time that sample `i` stands for starts, if it is known.
    fn start(&self, i: usize) -> Option<f64> {
        self.starts.get(i).or_else(|| self.times.get(i.checked_sub(1)?)).copied()
    }

    /// The sample that stands for `time`.
    pub fn sample_at(&self, time: f64) -> Option<usize> {
        let i = self.times.partition_point(|&t| t < time);
        (i < self.times.len() && self.start(i).is_none_or(|start| start <= time)).then_some(i)
    }

    pub fn is_timed(&self) -> bool {
        !self.times.is_empty()
    }

    /// When sample `i` starts and ends, if the first one starts at `origin`.
    pub fn span(&self, i: usize, origin: f64) -> Range<f64> {
        self.start(i).unwrap_or(origin)..self.times[i]
    }

    pub fn weight(&self, i: usize) -> f64 {
        self.weights.get(i).copied().unwrap_or(1.0)
    }

    /// The weight of all samples that have a stack.
    pub fn total(&self) -> f64 {
        (0..self.stacks.len()).filter(|&i| self.stacks[i].is_some()).map(|i| self.weight(i)).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    /// Something that the program marked.
    User,
    /// A call to a traced function.
    Trace,
    /// A garbage collection that stopped every thread.
    Gc,
    /// A request over the network, as of a page, from its start to its end.
    Network,
    /// A message from a thread to another, often of another process, from
    /// when it was sent to when it was received, as Firefox marks them.
    Ipc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub kind: MarkerKind,
    /// `None` for the whole program.
    pub thread: Option<usize>,
    pub name: String,
    /// In milliseconds, as the times of samples.
    pub start: f64,
    /// `None` if it had not ended when profiling did.
    pub end: Option<f64>,
    pub details: Option<String>,
    /// Of a request over the network, its parts, in order, if they are known.
    pub phases: Vec<Phase>,
}

/// A part of a request over the network, or of a message to another thread,
/// as Firefox records them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phase {
    pub kind: PhaseKind,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseKind {
    Queued,
    Dns,
    AfterDns,
    Tcp,
    AfterTcp,
    Tls,
    BeforeRequest,
    Waiting,
    Response,
    AfterResponse,
    /// Those of messages.
    SendThread,
    Transfer,
    Delivery,
}

impl PhaseKind {
    /// Those of requests, in the order they happen.
    pub const ALL: [PhaseKind; 10] = [
        PhaseKind::Queued,
        PhaseKind::Dns,
        PhaseKind::AfterDns,
        PhaseKind::Tcp,
        PhaseKind::AfterTcp,
        PhaseKind::Tls,
        PhaseKind::BeforeRequest,
        PhaseKind::Waiting,
        PhaseKind::Response,
        PhaseKind::AfterResponse,
    ];

    /// As the Firefox Profiler names them.
    pub fn name(self) -> &'static str {
        match self {
            PhaseKind::Queued => "Waiting for socket thread",
            PhaseKind::Dns => "DNS request",
            PhaseKind::AfterDns => "After DNS request",
            PhaseKind::Tcp => "TCP connection",
            PhaseKind::AfterTcp => "After TCP connection",
            PhaseKind::Tls => "Establishing TLS session",
            PhaseKind::BeforeRequest => "Waiting for HTTP request",
            PhaseKind::Waiting => "HTTP request and waiting for response",
            PhaseKind::Response => "HTTP response",
            PhaseKind::AfterResponse => "Waiting to transmit the response",
            PhaseKind::SendThread => "Send thread latency",
            PhaseKind::Transfer => "IPC send duration",
            PhaseKind::Delivery => "IPC recv latency",
        }
    }
}

/// A picture of a window when the program drew it, as Firefox takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Screenshot {
    /// In milliseconds, as the times of samples. It shows the window until
    /// the next one of it.
    pub time: f64,
    /// The thread whose process drew it.
    pub thread: usize,
    /// Which window, to tell them apart.
    pub window: String,
    /// The picture, encoded as JPEG or PNG.
    pub image: std::sync::Arc<[u8]>,
}

/// How to draw a counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CounterKind {
    /// Its counts add up to a level, as of memory allocated.
    #[default]
    Accumulated,
    /// Each count is of the time since the one before, as of CPU used.
    Rate,
}

/// What a counter counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CounterUnit {
    #[default]
    Number,
    Bytes,
    /// Of the most, as CPU used.
    Percent,
}

/// A value of a process sampled over time, as Firefox's memory and CPU.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Counter {
    /// As its track shows it, such as "Memory".
    pub name: String,
    pub description: Option<String>,
    /// The main thread of its process.
    pub thread: usize,
    pub kind: CounterKind,
    pub unit: CounterUnit,
    pub color: Color,
    /// In milliseconds, in order.
    pub times: Vec<f64>,
    /// What changed at each time.
    pub counts: Vec<f64>,
    /// How many things did, as allocations, if known.
    pub numbers: Option<Vec<f64>>,
}

impl Counter {
    /// Its level at each time, if its counts add up.
    pub fn levels(&self) -> Vec<f64> {
        let mut level = 0.0;
        self.counts
            .iter()
            .map(|count| {
                level += count;
                level
            })
            .collect()
    }

    /// The rate at each time, per millisecond, with `interval` for the first.
    pub fn rates(&self, interval: f64) -> Vec<f64> {
        let delta = |i: usize| if i == 0 { interval } else { self.times[i] - self.times[i - 1] };
        let rates = self.counts.iter().enumerate();
        rates.map(|(i, count)| count / delta(i).max(1e-9)).collect()
    }

    /// Its values, as the graph shows them: levels or rates.
    pub fn values(&self, interval: f64) -> Vec<f64> {
        match self.kind {
            CounterKind::Accumulated => self.levels(),
            CounterKind::Rate => self.rates(interval),
        }
    }

    /// The bottom and top of its graph when it shows `range`: the least and
    /// most of `values` then, with those just outside it, or 0 for the least
    /// rate.
    pub fn scale(&self, values: &[f64], range: &Range<f64>) -> (f64, f64) {
        let start = self.times.partition_point(|&t| t < range.start).saturating_sub(1);
        let end = (self.times.partition_point(|&t| t <= range.end) + 1).min(values.len());
        let shown = values.get(start..end).unwrap_or(&[]);
        let most = shown.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let least = match self.kind {
            CounterKind::Accumulated => shown.iter().copied().fold(f64::INFINITY, f64::min),
            CounterKind::Rate => 0.0,
        };
        if shown.is_empty() { (0.0, 0.0) } else { (least, most) }
    }

    /// The sample whose value it had at `time`, with `interval` the time
    /// before the first: of a level, the last before; of a rate, the one
    /// that ends the time it is of.
    pub fn sample_at(&self, time: f64, interval: f64) -> Option<usize> {
        let (first, last) = (*self.times.first()?, *self.times.last()?);
        match self.kind {
            CounterKind::Accumulated if time <= last + interval => {
                self.times.partition_point(|&t| t <= time).checked_sub(1)
            }
            CounterKind::Rate if time >= first - interval && time <= last => {
                Some(self.times.partition_point(|&t| t < time))
            }
            _ => None,
        }
    }
}

/// What was sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Threads that use the CPU.
    Cpu,
    /// Every thread, even if it waits.
    Time,
    /// Memory allocated.
    Alloc,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unit {
    #[default]
    Samples,
    Bytes,
    Milliseconds,
}

#[derive(Debug, Default, Clone)]
pub struct Profile {
    /// The format that it was read from.
    pub format: &'static str,
    /// The program that was profiled.
    pub product: Option<String>,
    pub mode: Mode,
    pub unit: Unit,
    /// Time between samples, in milliseconds.
    pub interval: Option<f64>,
    /// When time 0 was, in milliseconds since 1970.
    pub start_time: Option<f64>,
    /// When profiling happened, in milliseconds, or 0 to 0 if unknown.
    pub range: Range<f64>,
    pub funcs: Vec<Func>,
    pub frames: Vec<Frame>,
    /// The binaries of functions, if they are known.
    pub libraries: Vec<Library>,
    /// Paths of frames, outermost first.
    pub stacks: PathTable,
    pub threads: Vec<Thread>,
    /// In the order they began.
    pub markers: Vec<Marker>,
    /// In order of time.
    pub screenshots: Vec<Screenshot>,
    pub counters: Vec<Counter>,
    /// Whether the profiler can record markers, even if there are none.
    pub records_markers: bool,
    /// What was counted, and how often, if the file has more than one thing.
    /// The samples are of the first one, unless the reader chose another.
    pub events: Vec<(String, usize)>,
    /// Categories of code that the profiler has, after those of kinds: see
    /// `category`.
    pub categories: Vec<Category>,
    /// What groups of functions are, such as "library".
    pub group_label: String,
    /// What the program's own code is, such as "JavaScript", if it is known.
    pub code_label: Option<String>,
    /// What else there is to say about reading the file.
    pub warnings: Vec<String>,
    /// If it compares two profiles, the thread whose old samples weigh less
    /// than nothing: see `diff::merge`.
    pub comparison: Option<usize>,
}

impl Profile {
    pub fn is_timed(&self) -> bool {
        self.threads.iter().any(Thread::is_timed)
    }

    /// The usual time between samples of a thread that is running: the lower
    /// quartile, as those that wait may have none for long.
    pub fn usual_gap(&self) -> Option<f64> {
        let gaps = self.threads.iter().flat_map(|t| t.times.windows(2).map(|w| w[1] - w[0]));
        let mut gaps: Vec<f64> = gaps.collect();
        let quarter = gaps.len() / 4;
        if gaps.is_empty() {
            return None;
        }
        Some(*gaps.select_nth_unstable_by(quarter, f64::total_cmp).1)
    }

    /// Find when the time that each sample stands for starts.
    ///
    /// That is when the sample before was taken. But unless every thread was
    /// sampled, even if it waited, one that waits has no samples. So after too
    /// long without them, it is only the CPU time used since.
    pub fn find_starts(&mut self) {
        let Some(usual) = self.usual_gap().or(self.interval) else { return };
        for thread in &mut self.threads {
            let times = &thread.times;
            let start = |i: usize| {
                let time = times[i];
                let Some(last) = i.checked_sub(1).map(|i| times[i]) else {
                    return (time - usual).max(self.range.start.min(time));
                };
                if self.mode == Mode::Time || time - last <= 3.0 * usual {
                    return last;
                }
                let cpu = thread.cpu.get(i).copied().flatten().unwrap_or(0.0);
                last.max(time - cpu.max(usual))
            };
            thread.starts = (0..times.len()).map(start).collect();
        }
    }

    /// Category `id`: one of a kind of code, or of `categories`.
    pub fn category(&self, id: CategoryId) -> &Category {
        let kinds = kind_categories();
        match (id as usize).checked_sub(kinds.len()) {
            None => &kinds[id as usize],
            Some(own) => &self.categories[own],
        }
    }

    /// How many categories there are, with those of kinds.
    pub fn category_count(&self) -> usize {
        kind_categories().len() + self.categories.len()
    }

    /// The first id of the categories of the profiler.
    pub fn own_categories() -> CategoryId {
        kind_categories().len() as CategoryId
    }

    /// The category of a frame.
    pub fn frame_category(&self, frame: FrameId) -> CategoryId {
        let frame = &self.frames[frame as usize];
        frame.category.unwrap_or_else(|| self.funcs[frame.func as usize].kind.category())
    }

    /// The category of a sample with `stack`, that of its innermost frame.
    pub fn stack_category(&self, stack: StackId) -> CategoryId {
        self.frame_category(self.stacks.get(stack).item)
    }

    /// Whether a sample with `stack` was of a thread that waited.
    pub fn is_idle(&self, stack: Option<StackId>) -> bool {
        stack.is_none_or(|stack| self.category(self.stack_category(stack)).idle)
    }

    /// The weight of the samples of `thread` that were working.
    pub fn busy(&self, thread: &Thread) -> f64 {
        let busy = |&i: &usize| !self.is_idle(thread.stacks[i]);
        (0..thread.stacks.len()).filter(busy).map(|i| thread.weight(i)).sum()
    }

    /// Whether some functions are of the program's code and some foreign,
    /// which views can show apart: see `view::Only`.
    pub fn mixes_code(&self) -> bool {
        self.funcs.iter().any(|f| f.kind == Kind::Code)
            && self.funcs.iter().any(|f| f.kind == Kind::Foreign)
    }

    /// What the program's own code is, as "JavaScript", or else "Code".
    pub fn code_name(&self) -> &str {
        self.code_label.as_deref().unwrap_or("Code")
    }

    /// What tells function `id` from others of the same name.
    pub fn place(&self, id: FuncId) -> Option<String> {
        let func = &self.funcs[id as usize];
        match (&func.file, func.line) {
            (Some(file), line) => {
                let name = file.rsplit('/').next().unwrap_or(file);
                Some(line.map_or(name.to_owned(), |line| format!("{name}:{line}")))
            }
            (None, _) => func.group.clone(),
        }
    }

    /// Names of every function, all different: those that many have are
    /// followed by the file, library or number of each.
    pub fn labels(&self) -> Vec<String> {
        let mut counts: HashMap<&str, u32> = HashMap::new();
        for func in &self.funcs {
            *counts.entry(&func.name).or_default() += 1;
        }
        let mut taken: HashMap<String, u32> = HashMap::new();
        let mut labels = Vec::with_capacity(self.funcs.len());
        for (id, func) in self.funcs.iter().enumerate() {
            let mut label = func.name.clone();
            if counts[func.name.as_str()] > 1
                && let Some(place) = self.place(id as FuncId)
            {
                label = format!("{label} ({place})");
            }
            let uses = taken.entry(label.clone()).or_default();
            *uses += 1;
            if *uses > 1 {
                label = format!("{label} <{uses}>");
            }
            labels.push(label);
        }
        labels
    }

    /// The function that stands for the collapsed functions of `group`,
    /// adding it if needed.
    pub fn group_func(&mut self, group: &str) -> FuncId {
        let func = Func { name: group.to_owned(), kind: Kind::Group, ..Func::default() };
        let id = self.funcs.iter().position(|f| *f == func).unwrap_or_else(|| {
            self.funcs.push(func);
            self.funcs.len() - 1
        });
        id as FuncId
    }
}

#[cfg(test)]
mod tests;
