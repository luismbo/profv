//! Writes the Firefox Profiler's format, in version 57, which every later
//! version of it can read. Its contents are those that eprof writes, whose
//! categories tell the reader the kinds of functions.

use anyhow::Result;
use model::{Kind, Marker, MarkerKind, Mode, Profile, StackId, Thread, Unit};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Names and colors. The first one's is that of markers.
const CATEGORIES: [(&str, &str); 7] = [
    ("Lisp", "yellow"),
    ("Foreign", "purple"),
    ("Assembly", "lightblue"),
    ("GC", "orange"),
    ("Emacs Lisp", "yellow"),
    ("Code", "yellow"),
    ("Other", "grey"),
];
const GC: usize = 3;

fn category(kind: Kind) -> usize {
    match kind {
        Kind::Foreign => 1,
        Kind::Assembly => 2,
        Kind::Gc => GC,
        Kind::Code | Kind::Group => 5,
        Kind::Unknown => 6,
    }
}

#[derive(Default)]
struct Strings<'a> {
    list: Vec<&'a str>,
    ids: HashMap<&'a str, usize>,
}

impl<'a> Strings<'a> {
    fn id(&mut self, string: &'a str) -> usize {
        *self.ids.entry(string).or_insert_with(|| {
            self.list.push(string);
            self.list.len() - 1
        })
    }
}

#[derive(Serialize)]
struct Root<'a> {
    meta: Value,
    libs: [(); 0],
    threads: Vec<OutThread>,
    shared: Shared<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shared<'a> {
    string_array: Vec<&'a str>,
}

/// The large tables have types, to take less memory than values.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OutThread {
    #[serde(flatten)]
    rest: Value,
    stack_table: StackTable,
    samples: Samples,
}

#[derive(Serialize, Default)]
struct StackTable {
    frame: Vec<usize>,
    prefix: Vec<Option<usize>>,
    length: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Samples {
    stack: Vec<Option<usize>>,
    time: Vec<f64>,
    weight: Option<Vec<f64>>,
    weight_type: &'static str,
    #[serde(rename = "threadCPUDelta", skip_serializing_if = "Option::is_none")]
    cpu: Option<Vec<Option<f64>>>,
    length: usize,
}

/// New indices, from 0, for the ones used of a table.
struct Used {
    new: Vec<Option<usize>>,
    old: Vec<usize>,
}

impl Used {
    fn new(count: usize) -> Self {
        Used { new: vec![None; count], old: Vec::new() }
    }

    fn id(&mut self, index: usize) -> usize {
        *self.new[index].get_or_insert_with(|| {
            self.old.push(index);
            self.old.len() - 1
        })
    }
}

fn markers<'a>(markers: &[&'a Marker], strings: &mut Strings<'a>) -> Value {
    let is_gc = |marker: &Marker| marker.kind == MarkerKind::Gc;
    let data = markers.iter().map(|marker| {
        let mut data = if is_gc(marker) {
            json!({"type": "GC"})
        } else {
            json!({"type": "UserTiming", "entryType": "measure", "name": marker.name})
        };
        if let Some(details) = &marker.details {
            data["details"] = json!(details);
        }
        data
    });
    json!({
        "data": data.collect::<Vec<_>>(),
        "name": markers.iter().map(|m| strings.id(&m.name)).collect::<Vec<_>>(),
        "startTime": markers.iter().map(|m| m.start).collect::<Vec<_>>(),
        "endTime": markers.iter().map(|m| m.end).collect::<Vec<_>>(),
        // 1 is an interval, and 2 the start of one whose end is unknown.
        "phase": markers.iter().map(|m| if m.end.is_some() { 1 } else { 2 }).collect::<Vec<_>>(),
        "category": markers.iter().map(|m| if is_gc(m) { GC } else { 0 }).collect::<Vec<_>>(),
        "length": markers.len(),
    })
}

