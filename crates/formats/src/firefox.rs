//! Profiles saved by the Firefox Profiler, samply and others, in JSON.
//!
//! This is the "processed" format, described in the Firefox Profiler's
//! repository, in docs-developer/CHANGELOG-formats.md and
//! src/types/profile.ts. Files stay in the version that wrote them, so this
//! reads all versions, up to 79, by looking at which columns the tables have:
//!
//! - Each thread had its own tables and strings. Strings (version 56), then
//!   the others (60) moved to a shared place.
//! - In the stack table, prefixes became relative, with 0 for none (66).
//! - In the frame and function tables, null became a number without meaning,
//!   with a column of flags that tells (71, 75).
//! - Functions had file names, and now indices of a table of sources (58).
//! - Samples can have the time since the previous one instead (50).
//! - Markers had only one time (before 29), and now a start and an end.
//!
//! Not read: allocations, and the original places of code with source maps. The format that Firefox itself writes, "Gecko
//! profiles", is another.

use crate::builder::Builder;
use anyhow::{Context, Result, bail};
use model::text::bytes_text;
use model::{
    CategoryId, Color, Counter, CounterKind, CounterUnit, Frame, Func, FuncId, Kind, Marker,
    MarkerKind, Mode, Phase, PhaseKind, Profile, Screenshot, StackId, Thread, Unit,
};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;
use std::collections::HashMap;
use std::ops::Range;

const VERSION: u32 = 79;

