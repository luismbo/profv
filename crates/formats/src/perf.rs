//! The output of Linux's `perf script`.
//!
//! For each sample, it has a line with the thread, time and event, and then,
//! with -g, the stack, innermost frame first:
//!
//! ```text
//! nginx  1234/1235 [003] 5180.246721:     250000 cycles:P:
//!         ffffffff81a0 do_syscall_64+0x5b ([kernel.kallsyms])
//!             7f3c1a2b write+0x4f (/usr/lib/libc.so.6)
//!             55d0c3a1 main+0x1d (/usr/sbin/nginx)
//! ```
//!
//! Which fields there are depends on the version of perf and on options. This
//! needs the thread and the event, and the CPU or the time. It also reads the
//! source lines that `-F +srcline` adds after frames.
//!
//! Every sample counts as one: the number before the event, how many of them
//! the sample stands for, is ignored, as the stackcollapse scripts do.

use crate::Options;
use crate::builder::Builder;
use anyhow::{Result, bail};
use model::{Frame, Func, Kind, Mode, Profile, Thread};
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

static SAMPLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^[ \t]*(?<command>[^ \t#].*?)[ \t]+",
        r"(?:(?<pid>-?[0-9]+)/)?(?<tid>-?[0-9]+)[ \t]+",
        r"(?:\[(?<cpu>[0-9]+)\](?:[ \t]+[^ \t]+)??", // and flags
        r"(?:[ \t]+(?<time>[0-9]+\.[0-9]+):)?",
        r"|(?<time2>[0-9]+\.[0-9]+):", // without the CPU
        r")[ \t]+",
        r"(?:[0-9]+[ \t]+)?", // period
        r"(?<event>[^ \t]*[a-zA-Z][^ \t]*):",
        r"(?:[ \t]+(?<rest>.*))?$"
    ))
    .unwrap()
});
/// What follows the address in a frame: function, library.
static FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.*?)(?:\+0x[0-9a-f]+)? \(([^()]*(?: \(deleted\))?)\)[ \t\r]*$").unwrap()
});
static OFFSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\+0x[0-9a-f]+$").unwrap());
/// The source line of the frame before.
static SOURCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t]+([^ \t].*):([0-9]+)( \(inlined\))?[ \t\r]*$").unwrap());
static HYBRID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^cpu(?:_core|_atom)?/([^/]*)/.*$").unwrap());
static MODIFIERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":[ukhGHpPSDIeW]+$").unwrap());

/// `event` without what does not change what it counts: the kind of core, as
/// hybrid processors have an event for each, and modifiers such as those for
/// precision.
fn event_name(event: &str) -> String {
    let name = HYBRID.replace(event, "$1");
    MODIFIERS.replace(&name, "").into_owned()
}

/// A frame as in the file, whose strings are those of the text.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Line<'a> {
    address: &'a str,
    text: &'a str,
    place: Option<(&'a str, u32)>,
    inlined: bool,
}

/// The address of a frame, and what follows it.
fn split_frame(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches([' ', '\t']);
    let end = line.find(|c: char| !matches!(c, '0'..='9' | 'a'..='f'))?;
    let (address, rest) = line.split_at(end);
    let text = rest.trim_start_matches([' ', '\t']);
    (end > 0 && rest.len() > text.len() && !text.is_empty()).then_some((address, text))
}