fn samples(profile: &Profile, thread: &Thread, stacks: &Used) -> Samples {
    let n = thread.stacks.len();
    let interval = profile.interval.unwrap_or(1.0);
    let stack = |stack: &Option<StackId>| stack.and_then(|stack| stacks.new[stack as usize]);
    Samples {
        stack: thread.stacks.iter().map(stack).collect(),
        time: if thread.is_timed() {
            thread.times.clone()
        } else {
            (0..n).map(|i| i as f64 * interval).collect()
        },
        weight: (!thread.weights.is_empty()).then(|| thread.weights.clone()),
        weight_type: match profile.unit {
            Unit::Samples => "samples",
            Unit::Bytes => "bytes",
            Unit::Milliseconds => "tracing-ms",
        },
        cpu: thread.cpu.iter().any(Option::is_some).then(|| {
            let micros = |cpu: &Option<f64>| cpu.map(|cpu| cpu * 1000.0);
            thread.cpu.iter().map(micros).collect()
        }),
        length: n,
    }
}

fn thread<'a>(profile: &'a Profile, index: usize, strings: &mut Strings<'a>) -> OutThread {
    let thread = &profile.threads[index];
    // Only what the thread uses. Prefixes come before their stacks.
    let mut used = vec![false; profile.stacks.len()];
    thread.stacks.iter().flatten().for_each(|&stack| used[stack as usize] = true);
    for stack in (0..used.len()).rev() {
        if used[stack]
            && let Some(prefix) = profile.stacks.get(stack as StackId).prefix
        {
            used[prefix as usize] = true;
        }
    }
    let mut stacks = Used::new(profile.stacks.len());
    let mut frames = Used::new(profile.frames.len());
    let mut stack_table = StackTable::default();
    for stack in (0..used.len()).filter(|&stack| used[stack]) {
        let node = profile.stacks.get(stack as StackId);
        stacks.id(stack);
        stack_table.frame.push(frames.id(node.item as usize));
        stack_table.prefix.push(node.prefix.and_then(|prefix| stacks.new[prefix as usize]));
    }
    stack_table.length = stack_table.frame.len();
    let mut funcs = Used::new(profile.funcs.len());
    let frame_funcs: Vec<_> =
        frames.old.iter().map(|&f| funcs.id(profile.frames[f].func as usize)).collect();
    let used_frames: Vec<_> = frames.old.iter().map(|&f| &profile.frames[f]).collect();
    let used_funcs: Vec<_> = funcs.old.iter().map(|&f| &profile.funcs[f]).collect();

    // Groups are resources, which can be collapsed.
    let mut resources = Strings::default();
    let func_resources: Vec<_> = used_funcs
        .iter()
        .map(|func| func.group.as_deref().map_or(-1, |group| resources.id(group) as i64))
        .collect();
    let resources = resources.list;

    let shown = |marker: &&Marker| match marker.thread {
        Some(thread) => thread == index,
        // The Firefox Profiler shows the markers of one thread.
        None => marker.kind == MarkerKind::Gc || index == 0,
    };
    let own_markers: Vec<_> = profile.markers.iter().filter(shown).collect();

    let pid = thread.pid.as_deref().unwrap_or("1");
    let process = thread.process.as_deref();
    // The reader adds the process to the names.
    let suffix = match process.filter(|process| !process.is_empty()) {
        Some(process) => format!(" ({process} {pid})"),
        None => format!(" ({pid})"),
    };
    let name = thread.name.strip_suffix(&suffix).unwrap_or(&thread.name);
    let is_main = matches!(name, "main" | "main thread") || thread.tid.as_deref() == Some(pid);
    let (n, m, r) = (used_frames.len(), used_funcs.len(), resources.len());
    let nulls = |count: usize| vec![(); count];
    let category = |f: &usize| category(used_funcs[*f].kind);
    let many = profile.threads.iter().any(|t| t.pid != thread.pid);
    let mut rest = json!({
        "processType": "default",
        "processStartupTime": 0,
        "processShutdownTime": null,
        "registerTime": 0,
        "unregisterTime": null,
        "pausedRanges": [],
        "name": name,
        "isMainThread": is_main,
        "pid": pid,
        "tid": thread.tid.clone().unwrap_or_else(|| (index + 1).to_string()),
        "nativeSymbols":
            {"libIndex": [], "address": [], "name": [], "functionSize": [], "length": 0},
        "frameTable": {
            "address": used_frames
                .iter()
                .map(|frame| {
                    // JavaScript can't tell larger ones, such as the kernel's, apart.
                    let address = frame.address.filter(|address| *address < 1 << 53);
                    address.map_or(-1, |address| address as i64)
                })
                .collect::<Vec<_>>(),
            "inlineDepth": vec![0; n],
            "category": frame_funcs.iter().map(category).collect::<Vec<_>>(),
            "subcategory": vec![0; n],
            "func": frame_funcs,
            "nativeSymbol": nulls(n),
            "innerWindowID": vec![0; n],
            "line": used_frames.iter().map(|frame| frame.line).collect::<Vec<_>>(),
            "column": nulls(n),
            "length": n,
        },
        "funcTable": {
            "isJS": vec![false; m],
            "relevantForJS": vec![false; m],
            "name": used_funcs.iter().map(|f| strings.id(&f.name)).collect::<Vec<_>>(),
            "resource": func_resources,
            "fileName": used_funcs
                .iter()
                .map(|f| f.file.as_deref().map(|file| strings.id(file)))
                .collect::<Vec<_>>(),
            "lineNumber": used_funcs.iter().map(|f| f.line).collect::<Vec<_>>(),
            "columnNumber": nulls(m),
            "length": m,
        },
        "resourceTable": {
            "lib": nulls(r),
            "name": resources.iter().map(|name| strings.id(name)).collect::<Vec<_>>(),
            "host": nulls(r),
            // A library.
            "type": vec![1; r],
            "length": r,
        },
        "showMarkersInTimeline": true,
        "markers": markers(&own_markers, strings),
    });
    // If it isn't known, the product only says something of a single process.
    if let Some(process) = process.or(profile.product.as_deref().filter(|_| !many)) {
        rest["processName"] = json!(process);
    }
    OutThread { rest, stack_table, samples: samples(profile, thread, &stacks) }
}

