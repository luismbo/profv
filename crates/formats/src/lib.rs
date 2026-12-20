//! Readers of the files that profilers write, and writers of some.
//!
//! Each reader looks at the contents, and returns `None` if they are in
//! another format, or an error if they are in its own but wrong.

mod builder;
mod eprof;
mod firefox;
mod firefox_writer;
mod folded;
mod perf;
mod sexp;
mod write;

pub use write::{Format, format_of, write_file};

use anyhow::{Context, Result, bail};
use model::Profile;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct Options {
    /// Which event's samples to read, if there are several. Without it, the
    /// one with the most.
    pub event: Option<String>,
}

/// Read the profile in the file at `path`, or in the standard input if it is
/// "-". It can be compressed with gzip.
pub fn read_file(path: &Path, options: &Options) -> Result<Profile> {
    let mut bytes = Vec::new();
    if path == Path::new("-") {
        std::io::stdin().lock().read_to_end(&mut bytes).context("can't read standard input")?;
    } else {
        bytes = std::fs::read(path).with_context(|| format!("can't read {}", path.display()))?;
    }
    read(path, bytes, options).with_context(|| format!("can't open {}", path.display()))
}

/// Read the profile in `bytes`, the contents of the file at `path`.
pub fn read(path: &Path, mut bytes: Vec<u8>, options: &Options) -> Result<Profile> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut plain = Vec::new();
        flate2::read::MultiGzDecoder::new(&bytes[..])
            .read_to_end(&mut plain)
            .context("can't decompress it")?;
        bytes = plain;
    }
    if bytes.starts_with(b"PERFILE2") {
        bail!("this is perf's own format: open the output of `perf script -i FILE` instead");
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    let profile = match eprof::read(path, text)? {
        Some(profile) => profile,
        None => match firefox::read(text)? {
            Some(profile) => profile,
            None => match perf::read(text, options)? {
                Some(profile) => profile,
                None => match folded::read(path, text)? {
                    Some(profile) => profile,
                    None => bail!(
                        "unknown format: this reads profiles of the Firefox Profiler and \
                         samply, .eprof files, the output of `perf script`, and folded stacks"
                    ),
                },
            },
        },
    };
    if let Some(event) = &options.event
        && profile.events.is_empty()
    {
        bail!("there is no event {event:?}: this format has no events");
    }
    Ok(profile)
}
