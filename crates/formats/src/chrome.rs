//! Profiles of Chrome and Node: `.cpuprofile` files, which DevTools and
//! `node --cpu-prof` write, and traces, which Chrome's performance panel and
//! `chrome://tracing` save, in the Trace Event Format.
//!
//! A `.cpuprofile` has a tree of nodes, each with a frame, and for each sample
//! the node that was running and the time since the one before.
//!
//! A trace is a list of events, or has one in "traceEvents". Events "Profile"
//! and "ProfileChunk" have profiles as those of `.cpuprofile` files, in
//! pieces, with nodes that name their parent. Events with a duration become
//! markers of their thread. Times are in microseconds.

use crate::builder::{Builder, unique};
use anyhow::{Context, Result, bail};
use model::{Frame, Func, Kind, Marker, MarkerKind, Mode, Profile, StackId, Thread, Unit};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct CallFrame {
    function_name: String,
    url: String,
    /// From 0, or -1 if unknown.
    line_number: Option<i64>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct Node {
    id: u64,
    #[serde(rename = "callFrame")]
    call_frame: CallFrame,
    parent: Option<u64>,
    children: Vec<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct CpuProfile {
    nodes: Vec<Node>,
    start_time: f64,
    samples: Vec<u64>,
    time_deltas: Vec<f64>,
}

/// A profile being read, in pieces or not.
#[derive(Default)]
struct Pieces {
    nodes: Vec<Node>,
    start_time: f64,
    samples: Vec<u64>,
    time_deltas: Vec<f64>,
}

impl Pieces {
    fn add(&mut self, profile: CpuProfile) {
        self.nodes.extend(profile.nodes);
        self.samples.extend(profile.samples);
        self.time_deltas.extend(profile.time_deltas);
    }

    /// Put the samples in `thread`, from `origin`, in microseconds, and say
    /// how many were left out, of nodes that are not there, as happens if a
    /// trace began after the profile did.
    fn read(self, builder: &mut Builder, thread: &mut Thread, origin: f64) -> Result<usize> {
        let mut parents: HashMap<u64, u64> = HashMap::new();
        for node in &self.nodes {
            if let Some(parent) = node.parent {
                parents.insert(node.id, parent);
            }
            for &child in &node.children {
                parents.insert(child, node.id);
            }
        }
        let nodes: HashMap<u64, &Node> = self.nodes.iter().map(|node| (node.id, node)).collect();
        let mut stacks: HashMap<u64, Option<StackId>> = HashMap::new();
        let mut time = self.start_time;
        let mut missing = 0;
        for (i, &sample) in self.samples.iter().enumerate() {
            time += self.time_deltas.get(i).copied().unwrap_or(0.0);
            if !nodes.contains_key(&sample) {
                missing += 1;
                continue;
            }
            let stack = stack_of(builder, sample, &nodes, &parents, &mut stacks)?;
            thread.times.push((time - origin) / 1000.0);
            thread.stacks.push(stack);
        }
        Ok(missing)
    }
}

/// What a frame named so is.
fn kind(name: &str) -> Option<Kind> {
    match name {
        "(root)" | "(idle)" => None,
        "(garbage collector)" => Some(Kind::Gc),
        "(program)" => Some(Kind::Unknown),
        _ if name.starts_with('(') => Some(Kind::Foreign),
        _ => Some(Kind::Code),
    }
}

/// The stack of node `id`, or `None` if it was idle.
fn stack_of(
    builder: &mut Builder,
    id: u64,
    nodes: &HashMap<u64, &Node>,
    parents: &HashMap<u64, u64>,
    stacks: &mut HashMap<u64, Option<StackId>>,
) -> Result<Option<StackId>> {
    // The nodes from `id` up to one whose stack is known.
    let mut path = Vec::new();
    let mut at = Some(id);
    let mut known = None;
    while let Some(id) = at {
        if let Some(&stack) = stacks.get(&id) {
            known = stack;
            break;
        }
        if path.len() > nodes.len() {
            bail!("node {id} is its own parent");
        }
        // A parent that is not there is taken as the root.
        if !nodes.contains_key(&id) {
            break;
        }
        path.push(id);
        at = parents.get(&id).copied();
    }
    let mut stack = known;
    for &id in path.iter().rev() {
        let Some(node) = nodes.get(&id) else { bail!("there is no node {id}") };
        let frame = &node.call_frame;
        let name = &frame.function_name;
        if name == "(idle)" {
            stack = None;
        } else if let Some(kind) = kind(name) {
            let name = if name.is_empty() { "(anonymous)".to_owned() } else { name.clone() };
            let file = (!frame.url.is_empty()).then(|| frame.url.clone());
            let group = file.as_ref().map(|url| url.rsplit('/').next().unwrap_or(url).to_owned());
            let line = frame.line_number.filter(|&line| line >= 0).map(|line| line as u32 + 1);
            let func = builder.func(Func { name, kind, group, file, ..Func::default() });
            if let Some(line) = line {
                builder.saw_line(func, line);
            }
            stack = Some(builder.stack(stack, Frame { func, line, ..Frame::default() }));
        }
        stacks.insert(id, stack);
    }
    Ok(stack)
}

fn finish(mut builder: Builder, format: &'static str, mode: Mode) -> Result<Option<Profile>> {
    let profile = &mut builder.profile;
    profile.format = format;
    profile.mode = mode;
    profile.group_label = "file".into();
    profile.code_label = Some("JavaScript".into());
    builder.finish().map(Some)
}

fn read_cpuprofile(profile: CpuProfile) -> Result<Option<Profile>> {
    let mut builder = Builder::default();
    let mut thread = Thread { name: "main".into(), ..Thread::default() };
    let origin = profile.start_time;
    let mut pieces = Pieces { start_time: profile.start_time, ..Pieces::default() };
    pieces.add(profile);
    let missing = pieces.read(&mut builder, &mut thread, origin)?;
    if missing > 0 {
        builder
            .profile
            .warnings
            .push(format!("left out {missing} samples of nodes that are not there"));
    }
    builder.profile.threads.push(thread);
    finish(builder, "cpuprofile", Mode::Cpu)
}

/// A `.cpuprofile` of Chrome before version 60, with a tree of nodes under
/// "head", times in seconds, and the time of each sample.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldCpuProfile {
    head: OldNode,
    start_time: f64,
    end_time: f64,
    samples: Vec<u64>,
    #[serde(default)]
    timestamps: Vec<f64>,
}

#[derive(Deserialize)]
struct OldNode {
    id: u64,
    #[serde(flatten)]
    call_frame: CallFrame,
    #[serde(default)]
    children: Vec<OldNode>,
}

impl OldCpuProfile {
    fn into_new(self) -> CpuProfile {
        let mut nodes = Vec::new();
        let mut todo = vec![self.head];
        while let Some(node) = todo.pop() {
            let children = node.children.iter().map(|child| child.id).collect();
            nodes.push(Node { id: node.id, call_frame: node.call_frame, parent: None, children });
            todo.extend(node.children);
        }
        let mut start = self.start_time * 1e6;
        let times: Vec<f64> = if self.timestamps.len() >= self.samples.len() {
            // Times of the start and end are in whole seconds in some.
            start = self.timestamps.first().copied().unwrap_or(start);
            self.timestamps[..self.samples.len()].to_vec()
        } else {
            // Spread evenly, as there is nothing else to go by.
            let step = (self.end_time - self.start_time) * 1e6 / self.samples.len().max(1) as f64;
            (1..=self.samples.len()).map(|i| start + step * i as f64).collect()
        };
        let mut last = start;
        let time_deltas = times
            .into_iter()
            .map(|time| {
                let delta = time - last;
                last = time;
                delta
            })
            .collect();
        CpuProfile { nodes, start_time: start, samples: self.samples, time_deltas }
    }
}

/// A number, even if written as a string.
fn lenient<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Event {
    name: String,
    ph: String,
    #[serde(deserialize_with = "lenient")]
    ts: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    dur: Option<f64>,
    pid: Value,
    tid: Value,
    id: Value,
    cat: String,
    args: Value,
}

/// A sample in a trace's own list of them, of a frame in its "stackFrames".
#[derive(Deserialize, Default)]
#[serde(default)]
struct TraceSample {
    #[serde(deserialize_with = "lenient")]
    ts: Option<f64>,
    pid: Value,
    tid: Value,
    sf: Value,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StackFrame {
    name: String,
    category: String,
    parent: Value,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Trace {
    trace_events: Vec<Event>,
    samples: Vec<TraceSample>,
    stack_frames: HashMap<String, StackFrame>,
}

/// A thread of a trace, by process and thread.
type Key = (String, String);

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        value => value.to_string(),
    }
}

fn key(pid: &Value, tid: &Value) -> Key {
    (text(pid), text(tid))
}

/// The threads of a trace, by key.
struct Threads {
    process_names: HashMap<String, String>,
    thread_names: HashMap<Key, String>,
    of: HashMap<Key, usize>,
}

impl Threads {
    fn get(&mut self, builder: &mut Builder, key: &Key) -> usize {
        if let Some(&i) = self.of.get(key) {
            return i;
        }
        let name =
            self.thread_names.get(key).cloned().unwrap_or_else(|| format!("thread {}", key.1));
        let process = self.process_names.get(&key.0).cloned();
        let (pid, tid) = (Some(key.0.clone()), Some(key.1.clone()));
        builder.profile.threads.push(Thread { name, process, pid, tid, ..Thread::default() });
        self.of.insert(key.clone(), builder.profile.threads.len() - 1);
        builder.profile.threads.len() - 1
    }
}

/// The stack of frame `id` of a trace's "stackFrames".
fn trace_stack(
    builder: &mut Builder,
    id: &str,
    frames: &HashMap<String, StackFrame>,
    stacks: &mut HashMap<String, Option<StackId>>,
) -> Result<Option<StackId>> {
    let mut path = Vec::new();
    let mut at = Some(id.to_owned());
    let mut known = None;
    while let Some(id) = at {
        if let Some(&stack) = stacks.get(&id) {
            known = stack;
            break;
        }
        let Some(frame) = frames.get(&id) else { bail!("there is no stack frame {id}") };
        if path.len() > frames.len() {
            bail!("stack frame {id} is its own parent");
        }
        at = (!frame.parent.is_null()).then(|| text(&frame.parent));
        path.push(id);
    }
    let mut stack = known;
    for id in path.into_iter().rev() {
        let frame = &frames[&id];
        let group = (!frame.category.is_empty()).then(|| frame.category.clone());
        let func = builder.func(Func { name: frame.name.clone(), group, ..Func::default() });
        stack = Some(builder.stack(stack, Frame { func, ..Frame::default() }));
        stacks.insert(id, stack);
    }
    Ok(stack)
}

/// Make samples of the time that events with a duration took, nested as
/// they are, for traces that have no samples: one for each time between the
/// start or end of one and the next, which stands for that time.
fn samples_of_durations(builder: &mut Builder, thread: usize, mut events: Vec<&Marker>) {
    let end_of = |marker: &Marker| marker.end.unwrap_or(f64::INFINITY);
    events.sort_by(|a, b| a.start.total_cmp(&b.start).then(end_of(b).total_cmp(&end_of(a))));
    let Some(first) = events.first() else { return };
    let mut samples = Thread {
        times: vec![first.start],
        stacks: vec![None],
        weights: vec![0.0],
        ..Thread::default()
    };
    let mut last = first.start;
    let mut sample = |samples: &mut Thread, stack: Option<StackId>, at: f64| {
        if at > last && at.is_finite() {
            samples.times.push(at);
            samples.stacks.push(stack);
            samples.weights.push(at - last);
            last = at;
        }
    };
    let ends = events.iter().map(|marker| marker.end.unwrap_or(marker.start));
    let finish = ends.fold(first.start, f64::max);
    let mut open: Vec<(f64, StackId)> = Vec::new();
    for marker in events {
        while let Some(&(end, stack)) = open.last()
            && end <= marker.start
        {
            sample(&mut samples, Some(stack), end);
            open.pop();
        }
        let top = open.last().map(|&(_, stack)| stack);
        sample(&mut samples, top, marker.start);
        // Inside the one around it, even if it isn't.
        let end =
            end_of(marker).min(finish).min(open.last().map_or(f64::INFINITY, |&(end, _)| end));
        let group = marker.details.clone();
        let func = builder.func(Func { name: marker.name.clone(), group, ..Func::default() });
        open.push((end, builder.stack(top, Frame { func, ..Frame::default() })));
    }
    while let Some((end, stack)) = open.pop() {
        sample(&mut samples, Some(stack), end);
    }
    let thread = &mut builder.profile.threads[thread];
    (thread.times, thread.stacks, thread.weights) =
        (samples.times, samples.stacks, samples.weights);
}

fn read_trace(trace: Trace) -> Result<Option<Profile>> {
    let mut builder = Builder::default();
    let mut threads =
        Threads { process_names: HashMap::new(), thread_names: HashMap::new(), of: HashMap::new() };
    // Profiles by their id, with their thread, and when they start.
    let mut profiles: Vec<(Value, Key, Option<f64>, Pieces)> = Vec::new();
    let times =
        trace.trace_events.iter().filter(|event| event.ph != "M").filter_map(|event| event.ts);
    let times = times.chain(trace.samples.iter().filter_map(|sample| sample.ts));
    let origin = times.fold(f64::INFINITY, f64::min);
    let origin = if origin.is_finite() { origin } else { 0.0 };
    // Markers, by thread, and those of B events still open.
    let mut markers: Vec<(Key, Marker)> = Vec::new();
    let mut open: HashMap<Key, Vec<usize>> = HashMap::new();
    let ms = |ts: f64| (ts - origin) / 1000.0;
    for event in trace.trace_events {
        let key = key(&event.pid, &event.tid);
        let name = || event.args["name"].as_str().unwrap_or_default().to_owned();
        let profile = |profiles: &mut Vec<(Value, Key, Option<f64>, Pieces)>| match profiles
            .iter()
            .rposition(|(id, ..)| *id == event.id)
        {
            Some(i) => i,
            None => {
                profiles.push((event.id.clone(), key.clone(), None, Pieces::default()));
                profiles.len() - 1
            }
        };
        match (event.ph.as_str(), event.name.as_str()) {
            ("M", "process_name") => {
                threads.process_names.insert(key.0, name());
            }
            ("M", "thread_name") => {
                threads.thread_names.insert(key, name());
            }
            ("P" | "I" | "i", "Profile") => {
                let start = event.args["data"]["startTime"].as_f64().or(event.ts);
                let i = profile(&mut profiles);
                (profiles[i].1, profiles[i].2) = (key, start);
            }
            ("P", "ProfileChunk") => {
                let data = &event.args["data"];
                let mut piece = CpuProfile::default();
                if !data["cpuProfile"].is_null() {
                    piece = serde_json::from_value(data["cpuProfile"].clone())
                        .context("can't read a piece of a profile")?;
                }
                piece.time_deltas =
                    serde_json::from_value(data["timeDeltas"].clone()).unwrap_or_default();
                let i = profile(&mut profiles);
                profiles[i].2 = profiles[i].2.or(event.ts);
                profiles[i].3.add(piece);
            }
            ("X" | "B", _) => {
                let start = ms(event.ts.unwrap_or(origin));
                let end = event.dur.map(|dur| start + dur / 1000.0);
                let details = (!event.cat.is_empty()).then(|| event.cat.clone());
                let marker = Marker {
                    kind: MarkerKind::User,
                    thread: None,
                    name: event.name,
                    start,
                    end,
                    details,
                    phases: Vec::new(),
                };
                if event.ph == "B" {
                    open.entry(key.clone()).or_default().push(markers.len());
                }
                markers.push((key, marker));
            }
            ("E", _) => {
                if let Some(i) = open.get_mut(&key).and_then(Vec::pop) {
                    markers[i].1.end = Some(ms(event.ts.unwrap_or(origin)));
                }
            }
            _ => {}
        }
    }
    let sampled = !profiles.is_empty() || !trace.samples.is_empty();
    let mut missing = 0;
    for (_, key, start, mut pieces) in profiles {
        let i = threads.get(&mut builder, &key);
        let mut thread = std::mem::take(&mut builder.profile.threads[i]);
        pieces.start_time = start.unwrap_or(origin);
        missing += pieces.read(&mut builder, &mut thread, origin)?;
        builder.profile.threads[i] = thread;
    }
    if missing > 0 {
        let warning = format!("left out {missing} samples of nodes that are not in the trace");
        builder.profile.warnings.push(warning);
    }
    let mut stacks = HashMap::new();
    for sample in &trace.samples {
        let i = threads.get(&mut builder, &key(&sample.pid, &sample.tid));
        let stack = match &sample.sf {
            Value::Null => None,
            frame => trace_stack(&mut builder, &text(frame), &trace.stack_frames, &mut stacks)?,
        };
        let thread = &mut builder.profile.threads[i];
        thread.times.push(ms(sample.ts.unwrap_or(origin)));
        thread.stacks.push(stack);
    }
    if sampled {
        // Samples of profiles of the same thread, in order.
        for thread in &mut builder.profile.threads {
            let mut order: Vec<usize> = (0..thread.times.len()).collect();
            order.sort_by(|&a, &b| thread.times[a].total_cmp(&thread.times[b]));
            thread.times = order.iter().map(|&i| thread.times[i]).collect();
            thread.stacks = order.iter().map(|&i| thread.stacks[i]).collect();
        }
        for (key, mut marker) in markers {
            // Only those of threads that have samples can be shown.
            if let Some(&thread) = threads.of.get(&key) {
                marker.thread = Some(thread);
                builder.profile.markers.push(marker);
            }
        }
        builder.profile.records_markers = true;
    } else {
        let mut by_thread: HashMap<&Key, Vec<&Marker>> = HashMap::new();
        for (key, marker) in &markers {
            by_thread.entry(key).or_default().push(marker);
        }
        let mut keys: Vec<_> = by_thread.keys().copied().collect();
        keys.sort();
        for key in keys {
            let i = threads.get(&mut builder, key);
            samples_of_durations(&mut builder, i, by_thread.remove(key).unwrap_or_default());
        }
        if builder.profile.threads.is_empty() {
            bail!("this trace has no samples, nor events with a duration");
        }
        builder.profile.unit = Unit::Milliseconds;
        builder
            .profile
            .warnings
            .push("this trace has no samples: these are the times of its events".into());
    }
    let names = unique(builder.profile.threads.iter().map(|thread| thread.name.clone()).collect());
    for (thread, name) in builder.profile.threads.iter_mut().zip(names) {
        thread.name = name;
    }
    finish(builder, "Chrome trace", if sampled { Mode::Cpu } else { Mode::Time })
}

pub fn read(text: &str) -> Result<Option<Profile>> {
    let start = text.trim_start();
    if start.starts_with('[') {
        let events = match serde_json::from_str::<Vec<Event>>(text) {
            Ok(events) => events,
            // The format lets the end be missing.
            Err(_) => {
                let fixed = format!("{}]", text.trim_end().trim_end_matches(','));
                let Ok(events) = serde_json::from_str::<Vec<Event>>(&fixed) else {
                    return Ok(None);
                };
                events
            }
        };
        if !events.iter().any(|event| !event.ph.is_empty()) {
            return Ok(None);
        }
        return read_trace(Trace { trace_events: events, ..Trace::default() });
    }
    if !start.starts_with('{') {
        return Ok(None);
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Probe {
        trace_events: Option<Value>,
        nodes: Option<Value>,
        head: Option<Value>,
        samples: Option<Value>,
    }
    let Ok(probe) = serde_json::from_str::<Probe>(text) else { return Ok(None) };
    if probe.trace_events.is_some() {
        let trace = serde_json::from_str(text)
            .context("it looks like a Chrome trace, but can't be read")?;
        return read_trace(trace);
    }
    let cpuprofile = "it looks like a .cpuprofile, but can't be read";
    if probe.nodes.is_some() && probe.samples.is_some() {
        return read_cpuprofile(serde_json::from_str(text).context(cpuprofile)?);
    }
    if probe.head.is_some() && probe.samples.is_some() {
        let old: OldCpuProfile = serde_json::from_str(text).context(cpuprofile)?;
        return read_cpuprofile(old.into_new());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(profile: &Profile, thread: usize) -> Vec<(f64, String)> {
        let thread = &profile.threads[thread];
        let name = |f: u32| profile.funcs[profile.frames[f as usize].func as usize].name.clone();
        (0..thread.stacks.len())
            .map(|i| {
                let names = match thread.stacks[i] {
                    Some(stack) => profile.stacks.items(stack).into_iter().map(name).collect(),
                    None => vec![],
                };
                (thread.times[i], names.join(";"))
            })
            .collect()
    }

    fn rows_of(rows: &[(f64, &str)]) -> Vec<(f64, String)> {
        rows.iter().map(|&(time, stack)| (time, stack.to_owned())).collect()
    }

    #[test]
    fn cpuprofile() {
        let text = r#"{"nodes": [
            {"id": 1, "callFrame": {"functionName": "(root)", "url": "", "lineNumber": -1}, "children": [2, 3, 5]},
            {"id": 2, "callFrame": {"functionName": "main", "url": "file:///a/b.js", "lineNumber": 9}, "children": [4]},
            {"id": 3, "callFrame": {"functionName": "(idle)"}},
            {"id": 4, "callFrame": {"functionName": "", "url": "file:///a/b.js", "lineNumber": 20}},
            {"id": 5, "callFrame": {"functionName": "(garbage collector)"}}],
            "startTime": 1000, "endTime": 5000, "samples": [2, 4, 3, 5], "timeDeltas": [1000, 1000, 1000, 1000]}"#;
        let profile = read(text).unwrap().unwrap();
        let expected =
            [(1.0, "main"), (2.0, "main;(anonymous)"), (3.0, ""), (4.0, "(garbage collector)")];
        assert_eq!(rows(&profile, 0), rows_of(&expected));
        let main = &profile.funcs[0];
        assert_eq!((main.group.as_deref(), main.line), (Some("b.js"), Some(10)));
        assert_eq!(profile.funcs[2].kind, Kind::Gc);
    }

    #[test]
    fn trace() {
        let text = r#"{"traceEvents": [
            {"ph": "M", "name": "thread_name", "pid": 1, "tid": 7, "args": {"name": "CrRendererMain"}},
            {"ph": "M", "name": "process_name", "pid": 1, "args": {"name": "Renderer"}},
            {"ph": "P", "name": "Profile", "id": "0x1", "pid": 1, "tid": 7, "ts": 1000,
             "args": {"data": {"startTime": 1000}}},
            {"ph": "P", "name": "ProfileChunk", "id": "0x1", "pid": 1, "tid": 7, "ts": 1500,
             "args": {"data": {"cpuProfile": {"nodes": [
                {"id": 1, "callFrame": {"functionName": "(root)"}},
                {"id": 2, "callFrame": {"functionName": "run"}, "parent": 1}],
               "samples": [2, 2]}, "timeDeltas": [500, 500]}}},
            {"ph": "P", "name": "ProfileChunk", "id": "0x1", "pid": 1, "tid": 7, "ts": 2500,
             "args": {"data": {"cpuProfile": {"nodes": [
                {"id": 3, "callFrame": {"functionName": "step"}, "parent": 2}],
               "samples": [3]}, "timeDeltas": [500]}}},
            {"ph": "X", "name": "Layout", "cat": "blink", "pid": 1, "tid": 7, "ts": 1200, "dur": 300},
            {"ph": "B", "name": "Load", "pid": 1, "tid": 7, "ts": 1100},
            {"ph": "E", "pid": 1, "tid": 7, "ts": 2100},
            {"ph": "X", "name": "Elsewhere", "pid": 2, "tid": 1, "ts": 1200, "dur": 300}]}"#;
        let profile = read(text).unwrap().unwrap();
        let thread = &profile.threads[0];
        assert_eq!(
            (thread.name.as_str(), thread.process.as_deref()),
            ("CrRendererMain", Some("Renderer"))
        );
        assert_eq!(rows(&profile, 0), rows_of(&[(0.5, "run"), (1.0, "run"), (1.5, "run;step")]));
        let markers: Vec<_> =
            profile.markers.iter().map(|m| (m.name.as_str(), m.start, m.end)).collect();
        assert_eq!(markers, [("Load", 0.1, Some(1.1)), ("Layout", 0.2, Some(0.5))]);
        assert_eq!(profile.markers[1].details.as_deref(), Some("blink"));
    }

    #[test]
    fn old_cpuprofile() {
        let text = r#"{"head": {"functionName": "(root)", "url": "", "lineNumber": 0, "id": 1,
            "children": [{"functionName": "a", "url": "", "lineNumber": 0, "id": 2, "children": [
              {"functionName": "b", "url": "", "lineNumber": 5, "id": 3, "children": []}]}]},
            "startTime": 1, "endTime": 1.004, "samples": [2, 3], "timestamps": [1001000, 1003000]}"#;
        let profile = read(text).unwrap().unwrap();
        assert_eq!(rows(&profile, 0), rows_of(&[(0.0, "a"), (2.0, "a;b")]));
    }

    #[test]
    fn samples_of_a_trace() {
        let text = r#"{"traceEvents": [{"name": "thread_name", "ph": "M", "pid": 1, "tid": "7",
              "ts": "100", "args": {"name": "js"}}],
            "samples": [{"ts": "1000", "pid": 1, "tid": "7", "sf": 2},
                        {"ts": "3000", "pid": 1, "tid": "7", "sf": "1"}],
            "stackFrames": {"1": {"name": "main", "category": "JavaScript"},
                            "2": {"name": "f", "parent": 1}}}"#;
        let profile = read(text).unwrap().unwrap();
        assert_eq!(profile.threads[0].name, "js");
        assert_eq!(rows(&profile, 0), rows_of(&[(0.0, "main;f"), (2.0, "main")]));
    }

    #[test]
    fn durations_without_samples() {
        // Cut short, as the format allows.
        let text = r#"[
            {"pid": 0, "tid": 0, "ph": "B", "name": "a", "ts": 0},
            {"pid": 0, "tid": 0, "ph": "X", "name": "b", "ts": 1000, "dur": 2000},
            {"pid": 0, "tid": 0, "ph": "X", "name": "c", "ts": 1000, "dur": 500},
            {"pid": 0, "tid": 0, "ph": "E", "name": "a", "ts": 4000},"#;
        let profile = read(text).unwrap().unwrap();
        let rows = rows(&profile, 0);
        let expected = [(0.0, ""), (1.0, "a"), (1.5, "a;b;c"), (3.0, "a;b"), (4.0, "a")];
        assert_eq!(rows, rows_of(&expected));
        assert_eq!((profile.mode, profile.unit), (Mode::Time, Unit::Milliseconds));
        assert!(profile.markers.is_empty());
    }

    #[test]
    fn detection() {
        assert!(read(r#"{"meta": {}, "threads": []}"#).unwrap().is_none());
        assert!(read("[1, 2]").unwrap().is_none());
        assert!(read(r#"[{"ph": "M", "name": "thread_name", "ts": 1}]"#).is_err());
    }
}