fn schemas() -> Value {
    let field = |key, label| json!({"key": key, "label": label, "format": "string"});
    json!([
        {
            "name": "GC",
            "tooltipLabel": "GC",
            "chartLabel": "GC",
            "tableLabel": "{marker.data.details}",
            "description": "A garbage collection. All threads stop, and no samples are taken.",
            "display": ["marker-chart", "marker-table", "timeline-overview"],
            "fields": [field("details", "Details")],
        },
        {
            "name": "UserTiming",
            "tooltipLabel": "{marker.data.name}",
            "chartLabel": "{marker.data.name}",
            "tableLabel": "{marker.data.details}",
            "description": "A call to a traced function, or an interval that the program marked.",
            "display": ["marker-chart", "marker-table"],
            "fields": [field("name", "Name"), field("details", "Details")],
        },
    ])
}

/// `profile`, as JSON.
pub fn json(profile: &Profile) -> Result<Vec<u8>> {
    let mut strings = Strings::default();
    let threads = (0..profile.threads.len()).map(|i| thread(profile, i, &mut strings)).collect();
    let categories = CATEGORIES
        .map(|(name, color)| json!({"name": name, "color": color, "subcategories": ["Other"]}));
    let mut meta = json!({
        "interval": profile.interval.unwrap_or(1.0),
        "startTime": profile.start_time.unwrap_or(0.0),
        "processType": 0,
        "product": profile.product.as_deref().unwrap_or("Unknown"),
        "stackwalk": 0,
        "version": 31,
        "preprocessedProfileVersion": 57,
        "categories": categories,
        "markerSchema": schemas(),
        "sampleUnits": {"time": "ms", "eventDelay": "ms", "threadCPUDelta": "µs"},
        "symbolicationNotSupported": true,
        "usesOnlyOneStackType": true,
        "sourceCodeIsNotOnSearchfox": true,
    });
    if profile.is_timed() && profile.mode != Mode::Alloc {
        let times = || profile.threads.iter().flat_map(|thread| &thread.times);
        let from_first = times().any(|time| *time <= profile.range.start);
        let to_last = times().any(|time| *time >= profile.range.end);
        // If they are those of samples, the Firefox Profiler finds them. It
        // leaves out what is at the end, so if there is a sample, go past it.
        if !from_first || !to_last {
            let past = if to_last { profile.interval.unwrap_or(1.0) } else { 0.0 };
            meta["profilingStartTime"] = json!(profile.range.start);
            meta["profilingEndTime"] = json!(profile.range.end + past);
        }
    }
    let shared = Shared { string_array: strings.list };
    Ok(serde_json::to_vec(&Root { meta, libs: [], threads, shared })?)
}

