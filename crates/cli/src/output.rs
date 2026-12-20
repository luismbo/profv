//! Numbers and descriptions, as text and as JSON.

use crate::selection::{Selection, Shown};
use model::{Func, FuncId, Kind, Mode, Profile, Unit};
use serde_json::{Value, json};
use std::path::Path;

/// The version of the JSON that reports write. It changes when programs that
/// read it would misunderstand it, and not when there is something new in it.
const JSON_VERSION: u32 = 1;

pub fn unit_name(unit: Unit) -> &'static str {
    match unit {
        Unit::Samples => "samples",
        Unit::Bytes => "bytes",
        Unit::Milliseconds => "ms",
    }
}

pub fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Cpu => "cpu",
        Mode::Time => "time",
        Mode::Alloc => "alloc",
        Mode::Unknown => "unknown",
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Code => "code",
        Kind::Foreign => "foreign",
        Kind::Assembly => "assembly",
        Kind::Gc => "gc",
        Kind::Unknown => "unknown",
        Kind::Group => "group",
    }
}

/// `weight`, of samples in `unit`, for a column.
pub fn weight_text(weight: f64, unit: Unit) -> String {
    match unit {
        Unit::Milliseconds => format!("{weight:.1}"),
        _ if weight.fract() == 0.0 => format!("{weight:.0}"),
        _ => format!("{weight:.1}"),
    }
}

/// `ms` milliseconds, with digits for what matters at that size.
pub fn time_text(ms: f64) -> String {
    match ms.abs() {
        t if t >= 1000.0 => format!("{:.3} s", ms / 1000.0),
        t if t >= 1.0 || t == 0.0 => format!("{ms:.1} ms"),
        _ => format!("{:.1} µs", ms * 1000.0),
    }
}

pub fn count_text(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}

/// What the samples shown are, for the first line of reports.
pub fn summary(shown: &Shown) -> String {
    let profile = &shown.profile;
    let total: f64 = profile.threads.iter().map(|t| t.total()).sum();
    let unit = unit_name(profile.unit);
    let weight = |weight| weight_text(weight, profile.unit);
    let mut text = weight(shown.tree.weight);
    if shown.tree.weight != total {
        text.push_str(&format!(" of {}", weight(total)));
    }
    text.push_str(&format!(" {unit}"));
    if let Some((event, _)) = profile.events.first() {
        text.push_str(&format!(" of {event}"));
    }
    text.push_str(&format!(", {}", selection_text(profile, &shown.selection)));
    text
}

pub fn selection_text(profile: &Profile, selection: &Selection) -> String {
    let mut text = match selection.threads[..] {
        [thread] => format!("thread {:?}", profile.threads[thread].name),
        _ if selection.threads.len() == profile.threads.len() => {
            format!("all {} threads", profile.threads.len())
        }
        _ => format!("{} of {} threads", selection.threads.len(), profile.threads.len()),
    };
    if let Some(range) = &selection.range {
        text.push_str(&format!(", {} to {}", time_text(range.start), time_text(range.end)));
    }
    text
}

/// The start of every report in JSON, for the rest to be added to.
pub fn json_start(command: &str, file: &Path, profile: &Profile) -> Value {
    json!({
        "version": JSON_VERSION,
        "command": command,
        "file": file.to_string_lossy(),
        "format": profile.format,
        "unit": unit_name(profile.unit),
        "event": profile.events.first().map(|(name, _)| name),
        "warnings": profile.warnings,
    })
}

pub fn json_selection(profile: &Profile, selection: &Selection) -> Value {
    let names: Vec<_> = selection.threads.iter().map(|&i| &profile.threads[i].name).collect();
    let range = selection.range.as_ref().or(profile.is_timed().then_some(&profile.range));
    json!({
        "threads": names,
        "startMs": range.map(|range| range.start),
        "endMs": range.map(|range| range.end),
    })
}

pub fn json_shown(shown: &Shown) -> Value {
    let mut value = json_selection(&shown.profile, &shown.selection);
    value["weight"] = json!(shown.tree.weight);
    value
}

/// What function `id` is. Its name is the one to give in options.
pub fn json_function(shown: &Shown, id: FuncId) -> Value {
    let func: &Func = &shown.profile.funcs[id as usize];
    json!({
        "name": shown.labels[id as usize],
        "kind": kind_name(func.kind),
        "group": func.group,
        "file": func.file,
        "line": func.line,
    })
}

pub fn json_text(value: &Value) -> String {
    format!("{value:#}\n")
}
