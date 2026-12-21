//! Readers of the files that profilers write, and writers of some.
//!
//! Each reader looks at the contents, and returns `None` if they are in
//! another format, or an error if they are in its own but wrong.

pub mod assembly;
mod builder;
mod chrome;
mod eprof;
mod firefox;
mod firefox_writer;
mod folded;
mod perf;
mod perf_data;
mod pprof;
mod sexp;
mod speedscope;
mod symbols;
mod write;

pub use firefox_writer::json as firefox_json;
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
    if let Some(profile) = perf_data::read(&bytes, options)? {
        return Ok(profile);
    }
    if let Some(profile) = pprof::read(&bytes, options)? {
        return Ok(profile);
    }
    if let Some(text) = utf16(&bytes) {
        bytes = text.into_bytes();
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    let profile = match eprof::read(path, text)? {
        Some(profile) => profile,
        None => match firefox::read(text)? {
            Some(profile) => profile,
            None => match speedscope::read(text)? {
                Some(profile) => profile,
                None => match chrome::read(text)? {
                    Some(profile) => profile,
                    None => match perf::read(text, options)? {
                        Some(profile) => profile,
                        None => match folded::read(path, text)? {
                            Some(profile) => profile,
                            None => bail!(
                                "unknown format: this reads profiles of the Firefox Profiler \
                                 and samply, speedscope, Chrome and Node, pprof, .eprof files, \
                                 perf.data and the output of `perf script`, and folded stacks"
                            ),
                        },
                    },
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

/// The text in `bytes`, if they are UTF-16, as they start with a mark of the
/// order of bytes.
fn utf16(bytes: &[u8]) -> Option<String> {
    let order = match bytes.get(..2)? {
        [0xff, 0xfe] => u16::from_le_bytes,
        [0xfe, 0xff] => u16::from_be_bytes,
        _ => return None,
    };
    let units = bytes[2..].as_chunks::<2>().0.iter().map(|&pair| order(pair));
    Some(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_text() {
        let text = "main;f 3\n";
        let little: Vec<u8> =
            [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> =
            [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect();
        for bytes in [little, big] {
            let profile = read(Path::new("x.txt"), bytes, &Options::default()).unwrap();
            assert_eq!(profile.threads[0].total(), 3.0);
        }
    }
}
