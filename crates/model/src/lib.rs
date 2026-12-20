//! Profiles, what to show of them, and the layouts of their views, for any
//! interface to draw.
//!
//! A `Profile` has what a profiler recorded. A `View` has its stacks after
//! transforms and filters, and a `CallTree` the samples of some threads and
//! time, over the nodes of a view.

pub mod commands;
pub mod inverted;
pub mod layout;
pub mod paths;
pub mod state;
pub mod stats;
pub mod synthetic;
pub mod text;
pub mod tree;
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Func {
    pub name: String,
    pub kind: Kind,
    /// The library, package, module or file it belongs to.
    pub group: Option<String>,
    pub file: Option<String>,
    /// Where it starts, from 1.
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    pub func: FuncId,
    /// The line that was running, or of the call to the next frame.
    pub line: Option<u32>,
    pub address: Option<u64>,
}

/// Samples in order of time, if it is known. Each one stands for the time
/// since the one before.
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
}

impl Thread {
    /// The samples whose time overlaps `range`, or all if times are unknown.
    pub fn samples_in(&self, range: Option<&Range<f64>>) -> Range<usize> {
        let Some(range) = range.filter(|_| self.is_timed()) else {
            return 0..self.stacks.len();
        };
        let start = self.times.partition_point(|&t| t <= range.start);
        let last = self.times.partition_point(|&t| t < range.end);
        start..(last + 1).min(self.times.len()).max(start)
    }

    pub fn is_timed(&self) -> bool {
        !self.times.is_empty()
    }

    /// When sample `i` starts and ends, if the first one starts at `origin`.
    pub fn span(&self, i: usize, origin: f64) -> Range<f64> {
        let start = if i == 0 { origin } else { self.times[i - 1] };
        start..self.times[i]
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
    /// Paths of frames, outermost first.
    pub stacks: PathTable,
    pub threads: Vec<Thread>,
    /// In the order they began.
    pub markers: Vec<Marker>,
    /// Whether the profiler can record markers, even if there are none.
    pub records_markers: bool,
    /// What was counted, and how often, if the file has more than one thing.
    /// The samples are of the first one, unless the reader chose another.
    pub events: Vec<(String, usize)>,
    /// What groups of functions are, such as "library".
    pub group_label: String,
    /// What else there is to say about reading the file.
    pub warnings: Vec<String>,
}

impl Profile {
    pub fn is_timed(&self) -> bool {
        self.threads.iter().any(Thread::is_timed)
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
