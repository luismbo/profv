//! Numbers and descriptions, as text and as JSON.

use model::state::{Selection, State};
pub use model::text::{count_text, time_text, unit_name, weight_text};
use model::{Func, FuncId, Kind, Mode, Profile};
use serde_json::{Value, json};
use std::path::Path;

/// The version of the JSON that reports write. It changes when programs that
/// read it would misunderstand it, and not when there is something new in it.
const JSON_VERSION: u32 = 1;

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

pub fn json_shown(shown: &State) -> Value {
    let mut value = json_selection(&shown.profile, shown.selection());
    value["weight"] = json!(shown.tree.weight);
    value
}

/// What function `id` is. Its name is the one to give in options.
pub fn json_function(shown: &State, id: FuncId) -> Value {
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