#[cfg(test)]
mod tests {
    use crate::{Options, read, write_file};
    use model::state::{Selection, State};
    use model::view::{Transform, ViewOptions};
    use model::{MarkerKind, Profile};
    use std::path::Path;

    const PROFILE: &str = r#"(:eprof 1 :mode :time :product "sbcl" :profiling-start 0 :profiling-end 40
 :functions (("main" :file "a.lisp" :line 3) ("f;g") ("g" :kind :foreign))
 :stacks ((0 nil) (1 0) (2 0))
 :threads ((:name "main" :samples ((1 10) (1 20) (2 30))
            :markers ((:user "load" 5 25 :details "a.txt") (:user "load" 30 nil)))
           (:name "worker" :samples ((2 10)) :markers nil))
 :markers ((:gc "GC" 12 13)))"#;

    fn profile() -> Profile {
        read(Path::new("/x/a.eprof"), PROFILE.into(), &Options::default()).unwrap()
    }

    fn state(profile: Profile) -> State {
        let selection = Selection::all(&profile);
        State::new(profile, selection, ViewOptions::default())
    }

    /// The names in the stack of each sample of each thread.
    fn stacks(profile: &Profile) -> Vec<Vec<Option<String>>> {
        let name = |f: u32| profile.funcs[profile.frames[f as usize].func as usize].name.clone();
        let text = |stack: u32| {
            profile.stacks.items(stack).into_iter().map(name).collect::<Vec<_>>().join("/")
        };
        let of_thread = |t: &model::Thread| t.stacks.iter().map(|s| s.map(text)).collect();
        profile.threads.iter().map(of_thread).collect()
    }

    #[test]
    fn json_reads_back() {
        let before = profile();
        let json = super::json(&before).unwrap();
        let after = read(Path::new("a.json"), json, &Options::default()).unwrap();
        assert_eq!(stacks(&after), stacks(&before));
        for (a, b) in after.threads.iter().zip(&before.threads) {
            assert_eq!((&a.name, &a.times), (&b.name, &b.times));
        }
        for (a, b) in after.funcs.iter().zip(&before.funcs) {
            assert_eq!((&a.name, a.kind, &a.file, a.line), (&b.name, b.kind, &b.file, b.line));
        }
        assert_eq!(after.markers, before.markers);
        assert_eq!(after.markers.iter().filter(|m| m.kind == MarkerKind::Gc).count(), 1);
        assert_eq!((after.range, after.product), (before.range, before.product));
    }

    #[test]
    fn files() {
        let directory = std::env::temp_dir().join(format!("profv-write-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = |name: &str| directory.join(name);
        let mut state = state(profile());
        state.push_transform(Transform::DropFunction(2));
        let text = write_file(&path("a.folded"), &state, false).unwrap();
        assert!(text.starts_with("Wrote the stacks shown to "), "{text}");
        let written = || std::fs::read_to_string(path("a.folded")).unwrap();
        assert_eq!(written(), "main;f_g 2\n");
        // Files are safe unless one says so.
        state.truncate_transforms(0);
        let error = write_file(&path("a.folded"), &state, false).unwrap_err();
        assert!(error.to_string().ends_with("already exists"));
        assert_eq!(written(), "main;f_g 2\n");
        write_file(&path("a.folded"), &state, true).unwrap();
        assert_eq!(written(), "main;f_g 2\nmain;g 2\n");
        write_file(&path("a.json.gz"), &state, false).unwrap();
        let bytes = std::fs::read(path("a.json.gz")).unwrap();
        assert_eq!(bytes[..2], [0x1f, 0x8b]);
        let again = crate::read_file(&path("a.json.gz"), &Options::default()).unwrap();
        assert_eq!(stacks(&again), stacks(&state.profile));
        for name in ["a.txt", "a", "a.speedscope.json"] {
            assert!(write_file(&path(name), &state, false).is_err());
            assert!(!path(name).exists());
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
