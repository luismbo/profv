//! Files of eprof, whose manual describes them in "File format".

use crate::builder::{Builder, unique};
use crate::sexp::{self, Value, has_property, property};
use anyhow::{Result, bail, ensure};
use model::text::bytes_text;
use model::{
    Color, Counter, CounterKind, CounterUnit, Frame, Func, Kind, Marker, MarkerKind, Mode, Profile,
    Thread, Unit,
};
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

const VERSION: u32 = 1;

static START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\A(?:\s*;[^\n]*\n)*\s*\(\s*:eprof\s+([0-9]+)").unwrap());

pub fn read(path: &Path, text: &str) -> Result<Option<Profile>> {
    let Some(start) = START.captures(text) else { return Ok(None) };
    if start[1].parse::<u32>().map_or(true, |version| version > VERSION) {
        bail!("it is in a newer version of the .eprof format");
    }
    let wrong = |error| anyhow::anyhow!("this .eprof file is wrong: {error}");
    let data = sexp::read(text).map_err(wrong)?;
    parse(path, data.list()).map_err(wrong).map(Some)
}

fn text(value: &Value) -> Option<String> {
    value.string().map(str::to_owned)
}

fn details(kind: MarkerKind, properties: &[Value]) -> Option<String> {
    if kind != MarkerKind::Gc {
        let mut details = text(property(properties, "details"));
        if *property(properties, "non-local-exit") == Value::True {
            details = Some("did not return normally".into());
        }
        return details;
    }
    let mut parts = Vec::new();
    if let Some(generation) = property(properties, "generation").natural() {
        parts.push(format!("generation {generation}"));
    }
    let usage = |key| property(properties, key).number();
    if let (Some(before), Some(after)) = (usage("usage-before"), usage("usage-after")) {
        parts.push(format!("{} to {}", bytes_text(before), bytes_text(after)));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn markers(list: &Value, thread: Option<usize>, origin: f64) -> Result<Vec<Marker>> {
    let mut markers = Vec::new();
    for value in list.list() {
        let marker = value.list();
        let (Some(name), Some(start)) =
            (marker.get(1).and_then(Value::string), marker.get(2).and_then(Value::number))
        else {
            bail!("{value:?} is not a marker");
        };
        let end = marker.get(3).unwrap_or(&Value::Nil);
        ensure!(*end == Value::Nil || end.number().is_some(), "{value:?} is not a marker");
        let kind = match marker[0].keyword() {
            Some("gc") => MarkerKind::Gc,
            Some("trace") => MarkerKind::Trace,
            _ => MarkerKind::User,
        };
        markers.push(Marker {
            kind,
            thread,
            name: name.to_owned(),
            start: start - origin,
            end: end.number().map(|end| end - origin),
            details: details(kind, marker.get(4..).unwrap_or_default()),
            phases: Vec::new(),
        });
    }
    Ok(markers)
}

/// The counters in `list`, with `main` the thread of those without one, of
/// `threads`.
fn counters(list: &Value, main: usize, threads: usize, origin: f64) -> Result<Vec<Counter>> {
    let mut counters = Vec::new();
    for value in list.list() {
        let properties = value.list();
        let thread = match property(properties, "thread") {
            Value::Nil => Some(main),
            thread => thread.natural().filter(|&t| t < threads),
        };
        let Some(thread) = thread else { bail!("{value:?} is not a counter") };
        let kind = match property(properties, "kind").keyword() {
            Some("rate") => CounterKind::Rate,
            _ => CounterKind::Accumulated,
        };
        let unit = match property(properties, "unit").keyword() {
            Some("bytes") => CounterUnit::Bytes,
            Some("percent") => CounterUnit::Percent,
            _ => CounterUnit::Number,
        };
        // As the Firefox Profiler draws memory, without a color.
        let color = match (kind, unit) {
            (CounterKind::Accumulated, CounterUnit::Bytes) => "orange",
            _ => "grey",
        };
        let mut samples = Vec::new();
        for sample in property(properties, "samples").list() {
            let item = |i| sample.list().get(i).unwrap_or(&Value::Nil);
            let (Some(time), Some(count)) = (item(0).number(), item(1).number()) else {
                bail!("{sample:?} is not a sample of a counter");
            };
            ensure!(
                *item(2) == Value::Nil || item(2).number().is_some(),
                "{sample:?} is not a sample of a counter"
            );
            samples.push((time - origin, count, item(2).number()));
        }
        if samples.is_empty() {
            continue;
        }
        samples.sort_by(|a, b| a.0.total_cmp(&b.0));
        let numbers = samples.iter().map(|s| s.2).collect::<Option<Vec<_>>>();
        counters.push(Counter {
            name: text(property(properties, "name")).unwrap_or_else(|| "Counter".to_owned()),
            description: text(property(properties, "description")),
            thread,
            kind,
            unit,
            color: Color::named(property(properties, "color").string().unwrap_or(color)),
            times: samples.iter().map(|s| s.0).collect(),
            counts: samples.iter().map(|s| s.1).collect(),
            numbers,
        });
    }
    Ok(counters)
}

struct Sample {
    stack: usize,
    time: Option<f64>,
    cpu: Option<f64>,
    count: f64,
}

fn samples(thread: &[Value], stacks: usize) -> Result<Vec<Sample>> {
    let mut samples = Vec::new();
    for value in property(thread, "samples").list() {
        let item = |i| value.list().get(i).unwrap_or(&Value::Nil);
        let is_number = |i| *item(i) == Value::Nil || item(i).number().is_some();
        let count = match item(3) {
            Value::Nil => Some(1),
            count => count.natural(),
        };
        let (Some(stack), Some(count), true) =
            (item(0).natural().filter(|&s| s < stacks), count, is_number(1) && is_number(2))
        else {
            bail!("{value:?} is not a sample, or its stack isn't there");
        };
        if count > 0 {
            let (time, cpu) = (item(1).number(), item(2).number());
            samples.push(Sample { stack, time, cpu, count: count as f64 });
        }
    }
    Ok(samples)
}

fn parse(path: &Path, data: &[Value]) -> Result<Profile> {
    let mut builder = Builder::default();
    let directory = path.parent().unwrap_or(Path::new(""));

    let mut funcs = Vec::new();
    for value in property(data, "functions").list() {
        let Some((name, properties)) = value.list().split_first() else {
            bail!("{value:?} is not a function");
        };
        let Some(name) = name.string() else { bail!("{value:?} is not a function") };
        let file = property(properties, "file").string();
        // Without `Builder::func`, as two functions can look the same.
        builder.profile.funcs.push(Func {
            name: name.to_owned(),
            kind: match property(properties, "kind").keyword() {
                Some("foreign") => Kind::Foreign,
                Some("assembly") => Kind::Assembly,
                Some("gc") => Kind::Gc,
                Some("unknown") => Kind::Unknown,
                _ => Kind::Code,
            },
            group: text(property(properties, "group")),
            file: file.map(|file| directory.join(file).to_string_lossy().into_owned()),
            line: property(properties, "line").natural().map(|line| line as u32),
            library: None,
            with_code: false,
        });
        funcs.push(builder.profile.funcs.len() as u32 - 1);
    }

    let mut stacks = Vec::new();
    for (i, value) in property(data, "stacks").list().iter().enumerate() {
        let item = |n| value.list().get(n).unwrap_or(&Value::Nil);
        let Some(&func) = item(0).natural().and_then(|f| funcs.get(f)) else {
            bail!("stack {i} has no function, or one that isn't there: {value:?}");
        };
        let prefix = match item(1) {
            Value::Nil => None,
            caller => match caller.natural().and_then(|caller| stacks.get(caller)) {
                Some(&prefix) => Some(prefix),
                None => bail!("stack {i} must come after its caller's: {value:?}"),
            },
        };
        let line = item(2).natural().map(|line| line as u32);
        stacks.push(builder.stack(prefix, Frame { func, line, ..Frame::default() }));
    }

    let threads = property(data, "threads").list();
    ensure!(!threads.is_empty(), "it has no threads");
    let read: Result<Vec<_>> = threads.iter().map(|t| samples(t.list(), stacks.len())).collect();
    let mut read = read?;
    ensure!(read.iter().any(|samples| !samples.is_empty()), "it has no samples");
    let bytes = property(data, "unit").keyword() == Some("bytes");
    // The times of a profile of bytes are those of allocations, not of regular
    // samples, which is what the views of time need.
    let timed = !bytes && read.iter().flatten().all(|s| s.time.is_some());
    // Count time from when profiling started, if known.
    let start = property(data, "profiling-start").number();
    let origin = start.unwrap_or(0.0);

    let names = threads.iter().enumerate().map(|(i, thread)| {
        text(property(thread.list(), "name")).unwrap_or_else(|| format!("thread {}", i + 1))
    });
    for ((name, samples), properties) in
        unique(names.collect()).into_iter().zip(&mut read).zip(threads)
    {
        let mut thread = Thread { name, ..Thread::default() };
        if timed {
            samples.sort_by(|a, b| a.time.unwrap().total_cmp(&b.time.unwrap()));
        }
        let has_cpu = samples.iter().any(|s| s.cpu.is_some());
        let has_counts = samples.iter().any(|s| s.count != 1.0);
        let mut last_cpu = None;
        for sample in samples {
            thread.stacks.push(Some(stacks[sample.stack]));
            if timed {
                thread.times.push(sample.time.unwrap() - origin);
            }
            if has_counts {
                thread.weights.push(sample.count);
            }
            if has_cpu {
                thread.cpu.push(sample.cpu.zip(last_cpu).map(|(cpu, last)| cpu - last));
                last_cpu = sample.cpu.or(last_cpu);
            }
        }
        let index = builder.profile.threads.len();
        builder.profile.threads.push(thread);
        if timed {
            let list = property(properties.list(), "markers");
            builder.profile.markers.extend(markers(list, Some(index), origin)?);
        }
    }
    if timed {
        builder.profile.markers.extend(markers(property(data, "markers"), None, origin)?);
        // Those of the process go with its main thread, if known.
        let main = threads.iter().position(|t| *property(t.list(), "main") == Value::True);
        let list = property(data, "counters");
        builder.profile.counters = counters(list, main.unwrap_or(0), threads.len(), origin)?;
    }

    let profile = &mut builder.profile;
    let has_markers = |list: &[Value]| has_property(list, "markers").is_some();
    profile.records_markers = has_markers(data) || threads.iter().any(|t| has_markers(t.list()));
    profile.format = "eprof";
    profile.product = text(property(data, "product"));
    profile.unit = if bytes { Unit::Bytes } else { Unit::Samples };
    profile.mode = match property(data, "mode").keyword() {
        Some("cpu") => Mode::Cpu,
        Some("time") => Mode::Time,
        Some("alloc") => Mode::Alloc,
        _ => Mode::Unknown,
    };
    profile.interval = property(data, "interval").number().filter(|&i| i > 0.0);
    profile.start_time = property(data, "start-time").number().map(|time| time + origin);
    profile.group_label = text(property(data, "group-label")).unwrap_or_else(|| "group".to_owned());
    profile.code_label = Some("Lisp".into());
    let mut profile = builder.finish()?;
    if timed {
        if start.is_some() {
            profile.range.start = 0.0;
        }
        if let Some(end) = property(data, "profiling-end").number() {
            profile.range.end = profile.range.end.max(end - origin);
        }
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    // As Common Lisp prints it.
    const EXAMPLE: &str = r#";;; A summary.

; And more.
(:EPROF 1 :PRODUCT "Lisp 1.0" :LANGUAGE :COMMON-LISP :MODE :TIME
 :INTERVAL 10.0d0 :START-TIME 1000 :PROFILING-START 0 :CASE-FOLDED T
 :SOMETHING-NEW (1 |Two| 3.0)
 :GROUP-LABEL "package" :INTERNAL-GROUPS ("SB-IMPL")
 :FUNCTIONS (("MAIN" :GROUP "CL-USER" :FILE "a.lisp" :LINE 12)
             ("FOO" :GROUP "SWANK" :FILE "/src/b.lisp" :NEW 1)
             ("malloc" :KIND :FOREIGN)
             ("FOO" :GROUP NIL :KIND :ODD))
 :STACKS ((0 NIL 14) (1 0 31) (0 NIL 15) (1 2 33) (2 0) (3 NIL))
 :MARKERS ((:GC "GC" 5 6.0f0 :THREAD "finalizer" :GENERATION 1))
 :COUNTERS ((:NAME "Memory" :KIND :ACCUMULATED :UNIT :BYTES
             :SAMPLES ((20 -512) (10 4096)))
            (:NAME "Allocation" :DESCRIPTION "Bytes, per second" :KIND :RATE
             :UNIT :BYTES :THREAD 1 :COLOR "blue" :SAMPLES ((10 4096 2) (20 0 0)))
            (:NAME "Empty"))
 :THREADS ((:NAME "main" :MAIN T
            :SAMPLES ((3 20.0 1/5) (1 1.0d+1 0.1d0) (4 30 3.0D-1 2))
            :MARKERS ((:USER "phase" 2.0004 NIL :DETAILS "one")
                      (:GC "GC" 25 26)))
           (:SAMPLES ((5 10)))))"#;

    fn read_text(text: &str) -> Result<Option<Profile>> {
        read(Path::new("/dir/x.eprof"), text)
    }

    #[test]
    fn example() {
        let profile = read_text(EXAMPLE).unwrap().unwrap();
        assert_eq!((profile.mode, profile.interval), (Mode::Time, Some(10.0)));
        assert_eq!(profile.start_time, Some(1000.0));
        assert_eq!(profile.group_label, "package");
        let files: Vec<_> = profile.funcs.iter().map(|f| f.file.as_deref()).collect();
        assert_eq!(files, [Some("/dir/a.lisp"), Some("/src/b.lisp"), None, None]);
        assert_eq!(profile.funcs[2].kind, Kind::Foreign);
        let main = &profile.threads[0];
        assert_eq!(main.times, [10.0, 20.0, 30.0]);
        assert_eq!(main.weights, [1.0, 1.0, 2.0]);
        assert_eq!(main.cpu[0], None);
        assert!((main.cpu[1].unwrap() - 0.1).abs() < 1e-9);
        assert_eq!(profile.threads[1].name, "thread 2");
        // Stacks that differ in their lines are different here, and one call
        // node in views.
        assert_ne!(main.stacks[0], main.stacks[1]);
        let view = model::view::View::new(&profile, &Default::default());
        assert_eq!(view.node(main.stacks[0]), view.node(main.stacks[1]));
        let markers: Vec<_> = profile
            .markers
            .iter()
            .map(|m| (m.kind, m.thread, m.start, m.end, m.details.as_deref()))
            .collect();
        assert_eq!(
            markers,
            [
                (MarkerKind::User, Some(0), 2.0004, None, Some("one")),
                (MarkerKind::Gc, None, 5.0, Some(6.0), Some("generation 1")),
                (MarkerKind::Gc, Some(0), 25.0, Some(26.0), None),
            ]
        );
        assert!(profile.records_markers);
        assert_eq!(profile.range, 0.0..30.0);
        let memory = Counter {
            name: "Memory".into(),
            kind: CounterKind::Accumulated,
            unit: CounterUnit::Bytes,
            color: Color::Orange,
            times: vec![10.0, 20.0],
            counts: vec![4096.0, -512.0],
            ..Counter::default()
        };
        let allocation = Counter {
            name: "Allocation".into(),
            description: Some("Bytes, per second".into()),
            thread: 1,
            kind: CounterKind::Rate,
            unit: CounterUnit::Bytes,
            color: Color::Blue,
            times: vec![10.0, 20.0],
            counts: vec![4096.0, 0.0],
            numbers: Some(vec![2.0, 0.0]),
        };
        assert_eq!(profile.counters, [memory, allocation]);
    }

    #[test]
    fn minimal() {
        let text = r#"(:eprof 1 :functions (("a") ("b")) :stacks ((0 nil) (1 0))
 :threads ((:samples ((1 nil nil 12) (0)))))"#;
        let profile = read_text(text).unwrap().unwrap();
        assert_eq!(profile.threads[0].name, "thread 1");
        assert_eq!(profile.threads[0].total(), 13.0);
        assert!(!profile.is_timed() && !profile.records_markers);
    }

    #[test]
    fn counters_need_times() {
        let text = r#"(:eprof 1 :functions (("a")) :stacks ((0 nil))
 :counters ((:name "Memory" :samples ((0 1))))
 :threads ((:samples ((0 nil)))))"#;
        assert!(read_text(text).unwrap().unwrap().counters.is_empty());
    }

    #[test]
    fn wrong() {
        let attempt = |stacks: &str, samples: &str| {
            let text = format!(
                "(:eprof 1 :functions ((\"a\")) :stacks {stacks} :threads ((:samples {samples})))"
            );
            read_text(&text).map_err(|e| e.to_string()).map(|_| ())
        };
        assert_eq!(attempt("((0 nil))", "((0 1))"), Ok(()));
        for (stacks, samples, reason) in [
            ("((1 nil))", "((0))", "stack 0 has no function"),
            ("((0 0))", "((0))", "stack 0 must come after"),
            ("((0 nil))", "((1))", "is not a sample"),
            ("((0 nil))", "((0 \"1\"))", "is not a sample"),
            ("((0 nil))", "()", "no samples"),
            ("((0 nil))", "((0)", "wrong"),
            ("#1=((0 nil) . #1#)", "((0))", "wrong"),
        ] {
            let error = attempt(stacks, samples).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        let counter = |counter: &str| {
            let text = format!(
                "(:eprof 1 :functions ((\"a\")) :stacks ((0 nil)) :counters ({counter}) \
                 :threads ((:samples ((0 1)))))"
            );
            read_text(&text).map_err(|e| e.to_string()).map(|_| ())
        };
        assert_eq!(counter("(:samples ((0 1)))"), Ok(()));
        for (wrong, reason) in [
            ("(:thread 1 :samples ((0 1)))", "is not a counter"),
            ("(:samples ((0)))", "is not a sample of a counter"),
            ("(:samples ((0 1 \"2\")))", "is not a sample of a counter"),
        ] {
            let error = counter(wrong).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        let no_threads = read_text("(:eprof 1 :functions ((\"a\")))").unwrap_err();
        assert!(no_threads.to_string().contains("no threads"));
        assert!(read_text("(:eprof 2)").unwrap_err().to_string().contains("newer"));
        assert!(read_text("(:format 2)").unwrap().is_none());
    }
}