type Column<T> = Option<Vec<Option<T>>>;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Probe {
    meta: Option<Value>,
    /// Their contents don't matter yet.
    threads: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct Root {
    meta: Meta,
    #[serde(default)]
    shared: Option<Part>,
    threads: Vec<Part>,
    #[serde(default)]
    counters: Vec<RawCounter>,
}

/// A value of a process over time, as its memory.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawCounter {
    name: String,
    description: Option<String>,
    pid: Option<Value>,
    main_thread_index: Option<usize>,
    display: Option<CounterDisplay>,
    samples: Option<Samples>,
    /// Where the samples were before version 43.
    sample_groups: Option<Vec<SampleGroup>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct CounterDisplay {
    graph_type: Option<String>,
    unit: Option<String>,
    color: Option<String>,
    label: Option<String>,
    sort_weight: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SampleGroup {
    samples: Samples,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Meta {
    interval: Option<f64>,
    start_time: Option<f64>,
    profiling_start_time: Option<f64>,
    profiling_end_time: Option<f64>,
    product: Option<String>,
    preprocessed_profile_version: Option<u32>,
    categories: Option<Vec<Category>>,
    marker_schema: Option<Vec<Schema>>,
    sample_units: Option<SampleUnits>,
}

#[derive(Deserialize)]
struct Category {
    name: String,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SampleUnits {
    #[serde(rename = "threadCPUDelta")]
    thread_cpu_delta: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Schema {
    name: String,
    table_label: Option<String>,
    chart_label: Option<String>,
    fields: Option<Vec<Field>>,
    data: Option<Vec<Field>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Field {
    key: Option<String>,
    /// Usually a string.
    format: Option<Value>,
}

/// A thread, or the tables that threads share.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Part {
    name: Option<String>,
    process_name: Option<String>,
    /// The site of the pages of its process, as http://example.com.
    #[serde(rename = "eTLD+1")]
    site: Option<String>,
    pid: Option<Value>,
    tid: Option<Value>,
    samples: Samples,
    markers: Markers,
    string_array: Option<Vec<String>>,
    string_table: Option<Vec<String>>,
    sources: Option<Sources>,
    stack_table: Option<StackTable>,
    frame_table: FrameTable,
    func_table: FuncTable,
    resource_table: ResourceTable,
}

impl Part {
    fn strings(&self) -> Option<&[String]> {
        self.string_array.as_deref().or(self.string_table.as_deref())
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Samples {
    stack: Column<i64>,
    time: Column<f64>,
    time_deltas: Column<f64>,
    weight: Column<f64>,
    weight_type: Option<String>,
    #[serde(rename = "threadCPUDelta")]
    thread_cpu_delta: Column<f64>,
    /// Those of counters.
    count: Column<f64>,
    number: Column<f64>,
    /// Only in the format of Firefox itself.
    schema: Option<IgnoredAny>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Markers {
    name: Column<i64>,
    start_time: Column<f64>,
    end_time: Column<f64>,
    time: Column<f64>,
    phase: Column<i64>,
    data: Column<Value>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Sources {
    filename: Column<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct StackTable {
    frame: Vec<usize>,
    prefix: Column<i64>,
    prefix_offset: Column<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FrameTable {
    flags: Column<i64>,
    func: Vec<usize>,
    category: Column<i64>,
    line: Column<i64>,
    address: Column<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FuncTable {
    flags: Column<i64>,
    name: Vec<i64>,
    #[serde(rename = "isJS")]
    is_js: Column<bool>,
    #[serde(rename = "relevantForJS")]
    relevant_for_js: Column<bool>,
    resource: Column<i64>,
    source: Column<i64>,
    file_name: Column<i64>,
    line_number: Column<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ResourceTable {
    name: Column<i64>,
}

fn at<T: Clone>(column: &Column<T>, index: usize) -> Option<T> {
    column.as_ref()?.get(index)?.clone()
}

/// The element of `column` at `index`, which is missing if it is negative.
fn at_index<T: Clone>(column: &Column<T>, index: Option<i64>) -> Option<T> {
    at(column, usize::try_from(index?).ok()?)
}

/// As `at`, but if there is a column of flags, those without `flag` have no
/// value.
fn flagged(column: &Column<i64>, flags: &Column<i64>, index: usize, flag: i64) -> Option<i64> {
    let has = flags.is_none() || at(flags, index).is_some_and(|flags| flags & flag != 0);
    if has { at(column, index) } else { None }
}

fn string(strings: &[String], index: Option<i64>) -> Option<&str> {
    strings.get(usize::try_from(index?).ok()?).map(String::as_str)
}

/// The path in its repository of a file that Mozilla's symbol server names,
/// as git:github.com/mozilla-firefox/firefox:dom/base/Element.cpp:REVISION,
/// or s3:gecko-generated-sources:HASH/dist/include/X.h: for generated ones,
/// or cargo:REGISTRY:CRATE-VERSION:src/lib.rs, or else `name` as it is.
fn source_path(name: &str) -> String {
    let parts: Vec<&str> = name.split(':').collect();
    match parts[..] {
        // Some are ../REVISION//library/std/src/lib.rs.
        ["hg" | "git", _, path, _] => path.rsplit_once("//").map_or(path, |(_, p)| p).to_owned(),
        ["s3", _, path, ""] => path.split_once('/').map_or(path, |(_, path)| path).to_owned(),
        ["cargo", _, crate_, path] => format!("{crate_}/{path}"),
        _ => name.to_owned(),
    }
}

/// The kinds of the categories in `meta`, if eprof wrote the profile.
fn eprof_kinds(meta: &Meta) -> Option<Vec<Kind>> {
    let names: Vec<_> = meta.categories.iter().flatten().map(|c| c.name.as_str()).collect();
    if !names.contains(&"Lisp") || !names.contains(&"Assembly") {
        return None;
    }
    let kind = |name: &&str| match *name {
        "Lisp" | "Emacs Lisp" | "Code" => Some(Kind::Code),
        "Foreign" => Some(Kind::Foreign),
        "Assembly" => Some(Kind::Assembly),
        "GC" => Some(Kind::Gc),
        "Other" => Some(Kind::Unknown),
        _ => None,
    };
    names.iter().map(kind).collect()
}

/// What is known of the profile's functions from the rest of it.
struct Origin<'a> {
    meta: &'a Meta,
    kinds: Option<Vec<Kind>>,
    has_scripts: bool,
    /// The category of frames that have none, and whose callers have none,
    /// if the profile's categories are used.
    default_category: Option<CategoryId>,
    /// How many categories the profile has.
    categories: usize,
}

/// Maps the stacks of some tables to those of the profile, as needed.
struct Mapper<'a> {
    tables: &'a Part,
    strings: &'a [String],
    sources: Option<&'a Sources>,
    funcs: Vec<Option<FuncId>>,
    stacks: Vec<Option<StackId>>,
    /// Of each stack, which frames without one take from their caller.
    categories: Vec<Option<CategoryId>>,
}

/// Whether the Firefox Profiler shows `func` with JavaScript, though it isn't.
fn is_relevant(funcs: &FuncTable, func: usize) -> bool {
    match &funcs.flags {
        Some(_) => at(&funcs.flags, func).is_some_and(|flags| flags & 2 != 0),
        None => at(&funcs.relevant_for_js, func).unwrap_or(false),
    }
}

fn is_script(funcs: &FuncTable, func: usize) -> bool {
    match &funcs.flags {
        Some(_) => at(&funcs.flags, func).is_some_and(|flags| flags & 1 != 0),
        None => at(&funcs.is_js, func).unwrap_or(false),
    }
}

impl<'a> Mapper<'a> {
    fn new(tables: &'a Part, strings: &'a [String], sources: Option<&'a Sources>) -> Self {
        let stacks = tables.stack_table.as_ref().map_or(0, |t| t.frame.len());
        Mapper {
            tables,
            strings,
            sources,
            funcs: vec![None; tables.func_table.name.len()],
            stacks: vec![None; stacks],
            categories: vec![None; stacks],
        }
    }

    fn func(&mut self, builder: &mut Builder, context: &Origin, frame: usize) -> Result<FuncId> {
        let (frames, funcs) = (&self.tables.frame_table, &self.tables.func_table);
        let index = *frames.func.get(frame).context("a stack has no frame")?;
        if let Some(id) = *self.funcs.get(index).context("a frame has no function")? {
            return Ok(id);
        }
        let name = string(self.strings, Some(funcs.name[index])).unwrap_or("[unknown]");
        let resource = flagged(&funcs.resource, &funcs.flags, index, 4);
        let group = at_index(&self.tables.resource_table.name, resource);
        let file = if funcs.source.is_some() {
            let source = flagged(&funcs.source, &funcs.flags, index, 8);
            self.sources.and_then(|sources| at_index(&sources.filename, source))
        } else {
            at(&funcs.file_name, index)
        };
        let category = flagged(&frames.category, &frames.flags, frame, 4);
        let category = category.and_then(|category| usize::try_from(category).ok());
        let is_address = |name: &str| {
            let digits = name.strip_prefix("0x").unwrap_or("");
            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit())
        };
        let category_name = category
            .and_then(|i| context.meta.categories.as_ref()?.get(i))
            .map_or("", |category| &category.name);
        let kind = if let Some(kinds) = &context.kinds {
            category.and_then(|i| kinds.get(i)).copied().unwrap_or(Kind::Unknown)
        } else if is_script(funcs, index) {
            Kind::Code
        } else if is_address(name) {
            Kind::Unknown
        } else if category_name == "Kernel" || context.has_scripts {
            // Set apart what runs the scripts.
            Kind::Foreign
        } else {
            Kind::Code
        };
        let line = flagged(&funcs.line_number, &funcs.flags, index, 16);
        let func = builder.func(Func {
            name: name.to_owned(),
            kind,
            group: string(self.strings, group).map(str::to_owned),
            file: string(self.strings, file).filter(|f| !f.is_empty()).map(source_path),
            line: line.and_then(|line| u32::try_from(line).ok()),
            library: None,
            with_code: !is_script(funcs, index) && is_relevant(funcs, index),
        });
        self.funcs[index] = Some(func);
        Ok(func)
    }

    fn prefix(&self, stack: usize) -> Result<Option<usize>> {
        let table = self.tables.stack_table.as_ref().unwrap();
        let prefix = if table.prefix_offset.is_some() {
            let offset = at(&table.prefix_offset, stack).filter(|&offset| offset > 0);
            offset.map(|offset| stack as i64 - offset)
        } else {
            at(&table.prefix, stack)
        };
        let Some(prefix) = prefix else { return Ok(None) };
        match usize::try_from(prefix) {
            Ok(prefix) if prefix < self.stacks.len() => Ok(Some(prefix)),
            _ => bail!("stack {stack} has a prefix that isn't there"),
        }
    }

    fn stack(&mut self, builder: &mut Builder, context: &Origin, stack: i64) -> Result<StackId> {
        let stack = usize::try_from(stack).ok().filter(|&s| s < self.stacks.len());
        let stack = stack.context("a sample has a stack that isn't there")?;
        // Its callers come first.
        let mut todo = Vec::new();
        let mut next = Some(stack);
        while let Some(id) = next.filter(|&id| self.stacks[id].is_none()) {
            if todo.len() > self.stacks.len() {
                bail!("stack {stack} calls itself");
            }
            todo.push(id);
            next = self.prefix(id)?;
        }
        while let Some(id) = todo.pop() {
            let prefix_index = self.prefix(id)?;
            let prefix = prefix_index.and_then(|prefix| self.stacks[prefix]);
            let frame = self.tables.stack_table.as_ref().unwrap().frame[id];
            let func = self.func(builder, context, frame)?;
            let frames = &self.tables.frame_table;
            let line = flagged(&frames.line, &frames.flags, frame, 16);
            let address = flagged(&frames.address, &frames.flags, frame, 2);
            let category = context.default_category.map(|default| {
                let own = flagged(&frames.category, &frames.flags, frame, 4)
                    .and_then(|category| CategoryId::try_from(category).ok())
                    .filter(|&category| (category as usize) < context.categories)
                    .map(|category| Profile::own_categories() + category);
                own.or_else(|| self.categories[prefix_index?]).unwrap_or(default)
            });
            self.categories[id] = category;
            let frame = Frame {
                func,
                line: line.and_then(|line| u32::try_from(line).ok()),
                address: address.and_then(|address| u64::try_from(address).ok()),
                category,
            };
            self.stacks[id] = Some(builder.stack(prefix, frame));
        }
        Ok(self.stacks[stack].unwrap())
    }
}

/// `value` of a marker's field, in `format`, as text.
fn field_text(value: &Value, format: &str, strings: &[String]) -> String {
    match (value, format) {
        (Value::Number(n), "unique-string" | "flow-id" | "terminating-flow-id") => {
            string(strings, n.as_i64()).unwrap_or("").to_owned()
        }
        (Value::Number(n), "bytes") => bytes_text(n.as_f64().unwrap_or(0.0)),
        (Value::Number(n), "duration" | "time" | "milliseconds") => {
            format!("{:.3} ms", n.as_f64().unwrap_or(0.0))
        }
        (Value::Number(n), _) => n.to_string(),
        (Value::String(s), _) => s.clone(),
        (Value::Bool(b), _) => b.to_string(),
        _ => String::new(),
    }
}

/// `label`, of a schema, with the fields of a marker in place of their names.
fn fill_label(
    label: &str,
    name: &str,
    data: &Value,
    schema: &Schema,
    strings: &[String],
) -> String {
    let mut result = String::new();
    let mut rest = label;
    while let Some((before, after)) = rest.split_once("{marker.") {
        let Some((path, after)) = after.split_once('}') else { break };
        result.push_str(before);
        if path == "name" {
            result.push_str(name);
        } else if let Some(key) = path.strip_prefix("data.") {
            let mut fields = schema.fields.iter().chain(&schema.data).flatten();
            let field = fields.find(|field| field.key.as_deref() == Some(key));
            let format = field.and_then(|f| f.format.as_ref()).and_then(Value::as_str);
            result.push_str(&field_text(&data[key], format.unwrap_or(""), strings));
        }
        rest = after;
    }
    result.push_str(rest);
    result
}

/// What marker `name` with `data` says, besides its name.
fn marker_details(
    name: &str,
    data: &Value,
    schemas: &HashMap<&str, &Schema>,
    strings: &[String],
) -> Option<String> {
    let schema = data["type"].as_str().and_then(|kind| schemas.get(kind));
    let label = schema.and_then(|s| s.table_label.as_ref().or(s.chart_label.as_ref()));
    let text = match label {
        Some(label) => fill_label(label, name, data, schema.unwrap(), strings),
        // A Text marker, from before they had schemas.
        None => data["name"].as_str()?.to_owned(),
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = match text.strip_prefix(name) {
        Some("") => "",
        Some(rest) => [" - ", " — ", ": "]
            .iter()
            .find_map(|separator| rest.strip_prefix(separator))
            .unwrap_or(&text),
        None => &text,
    };
    (!text.is_empty()).then(|| text.to_owned())
}

/// When marker `i` starts, in the time of the file.
fn marker_start(markers: &Markers, i: usize) -> Option<f64> {
    // Before version 29, only data could have an end.
    let data = if markers.phase.is_none() { at(&markers.data, i) } else { None };
    data.and_then(|data| data["startTime"].as_f64())
        .or_else(|| at(&markers.start_time, i))
        .or_else(|| at(&markers.time, i))
}

fn read_markers(
    markers: &Markers,
    thread: usize,
    base: f64,
    strings: &[String],
    schemas: &HashMap<&str, &Schema>,
    by_eprof: bool,
    ipc: &mut Vec<IpcEnd>,
) -> Vec<Marker> {
    let mut result: Vec<Marker> = Vec::new();
    let mut open: HashMap<String, Vec<usize>> = HashMap::new();
    // Requests that started, by their ids.
    let mut requests: HashMap<i64, usize> = HashMap::new();
    let relative = |time: f64| (time - base).max(0.0);
    for i in 0..markers.name.as_ref().map_or(0, Vec::len) {
        let data = at(&markers.data, i).unwrap_or(Value::Null);
        // Those are in their own track: see `read_screenshots`.
        if data["type"] == "CompositorScreenshot" {
            continue;
        }
        let mut name = string(strings, at(&markers.name, i)).unwrap_or("?").to_owned();
        let data_end = data["endTime"].as_f64();
        let (phase, end) = match &markers.phase {
            Some(_) => (at(&markers.phase, i).unwrap_or(0), at(&markers.end_time, i)),
            None => (data_end.is_some() as i64, data_end),
        };
        let start = marker_start(markers, i).map(relative);
        let end = end.map(relative);
        if data["type"] == "UserTiming"
            && let Some(own_name) = data["name"].as_str()
        {
            name = own_name.to_owned();
        }
        if phase == 3 {
            // The end of one that began before, maybe before profiling.
            let Some(end) = end else { continue };
            if let Some(begun) = open.get_mut(&name).and_then(Vec::pop) {
                result[begun].end = Some(end.max(result[begun].start));
                continue;
            }
            let thread = Some(thread);
            let (kind, start, end) = (MarkerKind::User, 0.0, Some(end));
            let phases = Vec::new();
            result.push(Marker { kind, thread, name, start, end, details: None, phases });
            continue;
        }
        let Some(start) = start else { continue };
        if data["type"] == "IPC" {
            // Paired with those of other threads in `ipc_markers`.
            ipc.push(IpcEnd { thread, time: start, data });
            continue;
        }
        if data["type"] == "Network" {
            // As the Firefox Profiler does, one from its start to its end,
            // with what its end says: it may have begun before profiling.
            let id = data["id"].as_i64().unwrap_or(-1);
            let end = end.unwrap_or(start).max(start);
            if data["status"] == "STATUS_START" {
                requests.insert(id, result.len());
                let (thread, details, phases) = (Some(thread), None, Vec::new());
                let kind = MarkerKind::Network;
                result.push(Marker { kind, thread, name, start, end: None, details, phases });
            } else if let Some(begun) = requests.remove(&id) {
                let request = &mut result[begun];
                request.end = Some(end.max(request.start));
                request.details = network_details(&data);
                request.phases = network_phases(&data, request.start..end, base);
            } else {
                let (thread, details) = (Some(thread), network_details(&data));
                let phases = network_phases(&data, start..end, base);
                let (kind, end) = (MarkerKind::Network, Some(end));
                result.push(Marker { kind, thread, name, start, end, details, phases });
            }
            continue;
        }
        // eprof's stopped every thread, and are in all of them.
        let gc = by_eprof && data["type"] == "GC";
        let details = if gc {
            data["details"].as_str().map(str::to_owned)
        } else {
            marker_details(&name, &data, schemas, strings)
        };
        let end = match phase {
            1 => Some(end.unwrap_or(start).max(start)),
            2 => None,
            _ => Some(start),
        };
        if phase == 2 {
            open.entry(name.clone()).or_default().push(result.len());
        }
        result.push(Marker {
            kind: if gc { MarkerKind::Gc } else { MarkerKind::User },
            thread: (!gc).then_some(thread),
            name,
            start,
            end,
            details,
            phases: Vec::new(),
        });
    }
    result
}

/// What a thread marked of a message to another: when it sent or received
/// it, or when it began or ended being sent.
struct IpcEnd {
    thread: usize,
    time: f64,
    data: Value,
}

/// A message, from what each side marked of it.
#[derive(Default)]
struct Message<'a> {
    kind: &'a str,
    sync: bool,
    /// The threads that sent and received it, and when.
    sent: Option<(usize, f64)>,
    received: Option<(usize, f64)>,
    /// When it began and ended being sent, as the sender's I/O marks.
    transfer: [Option<f64>; 2],
    /// The processes it went from and to.
    pids: [&'a str; 2],
}

/// The messages that `ends` tell of, as a marker in each thread that sent
/// or received one, from when it was sent to when it was received, with
/// the parts in between, as the Firefox Profiler shows them.
fn ipc_markers(ends: &[IpcEnd], threads: &[Thread]) -> Vec<Marker> {
    let mut messages: Vec<Message> = Vec::new();
    let mut known: HashMap<(&str, &str, i64, &str), usize> = HashMap::new();
    for end in ends {
        let data = &end.data;
        let (Some(other), Some(pid)) =
            (data["otherPid"].as_str(), threads[end.thread].pid.as_deref())
        else {
            continue;
        };
        let kind = data["messageType"].as_str().unwrap_or("?");
        let sending = data["direction"] == "sending";
        let pids = if sending { [pid, other] } else { [other, pid] };
        let seqno = data["messageSeqno"].as_i64().unwrap_or(-1);
        let index = *known.entry((pids[0], pids[1], seqno, kind)).or_insert_with(|| {
            messages.push(Message { kind, pids, ..Message::default() });
            messages.len() - 1
        });
        let message = &mut messages[index];
        message.sync |= data["sync"].as_bool().unwrap_or(false);
        let at = Some((end.thread, end.time));
        match data["phase"].as_str() {
            Some("transferStart") => message.transfer[0] = Some(end.time),
            Some("transferEnd") => message.transfer[1] = Some(end.time),
            _ if sending => message.sent = message.sent.or(at),
            _ => message.received = message.received.or(at),
        }
    }
    let mut markers = Vec::new();
    for message in messages {
        let steps = [
            (PhaseKind::SendThread, message.sent.map(|(_, time)| time)),
            (PhaseKind::Transfer, message.transfer[0]),
            (PhaseKind::Delivery, message.transfer[1]),
            (PhaseKind::Delivery, message.received.map(|(_, time)| time)),
        ];
        let mut times: Vec<(PhaseKind, f64)> = Vec::new();
        for (kind, time) in steps {
            let Some(time) = time else { continue };
            if times.last().is_none_or(|last| last.1 <= time) {
                times.push((kind, time));
            }
        }
        let (Some(&(_, start)), Some(&(_, end))) = (times.first(), times.last()) else {
            continue;
        };
        let phases = times.windows(2).map(|w| Phase { kind: w[0].0, start: w[0].1, end: w[1].1 });
        let phases: Vec<_> = phases.filter(|phase| phase.end > phase.start).collect();
        let name_of = |side: Option<(usize, f64)>, pid: &str| match side {
            Some((thread, _)) => threads[thread].name.clone(),
            None => format!("process {pid}"),
        };
        let sync = if message.sync { ", sync" } else { "" };
        let sides = [
            (message.sent, "IPC sent", "to", name_of(message.received, message.pids[1])),
            (message.received, "IPC received", "from", name_of(message.sent, message.pids[0])),
        ];
        for (side, name, way, other) in sides {
            let Some((thread, _)) = side else { continue };
            markers.push(Marker {
                kind: MarkerKind::Ipc,
                thread: Some(thread),
                name: name.into(),
                start,
                end: Some(end),
                details: Some(format!("{} {way} {other}{sync}", message.kind)),
                phases: phases.clone(),
            });
        }
    }
    markers
}

/// The parts of a request from `times`, as the end of it says, with each
/// from the time when it began to the next that is known.
fn network_phases(data: &Value, times: Range<f64>, base: f64) -> Vec<Phase> {
    const STARTS: [&str; 10] = [
        "startTime",
        "domainLookupStart",
        "domainLookupEnd",
        "connectStart",
        "tcpConnectEnd",
        "secureConnectionStart",
        "connectEnd",
        "requestStart",
        "responseStart",
        "responseEnd",
    ];
    // Those not known are 0, or missing.
    let mut known: Vec<(PhaseKind, f64)> = vec![(PhaseKind::Queued, times.start)];
    for (kind, key) in PhaseKind::ALL.into_iter().zip(STARTS).skip(1) {
        let Some(time) = data[key].as_f64().filter(|&t| t > 0.0) else { continue };
        let time = (time - base).clamp(times.start, times.end);
        if time >= known.last().unwrap().1 {
            known.push((kind, time));
        }
    }
    if known.len() == 1 {
        return Vec::new();
    }
    let ends = known.iter().skip(1).map(|&(_, time)| time).chain([times.end]);
    let phases = known.iter().zip(ends).map(|(&(kind, start), end)| Phase { kind, start, end });
    phases.filter(|phase| phase.end > phase.start).collect()
}

/// What the end of a request over the network says of it: its status, type,
/// size and protocol, and whether it was cached.
fn network_details(data: &Value) -> Option<String> {
    let mut parts = Vec::new();
    match (data["responseStatus"].as_i64(), data["status"].as_str()) {
        (Some(status), _) => parts.push(status.to_string()),
        (None, Some(status)) if status != "STATUS_STOP" => {
            parts.push(status.trim_start_matches("STATUS_").to_lowercase())
        }
        _ => {}
    }
    parts.extend(data["requestMethod"].as_str().filter(|m| *m != "GET").map(str::to_owned));
    parts.extend(data["contentType"].as_str().filter(|t| !t.is_empty()).map(str::to_owned));
    parts.extend(data["count"].as_f64().map(bytes_text));
    parts.extend(data["httpVersion"].as_str().map(str::to_owned));
    if let Some("Hit" | "MemoryHit" | "DiskStorage" | "Push") = data["cache"].as_str() {
        parts.push("cached".into());
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// The pictures of windows in `markers`, which are data URLs.
fn read_screenshots(
    markers: &Markers,
    thread: usize,
    base: f64,
    strings: &[String],
) -> Vec<Screenshot> {
    let mut shots = Vec::new();
    for i in 0..markers.name.as_ref().map_or(0, Vec::len) {
        let data = at(&markers.data, i).unwrap_or(Value::Null);
        if data["type"] != "CompositorScreenshot" {
            continue;
        }
        // Those that end one have no picture.
        let Some(url) = string(strings, data["url"].as_i64()) else { continue };
        let Some((kind, encoded)) = url.split_once(";base64,") else { continue };
        if !matches!(kind, "data:image/jpeg" | "data:image/png") {
            continue;
        }
        let (Some(time), Some(image)) = (marker_start(markers, i), base64(encoded)) else {
            continue;
        };
        let window = id_text(&Some(data["windowID"].clone())).unwrap_or_default();
        shots.push(Screenshot {
            time: (time - base).max(0.0),
            thread,
            window,
            image: image.into(),
        });
    }
    shots
}

/// The bytes of `text`, in base64, if it is.
fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let text = text.trim_end_matches('=').as_bytes();
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0);
    for &c in text {
        bits = bits << 6 | value(c)? as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    Some(bytes)
}

fn id_text(value: &Option<Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// Names for `threads`, all different, with that of the process if there are
/// many.
fn thread_names(threads: &[&Part]) -> Vec<String> {
    let pids: Vec<_> = threads.iter().map(|t| id_text(&t.pid).unwrap_or_default()).collect();
    let many = pids.iter().any(|pid| *pid != pids[0]);
    let names: Vec<_> = threads
        .iter()
        .zip(&pids)
        .map(|(thread, pid)| {
            let name = thread.name.as_deref().unwrap_or("?");
            let site = thread.site.as_deref().filter(|site| !site.is_empty());
            match site.or(thread.process_name.as_deref()).filter(|process| !process.is_empty()) {
                _ if !many => name.to_owned(),
                // It already says which one it is, as ours from perf do.
                _ if id_text(&thread.tid).is_some_and(|id| name.ends_with(&format!(" {id}"))) => {
                    name.to_owned()
                }
                Some(process) => format!("{name} ({process} {pid})"),
                None => format!("{name} ({pid})"),
            }
        })
        .collect();
    let repeated = |name| names.iter().filter(|other| *other == name).count() > 1;
    let with_id = names.iter().enumerate().map(|(i, name)| {
        let id = id_text(&threads[i].tid).unwrap_or_else(|| format!("#{}", i + 1));
        if repeated(name) { format!("{name} {id}") } else { name.clone() }
    });
    crate::builder::unique(with_id.collect())
}

/// The counters of `root`, as the Firefox Profiler shows them, with
/// `threads` those read and `base` the start of time.
fn read_counters(root: &Root, threads: &[&Part], base: f64) -> Vec<Counter> {
    let mut counters = Vec::new();
    for raw in &root.counters {
        let main = raw.main_thread_index.and_then(|i| root.threads.get(i));
        let same = |part: &&&Part| main.is_some_and(|main| std::ptr::eq(**part, main));
        let pid = |part: &&&Part| raw.pid.is_some() && part.pid == raw.pid;
        let Some(thread) =
            threads.iter().position(|p| same(&p)).or_else(|| threads.iter().position(|p| pid(&p)))
        else {
            continue;
        };
        let groups = raw.sample_groups.iter().flatten().map(|group| &group.samples);
        let Some(samples) = raw.samples.as_ref().or(groups.into_iter().next()) else { continue };
        let display = raw.display.as_ref();
        let text = |field: fn(&CounterDisplay) -> &Option<String>| {
            display.and_then(|d| field(d).as_deref())
        };
        // As versions before 74 drew those that have no display.
        let (kind, unit, color, label) = match raw.name.as_str() {
            "malloc" | "Memory" => (CounterKind::Accumulated, "bytes", "orange", "Memory"),
            "processCPU" => (CounterKind::Rate, "percent", "grey", "Process CPU"),
            _ => (CounterKind::Rate, "", "grey", raw.name.as_str()),
        };
        let kind = match text(|d| &d.graph_type) {
            Some("line-accumulated") => CounterKind::Accumulated,
            Some("line-rate") => CounterKind::Rate,
            _ => kind,
        };
        let unit = match text(|d| &d.unit).unwrap_or(unit) {
            "bytes" => CounterUnit::Bytes,
            "percent" => CounterUnit::Percent,
            _ => CounterUnit::Number,
        };
        let mut counter = Counter {
            name: text(|d| &d.label).unwrap_or(label).to_owned(),
            description: raw.description.clone(),
            thread,
            kind,
            unit,
            color: Color::named(text(|d| &d.color).unwrap_or(color)),
            ..Counter::default()
        };
        let counts = samples.count.iter().flatten();
        let number = |i: usize| at(&samples.number, i).unwrap_or(0.0);
        let mut numbers = Vec::new();
        for (i, (time, count)) in sample_times(samples).into_iter().zip(counts).enumerate() {
            let Some(time) = time else { continue };
            counter.times.push(time - base);
            counter.counts.push(count.unwrap_or(0.0));
            numbers.push(number(i));
        }
        counter.numbers = samples.number.is_some().then_some(numbers);
        if !counter.times.is_empty() {
            let weight = display.and_then(|d| d.sort_weight).unwrap_or(0.0);
            counters.push((weight, counter));
        }
    }
    // As the Firefox Profiler sorts them.
    counters.sort_by(|a, b| a.0.total_cmp(&b.0));
    counters.into_iter().map(|(_, counter)| counter).collect()
}

/// The times of `samples`, in the time of the file.
fn sample_times(samples: &Samples) -> Vec<Option<f64>> {
    if let Some(times) = &samples.time {
        return times.clone();
    }
    let mut time = 0.0;
    let deltas = samples.time_deltas.iter().flatten();
    deltas
        .map(|delta| {
            time += delta.unwrap_or(0.0);
            Some(time)
        })
        .collect()
}

/// What was sampled, from the wall and CPU time between samples.
fn guess_mode(meta: &Meta, threads: &[Thread]) -> Mode {
    // Idle threads are sampled too.
    if meta.product.as_ref().is_some_and(|product| product.starts_with("Firefox")) {
        return Mode::Time;
    }
    let interval = meta.interval.unwrap_or(1.0);
    let (mut known, mut waiting) = (0, 0);
    for thread in threads {
        for (i, times) in thread.times.windows(2).enumerate() {
            if let Some(Some(cpu)) = thread.cpu.get(i + 1) {
                let gap = times[1] - times[0];
                known += 1;
                waiting += (gap <= 3.0 * interval && *cpu < 0.5 * gap) as usize;
            }
        }
    }
    match known {
        0 => Mode::Unknown,
        _ if waiting * 10 > known => Mode::Time,
        _ => Mode::Cpu,
    }
}

fn convert(root: &Root) -> Result<Profile> {
    let meta = &root.meta;
    let has_stacks = |t: &Part| t.samples.stack.iter().flatten().any(Option::is_some);
    let has_markers = |t: &Part| t.markers.name.as_ref().is_some_and(|names| !names.is_empty());
    let threads: Vec<&Part> =
        root.threads.iter().filter(|t| has_stacks(t) || has_markers(t)).collect();
    let shared = root.shared.as_ref();
    let shares_stacks = shared.is_some_and(|shared| shared.stack_table.is_some());
    let scripts =
        |part: &Part| (0..part.func_table.name.len()).any(|func| is_script(&part.func_table, func));
    let kinds = eprof_kinds(meta);
    let categories = meta.categories.as_deref().unwrap_or(&[]);
    // Those of eprof are kinds. The Firefox Profiler gives frames without a
    // category, and without callers that have one, the first grey one.
    let default_category = (kinds.is_none() && !categories.is_empty()).then(|| {
        let grey = categories.iter().position(|c| c.color.as_deref() == Some("grey"));
        Profile::own_categories() + grey.unwrap_or(0) as CategoryId
    });
    let context = Origin {
        meta,
        kinds,
        has_scripts: shared.into_iter().chain(threads.iter().copied()).any(scripts),
        default_category,
        categories: categories.len(),
    };
    let by_eprof = context.kinds.is_some();
    let schemas: HashMap<&str, &Schema> =
        meta.marker_schema.iter().flatten().map(|schema| (schema.name.as_str(), schema)).collect();
    let mut ipc = Vec::new();

    // Time counts from when profiling started, or from the first sample or
    // marker. The Firefox Profiler ignores the start without the end.
    let least = |times: &mut dyn Iterator<Item = f64>| times.reduce(f64::min);
    let times: Vec<_> = threads.iter().map(|t| sample_times(&t.samples)).collect();
    let first_sample = least(&mut times.iter().filter_map(|times| *times.first()?));
    let known = meta.profiling_start_time.zip(meta.profiling_end_time);
    let first_marker = least(&mut threads.iter().flat_map(|thread| {
        let markers = &thread.markers;
        let count = markers.name.as_ref().map_or(0, Vec::len);
        // Those of phase 3 only have an end.
        (0..count)
            .filter(|&i| at(&markers.phase, i) != Some(3))
            .filter_map(|i| marker_start(markers, i))
    }));
    let start = known.map(|(start, _)| start).or(first_marker);
    let base = least(&mut [first_sample, start].into_iter().flatten()).unwrap_or(0.0);

    let mut builder = Builder::default();
    let unit = meta.sample_units.as_ref().and_then(|units| units.thread_cpu_delta.as_deref());
    let cpu_scale = match unit {
        Some("µs" | "us") => Some(1e-3),
        Some("ns") => Some(1e-6),
        _ => None,
    };
    let mut shared_mapper = None;
    let mut timed = true;
    let mut unit: Option<Unit> = None;
    for (index, ((part, name), times)) in
        threads.iter().zip(thread_names(&threads)).zip(&times).enumerate()
    {
        let strings = shared.and_then(Part::strings).or(part.strings()).unwrap_or(&[]);
        let mut own_mapper;
        let mapper = if shares_stacks {
            let shared = shared.unwrap();
            shared_mapper
                .get_or_insert_with(|| Mapper::new(shared, strings, shared.sources.as_ref()))
        } else {
            own_mapper = Mapper::new(part, strings, shared.and_then(|s| s.sources.as_ref()));
            &mut own_mapper
        };
        let samples = &part.samples;
        if has_stacks(part) {
            let own_unit = match samples.weight_type.as_deref() {
                Some("bytes") => Unit::Bytes,
                Some("tracing-ms") => Unit::Milliseconds,
                _ => Unit::Samples,
            };
            if *unit.get_or_insert(own_unit) != own_unit {
                bail!("its threads have samples in different units");
            }
        }
        let mut thread = Thread {
            name,
            process: part.process_name.clone(),
            pid: id_text(&part.pid),
            tid: id_text(&part.tid),
            ..Thread::default()
        };
        for (i, &stack) in samples.stack.iter().flatten().enumerate() {
            let stack = match stack {
                Some(stack) => Some(mapper.stack(&mut builder, &context, stack)?),
                None => None,
            };
            thread.stacks.push(stack);
            if samples.weight.is_some() {
                let weight = at(&samples.weight, i).unwrap_or(0.0);
                if weight < 0.0 {
                    bail!("it compares two profiles, which can't be shown");
                }
                thread.weights.push(weight);
            }
            match times.get(i).copied().flatten() {
                Some(time) => thread.times.push(time - base),
                None => timed = false,
            }
            if let Some(scale) = cpu_scale.filter(|_| samples.thread_cpu_delta.is_some()) {
                thread.cpu.push(at(&samples.thread_cpu_delta, i).map(|delta| delta * scale));
            }
        }
        builder.profile.threads.push(thread);
        let shots = read_screenshots(&part.markers, index, base, strings);
        builder.profile.screenshots.extend(shots);
        builder.profile.markers.extend(read_markers(
            &part.markers,
            index,
            base,
            strings,
            &schemas,
            by_eprof,
            &mut ipc,
        ));
    }
    let messages = ipc_markers(&ipc, &builder.profile.threads);
    builder.profile.markers.extend(messages);
    if by_eprof {
        // Those that stopped every thread are in all of them.
        let mut seen: Vec<Marker> = Vec::new();
        builder.profile.markers.retain(|marker| {
            let new = marker.kind != MarkerKind::Gc || !seen.contains(marker);
            if new && marker.kind == MarkerKind::Gc {
                seen.push(marker.clone());
            }
            new
        });
    }

    builder.profile.counters = read_counters(root, &threads, base);
    let profile = &mut builder.profile;
    profile.screenshots.sort_by(|a, b| a.time.total_cmp(&b.time));
    if default_category.is_some() {
        profile.categories = categories
            .iter()
            .map(|category| model::Category {
                name: category.name.clone(),
                color: Color::named(category.color.as_deref().unwrap_or("")),
                idle: category.name == "Idle",
            })
            .collect();
    }
    profile.format = "Firefox Profiler";
    profile.product = meta.product.clone();
    profile.unit = unit.unwrap_or_default();
    profile.interval = meta.interval.filter(|&interval| interval > 0.0);
    profile.start_time = meta.start_time.filter(|&start| start > 0.0).map(|start| start + base);
    profile.group_label = if by_eprof { "group" } else { "resource" }.into();
    profile.code_label = if by_eprof {
        Some("Lisp".into())
    } else {
        context.has_scripts.then(|| "JavaScript".into())
    };
    if let Some(version) = meta.preprocessed_profile_version.filter(|&version| version > VERSION) {
        let warning =
            format!("version {version} of the format is newer than {VERSION}, the last known");
        profile.warnings.push(warning);
    }
    // The times of a profile of bytes are those of allocations, not of regular
    // samples, which is what the views of time need.
    if profile.unit == Unit::Bytes {
        timed = false;
        profile.mode = Mode::Alloc;
    } else if timed {
        profile.mode = guess_mode(meta, &profile.threads);
    }
    profile.records_markers = timed;
    if !timed {
        profile.threads.iter_mut().for_each(|thread| thread.times.clear());
        profile.markers.clear();
        profile.screenshots.clear();
        profile.counters.clear();
    }
    let mut profile = builder.finish()?;
    if timed {
        profile.range.start = 0.0;
        if let Some((_, end)) = known {
            profile.range.end = profile.range.end.max(end - base);
        }
    }
    Ok(profile)
}

pub fn read(text: &str) -> Result<Option<Profile>> {
    if !text.trim_start().starts_with('{') {
        return Ok(None);
    }
    let Ok(Probe { meta: Some(meta), threads: Some(_) }) = serde_json::from_str(text) else {
        return Ok(None);
    };
    if !meta.is_object() {
        return Ok(None);
    }
    let gecko = "it is as Firefox itself wrote it: open it in the Firefox Profiler, and save it \
                 from there";
    if meta["preprocessedProfileVersion"].is_null() && text.contains("\"schema\"") {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            threads: Vec<RawThread>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct RawThread {
            samples: Value,
        }
        let raw: Raw = serde_json::from_str(text).unwrap_or_default();
        if raw.threads.first().is_some_and(|thread| !thread.samples["schema"].is_null()) {
            bail!(gecko);
        }
    }
    let root: Root = serde_json::from_str(text)
        .context("it looks like a profile of the Firefox Profiler, but can't be read")?;
    if root.threads.iter().any(|thread| thread.samples.schema.is_some()) {
        bail!(gecko);
    }
    convert(&root).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = include_str!("../tests/firefox-old.json");
    const NEW: &str = include_str!("../tests/firefox-new.json");

    fn read_ok(text: &str) -> Profile {
        read(text).unwrap().unwrap()
    }

    /// The thread, time, weight and functions of each sample with a stack.
    fn rows(profile: &Profile) -> Vec<(String, f64, f64, String)> {
        let mut rows = Vec::new();
        for thread in &profile.threads {
            for (i, stack) in thread.stacks.iter().enumerate() {
                let Some(stack) = stack else { continue };
                let frames = profile.stacks.items(*stack).into_iter();
                let names =
                    frames.map(|f| &*profile.funcs[profile.frames[f as usize].func as usize].name);
                let time = thread.times.get(i).copied().unwrap_or(-1.0);
                let names = names.collect::<Vec<_>>().join(";");
                rows.push((thread.name.clone(), time, thread.weight(i), names));
            }
        }
        rows
    }

    #[test]
    fn versions_say_the_same() {
        let (old, new) = (read_ok(OLD), read_ok(NEW));
        assert_eq!(rows(&old), rows(&new));
        assert_eq!(old.funcs, new.funcs);
        assert_eq!(old.markers, new.markers);
        assert_eq!((old.start_time, old.range.clone()), (new.start_time, new.range.clone()));
        let row = |thread: &str, time, stack: &str| (thread.into(), time, 1.0, stack.into());
        assert_eq!(
            rows(&new),
            [
                row("main (app 10)", 0.0, "start;work"),
                row("main (app 10)", 1.0, "start;work2"),
                row("main (app 10)", 3.0, "start;work2"),
                row("other (child 11)", 2.25, "start"),
            ]
        );
        assert_eq!(new.threads[0].stacks[2], None);
        let markers: Vec<_> = new
            .markers
            .iter()
            .map(|m| (&*m.name, m.start, m.end.unwrap(), m.details.as_deref()))
            .collect();
        assert_eq!(
            markers[1..],
            [
                ("Load", 0.5, 2.0, Some("x.org (2.5 kB)")),
                ("Paint", 1.0, 1.0, None),
                ("Paint", 1.5, 2.5, None),
            ]
        );
        assert_eq!((markers[0].0, markers[0].1), ("Load", 0.0));
        assert!((markers[0].2 - 0.2).abs() < 1e-9);
        let funcs: Vec<_> = new
            .funcs
            .iter()
            .map(|f| (&*f.name, f.group.as_deref(), f.kind, f.file.as_deref(), f.line))
            .collect();
        assert_eq!(
            funcs,
            [
                ("start", None, Kind::Foreign, None, None),
                ("work", Some("libapp.so"), Kind::Foreign, Some("/src/app.c"), Some(12)),
                ("work2", Some("https://x.org"), Kind::Code, Some("https://x.org/a.js"), Some(7)),
            ]
        );
        assert_eq!((new.start_time, new.interval), (Some(1000500.0), Some(1.0)));
    }

    #[test]
    fn categories() {
        let names = |profile: &Profile| -> Vec<String> {
            let thread = &profile.threads[0];
            let stacks = thread.stacks.iter().flatten();
            stacks.map(|&s| profile.category(profile.stack_category(s)).name.clone()).collect()
        };
        // work2 is called by start.
        assert_eq!(names(&read_ok(NEW)), ["Other", "Kernel", "Kernel"]);
        // Frames without one have their caller's.
        let flags = r#""flags": [4, 4, 0]},"#;
        let callers = read_ok(&NEW.replace(flags, r#""flags": [4, 0, 0]},"#));
        assert_eq!(names(&callers), ["Kernel", "Kernel", "Kernel"]);
        // Or the first grey one.
        let none = read_ok(&NEW.replace(flags, r#""flags": [0, 0, 0]},"#));
        assert_eq!(names(&none), ["Other", "Other", "Other"]);
        assert_eq!(none.category(none.stack_category(0)).color, Color::Grey);
        // Samples of Idle don't count as work.
        let idle = NEW.replace(
            r#"{"name": "Kernel", "color": "orange"}"#,
            r#"{"name": "Idle", "color": "transparent"}"#,
        );
        let idle = read_ok(&idle);
        assert_eq!(idle.threads[0].total(), 3.0);
        assert_eq!(idle.busy(&idle.threads[0]), 1.0);
    }

    #[test]
    fn code_and_native() {
        assert_eq!(read_ok(NEW).code_label.as_deref(), Some("JavaScript"));
        let with_code = |profile: &Profile| -> Vec<bool> {
            profile.funcs.iter().map(|f| f.with_code).collect()
        };
        assert_eq!(with_code(&read_ok(NEW)), [false, false, false]);
        // Native code that the Firefox Profiler shows with JavaScript.
        let relevant = NEW.replace(r#""flags": [0, 28, 29]"#, r#""flags": [0, 30, 29]"#);
        assert_eq!(with_code(&read_ok(&relevant)), [false, true, false]);
    }

    #[test]
    fn sites_and_sources() {
        let profile = read_ok(&NEW.replace(
            r#""processName": "app","#,
            r#""processName": "app", "eTLD+1": "https://x.org","#,
        ));
        assert_eq!(profile.threads[0].name, "main (https://x.org 10)");
        assert_eq!(
            [
                "git:github.com/mozilla-firefox/firefox:dom/base/Element.cpp:33b3",
                "hg:hg.mozilla.org/mozilla-central:widget/cocoa/nsAppShell.mm:997f",
                "git:github.com/rust-lang/rust:../88f1//library/std/src/thread.rs:88f1",
                "s3:gecko-generated-sources:a5d3/ipc/ipdl/PBackgroundChild.cpp:",
                "cargo:github.com-1ecc6299db9ec823:tokio-1.6.1:src/runtime/task/mod.rs",
                "/src/app.c",
                "https://x.org/a.js",
            ]
            .map(source_path),
            [
                "dom/base/Element.cpp",
                "widget/cocoa/nsAppShell.mm",
                "library/std/src/thread.rs",
                "ipc/ipdl/PBackgroundChild.cpp",
                "tokio-1.6.1/src/runtime/task/mod.rs",
                "/src/app.c",
                "https://x.org/a.js",
            ]
        );
    }

    #[test]
    fn screenshots() {
        let text = NEW
            .replace(r#""x.org"],"#, r#""x.org", "data:image/png;base64,iVBORw==", "Shot"],"#)
            .replace(
                r#""markers": {"length": 0, "name": []}"#,
                r#""markers": {"length": 2, "name": [11, 11],
                  "startTime": [501, 0], "endTime": [0, 502], "phase": [2, 3],
                  "category": [0, 0],
                  "data": [{"type": "CompositorScreenshot", "url": 10, "windowID": "0x1"},
                           {"type": "CompositorScreenshot", "windowID": "0x1"}]}"#,
            );
        let profile = read_ok(&text);
        let shot = Screenshot {
            time: 1.0,
            thread: 1,
            window: "0x1".into(),
            image: b"\x89PNG".to_vec().into(),
        };
        assert_eq!(profile.screenshots, [shot]);
        // They are not markers too.
        assert!(profile.markers.iter().all(|m| m.thread != Some(1)));
        assert_eq!(base64("aGk/"), Some(b"hi?".to_vec()));
        assert_eq!(base64("aGk"), Some(b"hi".to_vec()));
        assert_eq!(base64("a*"), None);
    }

    #[test]
    fn counters() {
        let text = NEW.replace(
            r#""markers": {"length": 0, "name": []}}]}"#,
            r#""markers": {"length": 0, "name": []}}],
            "counters": [
              {"name": "processCPU", "category": "CPU", "pid": "10", "mainThreadIndex": 0,
               "samples": {"length": 2, "time": [501, 502], "count": [5, 7]},
               "display": {"graphType": "line-rate", "unit": "percent", "color": "grey",
                           "label": "Process CPU", "sortWeight": 40}},
              {"name": "malloc", "category": "Memory", "description": "Memory allocated",
               "pid": "11", "mainThreadIndex": 1,
               "sampleGroups": [{"samples": {"length": 3, "timeDeltas": [501, 1, 1],
                                             "count": [100, -20, 5], "number": [3, 1, 2]}}]},
              {"name": "unread", "pid": "99", "mainThreadIndex": 7,
               "samples": {"length": 1, "time": [501], "count": [1]}}]}"#,
        );
        let profile = read_ok(&text);
        let memory = Counter {
            name: "Memory".into(),
            description: Some("Memory allocated".into()),
            thread: 1,
            kind: CounterKind::Accumulated,
            unit: CounterUnit::Bytes,
            color: Color::Orange,
            times: vec![1.0, 2.0, 3.0],
            counts: vec![100.0, -20.0, 5.0],
            numbers: Some(vec![3.0, 1.0, 2.0]),
        };
        let cpu = Counter {
            name: "Process CPU".into(),
            thread: 0,
            kind: CounterKind::Rate,
            unit: CounterUnit::Percent,
            color: Color::Grey,
            times: vec![1.0, 2.0],
            counts: vec![5.0, 7.0],
            ..Counter::default()
        };
        // By the weights of their order, those without first.
        assert_eq!(profile.counters, [memory, cpu]);
    }

    #[test]
    fn network_requests() {
        let text =
            NEW.replace(r#""x.org"],"#, r#""x.org", "Load 1", "Load 2", "Load 3"],"#).replace(
                r#""markers": {"length": 0, "name": []}"#,
                r#""markers": {"length": 4, "name": [10, 11, 10, 12],
                  "startTime": [501, 501.5, 501.2, 502], "endTime": [501.2, 502, 502.5, 502],
                  "phase": [1, 1, 1, 1], "category": [0, 0, 0, 0],
                  "data": [
                    {"type": "Network", "id": 1, "status": "STATUS_START"},
                    {"type": "Network", "id": 2, "status": "STATUS_CANCEL"},
                    {"type": "Network", "id": 1, "status": "STATUS_STOP",
                     "responseStatus": 200, "contentType": "text/html", "count": 2500,
                     "httpVersion": "h2", "cache": "Hit", "startTime": 501,
                     "domainLookupStart": 0, "requestStart": 501.5, "responseStart": 502,
                     "responseEnd": 502.25},
                    {"type": "Network", "id": 3, "status": "STATUS_START"}]}"#,
            );
        let profile = read_ok(&text);
        let requests: Vec<_> = profile
            .markers
            .iter()
            .filter(|m| m.thread == Some(1))
            .map(|m| (m.kind, &*m.name, m.start, m.end, m.details.as_deref()))
            .collect();
        let network = MarkerKind::Network;
        assert_eq!(
            requests,
            [
                (network, "Load 1", 1.0, Some(2.5), Some("200, text/html, 2.5 kB, h2, cached")),
                (network, "Load 2", 1.5, Some(2.0), Some("cancel")),
                (network, "Load 3", 2.0, None, None),
            ]
        );
        let phases = profile.markers.iter().find(|m| m.name == "Load 1").unwrap().phases.clone();
        let phase = |kind, start, end| Phase { kind, start, end };
        assert_eq!(
            phases,
            [
                phase(PhaseKind::Queued, 1.0, 1.5),
                phase(PhaseKind::Waiting, 1.5, 2.0),
                phase(PhaseKind::Response, 2.0, 2.25),
                phase(PhaseKind::AfterResponse, 2.25, 2.5),
            ]
        );
    }

    #[test]
    fn ipc_messages() {
        // Of the second thread, to itself and to a process not profiled.
        let ipc = |time: f64, direction: &str, phase: &str, other: &str, seqno: i64| {
            let kind = if seqno == 1 { "PX::Msg_A" } else { "PX::Msg_B" };
            let data = format!(
                r#"{{"type": "IPC", "startTime": {time}, "endTime": {time}, "otherPid": "{other}",
                    "messageType": "{kind}", "messageSeqno": {seqno}, "direction": "{direction}",
                    "phase": "{phase}", "sync": {}}}"#,
                seqno == 1
            );
            (time, data)
        };
        let ends = [
            ipc(501.0, "sending", "endpoint", "11", 1),
            ipc(501.25, "sending", "transferStart", "11", 1),
            ipc(501.5, "sending", "transferEnd", "11", 1),
            ipc(502.0, "receiving", "endpoint", "11", 1),
            ipc(503.0, "sending", "endpoint", "99", 2),
        ];
        let times: Vec<_> = ends.iter().map(|(time, _)| time.to_string()).collect();
        let data: Vec<_> = ends.iter().map(|(_, data)| data.clone()).collect();
        let markers = format!(
            r#""markers": {{"length": 5, "name": [7, 7, 7, 7, 7], "startTime": [{}],
                "endTime": [0, 0, 0, 0, 0], "phase": [0, 0, 0, 0, 0],
                "category": [0, 0, 0, 0, 0], "data": [{}]}}"#,
            times.join(", "),
            data.join(", ")
        );
        let profile = read_ok(&NEW.replace(r#""markers": {"length": 0, "name": []}"#, &markers));
        let messages: Vec<_> = profile
            .markers
            .iter()
            .filter(|m| m.kind == MarkerKind::Ipc)
            .map(|m| (&*m.name, m.start, m.end, m.details.as_deref().unwrap(), m.phases.len()))
            .collect();
        let (to_itself, received) =
            ("PX::Msg_A to other (child 11), sync", "PX::Msg_A from other (child 11), sync");
        assert_eq!(
            messages,
            [
                ("IPC sent", 1.0, Some(2.0), to_itself, 3),
                ("IPC received", 1.0, Some(2.0), received, 3),
                ("IPC sent", 3.0, Some(3.0), "PX::Msg_B to process 99", 0),
            ]
        );
        let phases = &profile.markers.iter().find(|m| m.kind == MarkerKind::Ipc).unwrap().phases;
        let phase = |kind, start, end| Phase { kind, start, end };
        assert_eq!(
            *phases,
            [
                phase(PhaseKind::SendThread, 1.0, 1.25),
                phase(PhaseKind::Transfer, 1.25, 1.5),
                phase(PhaseKind::Delivery, 1.5, 2.0),
            ]
        );
    }

    #[test]
    fn origin_of_time() {
        let check = |from: &str, to: &str, range, first_sample, start_time| {
            let profile = read_ok(&NEW.replace(from, to));
            assert_eq!(profile.range, range);
            assert_eq!(profile.threads[0].times[0], first_sample);
            assert_eq!(profile.start_time, Some(start_time));
        };
        let meta = "\"startTime\": 1000000,";
        let with = |more: &str| format!("{meta} {more}");
        check(meta, meta, 0.0..3.0, 0.0, 1000500.0);
        let both = with("\"profilingStartTime\": 490, \"profilingEndTime\": 510,");
        check(meta, &both, 0.0..20.0, 10.0, 1000490.0);
        // The Firefox Profiler wants both.
        check(meta, &with("\"profilingStartTime\": 490,"), 0.0..3.0, 0.0, 1000500.0);
        // A marker before the first sample.
        check("500.5, 501", "498, 501", 0.0..5.0, 2.0, 1000498.0);
    }

    fn simple(samples: &str, meta: &str) -> String {
        format!(
            r#"{{"meta": {{"interval": 2, "preprocessedProfileVersion": 56 {meta}}},
 "shared": {{"stringArray": ["a", "b"]}},
 "threads": [{{"name": "t", "samples": {{{samples}}},
  "stackTable": {{"frame": [0, 1], "prefix": [null, 0]}},
  "frameTable": {{"func": [0, 1]}}, "funcTable": {{"name": [0, 1]}}}}]}}"#
        )
    }

    #[test]
    fn weights() {
        let bytes = read_ok(&simple(
            r#""stack": [0, 1, 1], "time": [0, 1, 2], "weight": [100, 2000, 5],
               "weightType": "bytes""#,
            "",
        ));
        assert_eq!((bytes.unit, bytes.mode, bytes.is_timed()), (Unit::Bytes, Mode::Alloc, false));
        assert_eq!(bytes.threads[0].total(), 2105.0);
        let tracing = read_ok(&simple(
            r#""stack": [0, 1], "time": [0, 1], "weight": [11, 1.5], "weightType": "tracing-ms""#,
            "",
        ));
        assert_eq!((tracing.unit, tracing.threads[0].total()), (Unit::Milliseconds, 12.5));
        assert!(
            read(&simple(r#""stack": [0, 1], "time": [0, 1], "weight": [1, -1]"#, "")).is_err()
        );
    }

    #[test]
    fn modes() {
        for (mode, meta, samples) in [
            (
                Mode::Cpu,
                r#", "sampleUnits": {"threadCPUDelta": "ns"}"#,
                r#""threadCPUDelta": [null, 2000000, 1900000, 2000000]"#,
            ),
            (
                Mode::Time,
                r#", "sampleUnits": {"threadCPUDelta": "µs"}"#,
                r#""threadCPUDelta": [null, 2000, 0, 0]"#,
            ),
            (Mode::Time, r#", "product": "Firefox""#, r#""x": 1"#),
            (Mode::Unknown, "", r#""x": 1"#),
        ] {
            let samples = format!(r#""stack": [0, 1, 1, 0], "time": [0, 2, 4, 6], {samples}"#);
            let profile = read_ok(&simple(&samples, meta));
            assert_eq!(profile.mode, mode, "{meta}");
            if mode == Mode::Cpu {
                assert_eq!(profile.threads[0].cpu, [None, Some(2.0), Some(1.9), Some(2.0)]);
            }
        }
    }

    #[test]
    fn detection() {
        for text in [
            "",
            "{}",
            "{\"meta\": {}}",
            "[1, 2]",
            "{broken",
            "a;b 3",
            "{\"traceEvents\": []}",
            "{\"meta\": 3, \"threads\": []}",
        ] {
            assert!(read(text).unwrap().is_none(), "{text:?}");
        }
        let gecko = r#"{"meta": {"version": 34}, "threads": [{"samples":
            {"schema": {"stack": 0}, "data": []}}]}"#;
        assert!(read(gecko).unwrap_err().to_string().contains("Firefox itself"));
        let empty = r#"{"meta": {"preprocessedProfileVersion": 60}, "threads": []}"#;
        assert!(read(empty).unwrap_err().to_string().contains("no samples"));
    }

    #[test]
    fn broken_tables_are_errors() {
        let samples = r#""stack": [0, 1], "time": [0, 1]"#;
        let good = simple(samples, "");
        assert!(read(&good).is_ok());
        for (from, to) in [
            ("\"stack\": [0, 1]", "\"stack\": [0, 7]"),
            ("[null, 0]", "[1, 0]"),
            ("[null, 0]", "[null, 9]"),
            ("\"frame\": [0, 1]", "\"frame\": [0, 5]"),
            ("\"func\": [0, 1]", "\"func\": [0, 5]"),
        ] {
            assert!(good.contains(from));
            assert!(read(&good.replace(from, to)).is_err(), "{from} to {to}");
        }
    }
}