/// The function of a frame, and whether it was inlined in its caller.
fn parse_function(address: &str, text: &str) -> (Func, bool) {
    let func = |name: &str, group: Option<&str>, kind| Func {
        name: name.to_owned(),
        kind,
        group: group.map(str::to_owned),
        ..Func::default()
    };
    let Some(m) = FUNCTION.captures(text) else {
        // An inlined function, if source lines are shown: the next line says
        // so.
        return (func(&OFFSET.replace(text.trim(), ""), None, Kind::Code), false);
    };
    let (name, library) = (&m[1], m.get(2).unwrap().as_str());
    let is_kernel = |s: &str| s.starts_with("[kernel") || s.starts_with("[guest.kernel");
    let path = library.strip_suffix(" (deleted)").unwrap_or(library);
    let mut group = if path.starts_with('[') { path } else { path.rsplit('/').next().unwrap() };
    // Its modules are in the same half of the addresses.
    let kernel = is_kernel(library)
        || (address.len() == 16 && address.starts_with("ffff") && library != "[vsyscall]");
    if is_kernel(group) || group.starts_with("vmlinux") {
        group = "kernel";
    }
    let known = !matches!(group, "[unknown]" | "");
    if library == "inlined" {
        (func(name, None, Kind::Code), true)
    } else if matches!(name, "[unknown]" | "") {
        if known {
            let name = format!("[{}]", group.trim_matches(['[', ']']));
            (func(&name, Some(group), Kind::Unknown), false)
        } else {
            (func("[unknown]", None, Kind::Unknown), false)
        }
    } else {
        let kind = if kernel { Kind::Foreign } else { Kind::Code };
        (func(name, known.then_some(group), kind), false)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ThreadId {
    Thread(i64),
    /// Each CPU has an idle thread, all with id 0.
    Idle(u32),
}

struct Sample<'a> {
    event: &'a str,
    /// In seconds.
    time: Option<f64>,
    thread: ThreadId,
    pid: Option<&'a str>,
    command: &'a str,
    /// Innermost first.
    frames: Vec<Line<'a>>,
}

fn read_samples(text: &str) -> Vec<Sample<'_>> {
    let mut samples: Vec<Sample> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        if line.is_empty() {
            open = false;
            continue;
        }
        let frame = if open { split_frame(line) } else { None };
        // Most lines are frames, so look for what they don't have first.
        let header = if frame.is_none() || line.contains(": ") || line.ends_with(':') {
            SAMPLE.captures(line)
        } else {
            None
        };
        if let Some(m) = header {
            let part = |name| m.name(name).map(|m| m.as_str());
            let tid: i64 = m["tid"].parse().unwrap_or(-1);
            let cpu = part("cpu").and_then(|cpu| cpu.parse().ok());
            let mut frames = Vec::new();
            // Without -g, the function is on the same line.
            if let Some((address, text)) = part("rest").and_then(split_frame)
                && FUNCTION.is_match(text)
            {
                frames.push(Line { address, text, place: None, inlined: false });
            }
            samples.push(Sample {
                event: part("event").unwrap(),
                time: part("time").or(part("time2")).and_then(|time| time.parse().ok()),
                thread: match cpu {
                    Some(cpu) if tid == 0 => ThreadId::Idle(cpu),
                    _ => ThreadId::Thread(tid),
                },
                pid: part("pid"),
                command: part("command").unwrap(),
                frames,
            });
            open = true;
        } else if let Some((address, text)) = frame {
            let line = Line { address, text, place: None, inlined: false };
            samples.last_mut().unwrap().frames.push(line);
        } else if open
            && let Some(frame) = samples.last_mut().unwrap().frames.last_mut()
            && let Some(m) = SOURCE.captures(line)
        {
            let file = m.get(1).unwrap().as_str();
            frame.place = m[2].parse().ok().filter(|_| file != "??").map(|line| (file, line));
            frame.inlined = m.get(3).is_some();
        }
    }
    samples
}

/// The usual time between samples of a thread, in milliseconds: the lower
/// quartile, as a thread that waits has no samples.
fn usual_interval(threads: &[Thread]) -> Option<f64> {
    let gaps = threads.iter().flat_map(|t| t.times.windows(2).map(|w| w[1] - w[0]));
    let mut gaps: Vec<f64> = gaps.collect();
    gaps.sort_by(f64::total_cmp);
    let gap = *gaps.get(gaps.len() / 4)?;
    // To the microsecond, as perf's times.
    (gap > 0.0).then(|| (gap * 1000.0).round() / 1000.0)
}

