//! Writers, so that other programs can show profiles.

use crate::firefox_writer;
use anyhow::{Context, Result, bail};
use model::state::State;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    /// The stacks that a state shows, for flame graph tools.
    Folded,
    /// The whole profile.
    Firefox,
}

/// The format to write in a file named `path`.
pub fn format_of(path: &Path) -> Result<Format> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let name = name.strip_suffix(".gz").unwrap_or(&name);
    if name.ends_with(".folded") || name.ends_with(".collapsed") {
        Ok(Format::Folded)
    } else if name.ends_with(".speedscope.json") {
        bail!("speedscope's format can't be written yet, but speedscope opens .folded files")
    } else if name.ends_with(".json") {
        Ok(Format::Firefox)
    } else {
        bail!("the name must end in .json, for the Firefox Profiler, or .folded, for flame graphs")
    }
}

/// Write what `state` shows, or its whole profile, as the name of the file at
/// `path` says, and say what was done. Names that end in .gz are compressed.
pub fn write_file(path: &Path, state: &State, overwrite: bool) -> Result<String> {
    let format = format_of(path)?;
    if !overwrite && path.symlink_metadata().is_ok() {
        bail!("{} already exists", path.display());
    }
    let mut bytes = match format {
        Format::Folded => folded(state)?.into_bytes(),
        Format::Firefox => firefox_writer::json(&state.profile)?,
    };
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("gz")) {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&bytes)?;
        bytes = encoder.finish()?;
    }
    let mut options = OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true)
    } else {
        options.create_new(true)
    };
    let mut file = options.open(path).with_context(|| format!("can't write {}", path.display()))?;
    file.write_all(&bytes).with_context(|| format!("can't write {}", path.display()))?;
    let what = match format {
        Format::Folded => "the stacks shown",
        Format::Firefox => "the whole profile",
    };
    let mut text = format!("Wrote {what} to {}", path.display());
    if format == Format::Firefox && !state.profile.is_timed() {
        text.push_str(". Times there are made up, as this profile has none");
    }
    Ok(text)
}

/// The stacks of `state`, one in each line, with the weight of their samples.
fn folded(state: &State) -> Result<String> {
    let mut text = String::new();
    for (node, &weight) in state.tree.own.iter().enumerate().filter(|(_, weight)| **weight != 0.0) {
        for (i, func) in state.view.nodes.items(node as u32).into_iter().enumerate() {
            if i > 0 {
                text.push(';');
            }
            text.push_str(&state.label(func).replace([';', '\n', '\r'], "_"));
        }
        writeln!(text, " {weight}")?;
    }
    if text.is_empty() {
        bail!("there are no samples to write");
    }
    Ok(text)
}
