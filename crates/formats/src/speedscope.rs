//! Profiles in speedscope's format, which py-spy, rbspy, pyroscope and others
//! write, and speedscope saves.
//!
//! It is JSON, described in speedscope's repository, in
//! src/lib/file-format-spec.ts. Frames are shared by profiles, each of which
//! becomes a thread. A profile is either "sampled", with a stack and a weight
//! for each sample, or "evented", with when each frame opened and closed.
//!
//! When weights are times, samples took them one after the other, so they
//! get times too. Evented profiles become samples, one for each time between
//! events, which stands for that time.

use crate::builder::{Builder, unique};
use anyhow::{Context, Result, bail};
use model::{Frame, FrameId, Func, Kind, Mode, Profile, StackId, Thread, Unit};
use serde::Deserialize;

#[derive(Deserialize)]
struct Probe {
    #[serde(rename = "$schema")]
    schema: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    shared: Shared,
    profiles: Vec<Part>,
    #[serde(default)]
    exporter: Option<String>,
}

#[derive(Deserialize)]
struct Shared {
    frames: Vec<SharedFrame>,
}

#[derive(Deserialize)]
struct SharedFrame {
    name: String,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    line: Option<u32>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Part {
    #[serde(rename_all = "camelCase")]
    Sampled {
        #[serde(default)]
        name: String,
        unit: String,
        start_value: f64,
        end_value: f64,
        samples: Vec<Vec<usize>>,
        weights: Vec<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Evented {
        #[serde(default)]
        name: String,
        unit: String,
        start_value: f64,
        end_value: f64,
        events: Vec<Event>,
    },
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    frame: usize,
    at: f64,
}

/// How many milliseconds a unit is, if it is of time.
fn milliseconds(unit: &str) -> Option<f64> {
    match unit {
        "nanoseconds" => Some(1e-6),
        "microseconds" => Some(1e-3),
        "milliseconds" => Some(1.0),
        "seconds" => Some(1e3),
        _ => None,
    }
}

pub fn read(text: &str) -> Result<Option<Profile>> {
    if !text.trim_start().starts_with('{') {
        return Ok(None);
    }
    match serde_json::from_str::<Probe>(text) {
        Ok(probe) if probe.schema.contains("speedscope") => {}
        _ => return Ok(None),
    }
    let file: File = serde_json::from_str(text)
        .context("it looks like a profile of speedscope, but can't be read")?;
    let mut builder = Builder::default();
    let mut frames: Vec<Option<FrameId>> = vec![None; file.shared.frames.len()];
    let mut frame = |builder: &mut Builder, i: usize| -> Result<FrameId> {
        let Some(&known) = frames.get(i) else { bail!("there is no frame {i}") };
        if let Some(known) = known {
            return Ok(known);
        }
        let shared = &file.shared.frames[i];
        let group = shared.file.as_ref().map(|file| file.rsplit('/').next().unwrap_or(file).into());
        let kind = if shared.name.starts_with('[') { Kind::Unknown } else { Kind::Code };
        let func = Func {
            name: shared.name.clone(),
            kind,
            group,
            file: shared.file.clone(),
            line: None,
            library: None,
            with_code: false,
        };
        let func = builder.func(func);
        if let Some(line) = shared.line {
            builder.saw_line(func, line);
        }
        let id = builder.frame(Frame { func, line: shared.line, ..Frame::default() });
        frames[i] = Some(id);
        Ok(id)
    };
    let push = |builder: &mut Builder, stack: Option<StackId>, frame: FrameId| {
        let frame = builder.profile.frames[frame as usize];
        builder.stack(stack, frame)
    };
    let names = unique(
        file.profiles
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let (Part::Sampled { name, .. } | Part::Evented { name, .. }) = part;
                if name.is_empty() { format!("profile {}", i + 1) } else { name.clone() }
            })
            .collect(),
    );
    let (mut timed, mut untimed, mut bytes) = (false, false, false);
    let mut range = f64::INFINITY..f64::NEG_INFINITY;
    for (part, name) in file.profiles.iter().zip(names) {
        let mut thread = Thread { name, ..Thread::default() };
        match part {
            Part::Sampled { unit, start_value, end_value, samples, weights, .. } => {
                if samples.len() != weights.len() {
                    bail!(
                        "profile {:?} has {} samples but {} weights",
                        thread.name,
                        samples.len(),
                        weights.len()
                    );
                }
                let scale = milliseconds(unit);
                bytes |= unit == "bytes";
                let mut time = start_value * scale.unwrap_or(0.0);
                for (sample, &weight) in samples.iter().zip(weights) {
                    let mut stack = None;
                    for &i in sample {
                        let id = frame(&mut builder, i)?;
                        stack = Some(push(&mut builder, stack, id));
                    }
                    thread.stacks.push(stack);
                    match scale {
                        Some(scale) => {
                            time += weight * scale;
                            thread.times.push(time);
                            thread.weights.push(weight * scale);
                        }
                        None => thread.weights.push(weight),
                    }
                }
                match scale {
                    Some(scale) => {
                        timed = true;
                        range.start = range.start.min(start_value * scale);
                        range.end = range.end.max(end_value.max(time / scale) * scale);
                    }
                    None => untimed = true,
                }
            }
            Part::Evented { unit, start_value, end_value, events, .. } => {
                let scale = milliseconds(unit).unwrap_or(1.0);
                // The stack, and each frame opened.
                let mut open: Vec<(usize, Option<StackId>)> = Vec::new();
                let mut last = start_value * scale;
                thread.times.push(last);
                thread.stacks.push(None);
                thread.weights.push(0.0);
                let mut sample = |thread: &mut Thread, stack: Option<StackId>, at: f64| {
                    if at > last {
                        thread.times.push(at);
                        thread.stacks.push(stack);
                        thread.weights.push(at - last);
                        last = at;
                    }
                };
                for event in events {
                    let at = event.at * scale;
                    let stack = open.last().and_then(|&(_, stack)| stack);
                    sample(&mut thread, stack, at);
                    match event.kind.as_str() {
                        "O" => {
                            let id = frame(&mut builder, event.frame)?;
                            open.push((event.frame, Some(push(&mut builder, stack, id))));
                        }
                        "C" => match open.iter().rposition(|&(frame, _)| frame == event.frame) {
                            Some(i) => open.truncate(i),
                            None => bail!(
                                "frame {} closes in {:?} before it opens",
                                event.frame,
                                thread.name
                            ),
                        },
                        kind => bail!("unknown event {kind:?} in {:?}", thread.name),
                    }
                }
                let stack = open.last().and_then(|&(_, stack)| stack);
                sample(&mut thread, stack, end_value * scale);
                timed = true;
                range.start = range.start.min(start_value * scale);
                range.end = range.end.max(end_value * scale);
            }
        }
        builder.profile.threads.push(thread);
    }
    if timed && untimed {
        // Samples of the profiles that have no times can't go in a timeline.
        for thread in &mut builder.profile.threads {
            thread.times.clear();
        }
        builder
            .profile
            .warnings
            .push("some profiles have times and others not, so none has".into());
    }
    let profile = &mut builder.profile;
    if timed && !untimed && range.start < range.end {
        profile.range = range;
    }
    profile.format = "speedscope";
    profile.product = file.exporter;
    (profile.mode, profile.unit) = match (timed && !untimed, bytes) {
        (true, _) => (Mode::Time, Unit::Milliseconds),
        (false, true) => (Mode::Alloc, Unit::Bytes),
        (false, false) => (Mode::Unknown, Unit::Samples),
    };
    profile.group_label = "file".into();
    builder.finish().map(Some)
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
                (thread.weight(i), names.join(";"))
            })
            .collect()
    }

    const FRAMES: &str = r#""shared": {"frames": [{"name": "main", "file": "/x/a.py", "line": 3},
        {"name": "f"}, {"name": "g"}]}"#;

    #[test]
    fn sampled() {
        let text = format!(
            r#"{{"$schema": "https://www.speedscope.app/file-format-schema.json", {FRAMES},
            "profiles": [{{"type": "sampled", "name": "a", "unit": "milliseconds",
              "startValue": 10, "endValue": 16, "samples": [[0, 1], [0, 1, 2], [0]],
              "weights": [1, 2, 3]}}], "exporter": "py-spy"}}"#
        );
        let profile = read(&text).unwrap().unwrap();
        let main = |f: &str| if f.is_empty() { "main".into() } else { format!("main;{f}") };
        assert_eq!(rows(&profile, 0), [(1.0, main("f")), (2.0, main("f;g")), (3.0, main(""))]);
        assert_eq!(profile.threads[0].times, [11.0, 13.0, 16.0]);
        assert_eq!(profile.range, 10.0..16.0);
        assert_eq!(profile.funcs[0].group.as_deref(), Some("a.py"));
        assert_eq!(profile.funcs[0].line, Some(3));
        assert_eq!(profile.product.as_deref(), Some("py-spy"));
    }

    #[test]
    fn evented() {
        let text = format!(
            r#"{{"$schema": "https://www.speedscope.app/file-format-schema.json", {FRAMES},
            "profiles": [{{"type": "evented", "unit": "microseconds",
              "startValue": 0, "endValue": 9000, "events": [
                {{"type": "O", "frame": 0, "at": 1000}}, {{"type": "O", "frame": 1, "at": 2000}},
                {{"type": "C", "frame": 1, "at": 5000}}, {{"type": "C", "frame": 0, "at": 6000}}]}}]}}"#
        );
        let profile = read(&text).unwrap().unwrap();
        let rows = rows(&profile, 0);
        let expected =
            [(0.0, ""), (1.0, ""), (1.0, "main"), (3.0, "main;f"), (1.0, "main"), (3.0, "")];
        let expected: Vec<_> = expected.iter().map(|&(w, s)| (w, s.to_owned())).collect();
        assert_eq!(rows, expected);
        assert_eq!(profile.threads[0].name, "profile 1");
        assert_eq!(profile.threads[0].times, [0.0, 1.0, 2.0, 5.0, 6.0, 9.0]);
        assert_eq!(profile.threads[0].starts[3], 2.0);
    }

    #[test]
    fn detection() {
        assert!(read(r#"{"meta": {}, "threads": []}"#).unwrap().is_none());
        assert!(read("main 3").unwrap().is_none());
        assert!(read(r#"{"$schema": "https://www.speedscope.app/x.json"}"#).is_err());
    }
}