/// The events of `samples`, most common first.
fn count_events(samples: &[Sample]) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut raw: HashMap<&str, usize> = HashMap::new();
    for sample in samples {
        *raw.entry(sample.event).or_default() += 1;
    }
    for (event, count) in raw {
        let name = event_name(event);
        match counts.iter_mut().find(|(known, _)| *known == name) {
            Some((_, total)) => *total += count,
            None => counts.push((name, count)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

pub fn read(text: &str, options: &Options) -> Result<Option<Profile>> {
    let first = text.lines().find(|line| !line.trim().is_empty() && !line.starts_with('#'));
    if !first.is_some_and(|line| SAMPLE.is_match(line)) {
        return Ok(None);
    }
    let mut samples = read_samples(text);
    let mut events = count_events(&samples);
    if let Some(event) = &options.event {
        let Some(i) = events.iter().position(|(name, _)| *name == event_name(event)) else {
            let names: Vec<_> = events.iter().map(|(name, _)| name.as_str()).collect();
            bail!("there is no event {event:?}, only {}", names.join(", "));
        };
        let chosen = events.remove(i);
        events.insert(0, chosen);
    }
    let event = events[0].0.clone();
    let mut chosen: HashMap<&str, bool> = HashMap::new();
    samples.retain(|s| *chosen.entry(s.event).or_insert_with(|| event_name(s.event) == event));
    // Samples may be slightly out of order between CPUs.
    let timed = samples.iter().all(|s| s.time.is_some());
    if timed {
        samples.sort_by(|a, b| a.time.unwrap().total_cmp(&b.time.unwrap()));
    }
    let start = samples[0].time.unwrap_or(0.0);

    let mut builder = Builder::default();
    let mut threads: HashMap<ThreadId, usize> = HashMap::new();
    let mut functions: HashMap<(bool, &str), (Func, bool)> = HashMap::new();
    // Where inlined functions belong depends on their caller.
    let mut frames: HashMap<(Line, Option<String>), Frame> = HashMap::new();
    for sample in &samples {
        let count = threads.len();
        let index = *threads.entry(sample.thread.clone()).or_insert(count);
        if index == count {
            builder.profile.threads.push(Thread::default());
        }
        let mut stack = None;
        let mut caller_group: Option<String> = None;
        for line in sample.frames.iter().rev() {
            let in_kernel = line.address.len() == 16 && line.address.starts_with("ffff");
            let (func, inlined) = functions
                .entry((in_kernel, line.text))
                .or_insert_with(|| parse_function(line.address, line.text));
            let inlined = *inlined || line.inlined;
            if !inlined {
                caller_group.clone_from(&func.group);
            }
            let key = (*line, if inlined { caller_group.clone() } else { None });
            let frame = *frames.entry(key).or_insert_with(|| {
                let mut func = func.clone();
                if inlined {
                    func.group.clone_from(&caller_group);
                }
                func.file = None;
                let func = builder.func(func);
                if let Some((file, number)) = line.place {
                    builder.profile.funcs[func as usize].file.get_or_insert(file.to_owned());
                    builder.saw_line(func, number);
                }
                Frame {
                    func,
                    line: line.place.map(|(_, number)| number),
                    address: u64::from_str_radix(line.address, 16).ok(),
                }
            });
            stack = Some(builder.stack(stack, frame));
        }
        let stack = stack.unwrap_or_else(|| {
            let func = Func { name: "[no stack]".into(), kind: Kind::Unknown, ..Func::default() };
            let func = builder.func(func);
            builder.stack(None, Frame { func, ..Frame::default() })
        });
        let thread = &mut builder.profile.threads[index];
        // The last name is best: it was another until it called exec.
        thread.name = match sample.thread {
            ThreadId::Thread(id) => format!("{} {id}", sample.command),
            ThreadId::Idle(cpu) => format!("{}, CPU {cpu}", sample.command),
        };
        if let ThreadId::Thread(id) = sample.thread {
            thread.tid = Some(id.to_string());
        }
        thread.pid = sample.pid.map(str::to_owned);
        thread.stacks.push(Some(stack));
        if timed {
            // To the nanosecond, to hide what subtracting does to fractions.
            let time = (sample.time.unwrap() - start) * 1000.0;
            thread.times.push((time * 1e6).round() / 1e6);
        }
    }
    let profile = &mut builder.profile;
    profile.format = "perf script";
    profile.group_label = "library".into();
    let cpu = ["cycles", "cpu-cycles", "cpu-clock", "task-clock"];
    if cpu.iter().any(|name| event.starts_with(name)) {
        profile.mode = Mode::Cpu;
        profile.interval = usual_interval(&profile.threads);
    }
    profile.events = events;
    builder.finish().map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "# ========
# captured on    : Sat Dec 19 16:53:42 2026
# ========
#
app one  100 [001]    10.000000:     250000 cycles:P: 
\tffffffff81000010 native_write_msr+0x6 ([kernel.kallsyms])
\tffffffff81000020 do_syscall_64+0x5b ([kernel.kallsyms])

app one  100 [001]    10.001000:     250000 cycles:P: 
\t    7f0000000010 write+0x4f (/usr/lib/libc.so.6)
\t    550000000020 flush(int, char const*)+0x2f (/home/me/app)
\t    550000000010 main+0x1d (/home/me/app)

app one  100 [001]    10.002000:     250000 cycles:P: 
\t    550000000011 tiny (inlined)
\t    550000000011 main+0x2d (/home/me/app (deleted))

worker  100/101 [002]    10.001500:     250000 cycles:P: 
\tffffffffc0000010 nf_hook+0x1 ([nf_conntrack])
\t    7f0000000099 [unknown] (/usr/lib/libssl.so.3)
\t    7f0000000098 [unknown] ([unknown])
\t    7f0000000030 main+0x1d (/usr/lib/libssl.so.3)

swapper     0 [003]    10.002500:     250000 cycles:P: 
\tffffffff81000030 intel_idle+0x1 ([kernel.kallsyms])

";

    fn read_text(text: &str) -> Option<Profile> {
        read(text, &Options::default()).unwrap()
    }

    /// The names of the thread and functions of each sample, by thread.
    fn rows(profile: &Profile) -> Vec<String> {
        let labels = profile.labels();
        let mut rows = Vec::new();
        for thread in &profile.threads {
            for stack in &thread.stacks {
                let frames = profile.stacks.items(stack.unwrap()).into_iter();
                let names = frames.map(|f| &*labels[profile.frames[f as usize].func as usize]);
                rows.push(format!("{}: {}", thread.name, names.collect::<Vec<_>>().join(";")));
            }
        }
        rows
    }

    #[test]
    fn samples() {
        let profile = read_text(OUTPUT).unwrap();
        assert_eq!(
            rows(&profile),
            [
                "app one 100: do_syscall_64;native_write_msr",
                "app one 100: main (app);flush(int, char const*);write",
                "app one 100: main (app);tiny",
                "worker 101: main (libssl.so.3);[unknown];[libssl.so.3];nf_hook",
                "swapper, CPU 3: intel_idle",
            ]
        );
        let times: Vec<_> = profile.threads.iter().map(|t| t.times.clone()).collect();
        assert_eq!(times, [vec![0.0, 1.0, 2.0], vec![1.5], vec![2.5]]);
        assert_eq!(profile.range, 0.0..2.5);
        assert_eq!((profile.mode, profile.interval), (Mode::Cpu, Some(1.0)));
        assert_eq!(profile.threads[1].pid.as_deref(), Some("100"));
        let check = |name: &str, group: Option<&str>, kind| {
            let func = profile.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!((func.group.as_deref(), func.kind), (group, kind), "{name}");
        };
        check("do_syscall_64", Some("kernel"), Kind::Foreign);
        check("nf_hook", Some("[nf_conntrack]"), Kind::Foreign);
        check("write", Some("libc.so.6"), Kind::Code);
        check("main", Some("app"), Kind::Code);
        check("tiny", Some("app"), Kind::Code);
        check("[libssl.so.3]", Some("libssl.so.3"), Kind::Unknown);
        check("[unknown]", None, Kind::Unknown);
    }

    #[test]
    fn variants() {
        let check = |text: &str, expected: &[&str]| {
            assert_eq!(rows(&read_text(text).unwrap()), expected);
        };
        // No -g.
        check(
            "     app    12 [001] 5.000001:   1 cycles:u:   5500 main+0x1 (/x/app)
     app    12 [001] 5.000002:   1 cycles:u:   5500 f(int)+0x1 (/x/app)",
            &["app 12: main", "app 12: f(int)"],
        );
        // No CPU, nor period.
        check("app 12 5.000001: cpu-clock:pppH: \n\t55 main (/x/app)\n\n", &["app 12: main"]);
        // No time.
        let untimed = "app 12 [001] 1 cycles: \r\n\t55 main (/x/app)\r\n\r\n";
        check(untimed, &["app 12: main"]);
        assert!(!read_text(untimed).unwrap().is_timed());
        // Odd commands, and tracepoints without stacks.
        check(
            "kworker/0:1 7 [000] 5.1: sched:sched_switch: prev_comm=a b ==> c
Web 2 Content 8 [000] 5.2: sched:sched_switch: prev_comm=d",
            &["kworker/0:1 7: [no stack]", "Web 2 Content 8: [no stack]"],
        );
        // Both kinds of core.
        check(
            "a 1 [0] 5.1: 1 cpu_core/cycles/P: \n\t55 f (/x/a)

a 1 [1] 5.2: 1 cpu_atom/cycles/P: \n\t55 g (/x/a)\n",
            &["a 1: f", "a 1: g"],
        );
        for text in ["", "# only comments\n", "main;f 3\n", "hello world 3\n", "(:format 2)"] {
            assert!(read_text(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn events() {
        let text = "a 1 [0] 5.1: 1 page-faults: \n\t55 f (/x/a)

a 1 [0] 5.2: 1 cycles:ppp: \n\t55 g (/x/a)

a 1 [0] 5.3: 1 cycles:ppp: \n\t55 g (/x/a)\n";
        let profile = read_text(text).unwrap();
        assert_eq!(profile.events, [("cycles".into(), 2), ("page-faults".into(), 1)]);
        assert_eq!(rows(&profile), ["a 1: g", "a 1: g"]);
        let choose = |event: &str| read(text, &Options { event: Some(event.into()) });
        let profile = choose("page-faults").unwrap().unwrap();
        assert_eq!((rows(&profile), profile.mode), (vec!["a 1: f".into()], Mode::Unknown));
        assert!(choose("misses").unwrap_err().to_string().contains("only cycles, page-faults"));
    }

    #[test]
    fn source_lines() {
        let profile = read_text(
            "a 1 [0] 5.1: 1 cycles: 
\t55 tiny+0x2
  code.c:3 (inlined)
\t55 f+0x2 (/x/a)
  code.c:12
\t66 main+0x2 (/x/a)
  code.c:30
\t77 [unknown] (/x/libc.so.6)
  libc.so.6[29ca8]
\t88 start+0x2 (/x/a)
  ??:0

a 1 [0] 5.2: 1 cycles: 
\t57 f+0x4 (/x/a)
  code.c:9
\t66 main+0x2 (/x/a)
  code.c:30

",
        )
        .unwrap();
        let places: Vec<_> =
            profile.funcs.iter().map(|f| (&*f.name, f.file.is_some(), f.line)).collect();
        assert_eq!(
            places,
            [
                ("start", false, None),
                ("[libc.so.6]", false, None),
                ("main", true, Some(30)),
                ("f", true, Some(9)),
                ("tiny", true, Some(3)),
            ]
        );
        assert_eq!(profile.funcs[4].group.as_deref(), Some("a"));
    }
}
