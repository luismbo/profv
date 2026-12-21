//! Folded, or collapsed, stacks: the format of flamegraph.pl.
//!
//! Each line has the functions of a stack, outermost first, separated by
//! semicolons, and a count:
//!
//! ```text
//! main;parse;read_char 12
//! ```
//!
//! Some programs put more in the names, of which this understands:
//!
//! ```text
//! name_[k]             a function of the kernel
//! name_[i]             an inlined function
//! [library.so]         an unknown function of a library
//! library`name         a function of a library, from DTrace
//! name (file.py:12)    a line of a function, from py-spy
//! name - file.rb:12    the same, from rbspy
//! ```

use crate::builder::Builder;
use anyhow::{Result, bail};
use model::{Frame, Func, Kind, Mode, Profile, Thread};
use regex::Regex;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*[^ \t\r\n])[ \t]+([0-9]+(?:\.[0-9]*)?)[ \t\r]*$").unwrap());
static SOURCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?)( \(| - )([^():]+\.[a-z]+):([0-9]+)\)?$").unwrap());
static LIBRARY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.(?:so|dylib|dll)\b").unwrap());
static COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t][0-9]+(?:\.[0-9]*)?$").unwrap());

fn is_blank_or_comment(line: &str) -> bool {
    line.starts_with('#') || line.trim().is_empty()
}

/// The function that `frame` names, and its line.
fn parse(frame: &str) -> (Func, Option<u32>) {
    let func = |name: &str, kind, group: Option<&str>| Func {
        name: name.to_owned(),
        kind,
        group: group.map(str::to_owned),
        ..Func::default()
    };
    if let Some(m) = SOURCE.captures(frame) {
        let mut func = func(&m[1], Kind::Code, Some(&m[3]));
        func.file = Some(m[3].to_owned());
        return (func, m[4].parse().ok());
    }
    if let Some(name) = frame.strip_suffix("_[k]") {
        return (func(name, Kind::Foreign, Some("kernel")), None);
    }
    if let Some(name) = frame.strip_suffix("_[i]").filter(|name| !name.is_empty()) {
        return parse(name);
    }
    if let Some(inside) = frame.strip_prefix('[').and_then(|f| f.strip_suffix(']')) {
        let library = LIBRARY.is_match(inside).then_some(inside);
        return (func(frame, Kind::Unknown, library), None);
    }
    match frame.split_once('`') {
        Some((library, name)) if !library.is_empty() && !name.is_empty() => {
            (func(name, Kind::Code, Some(library)), None)
        }
        _ => (func(frame, Kind::Code, None), None),
    }
}

/// Whether the name of the file says that it has folded stacks, or else all
/// of its lines look like it.
fn detect(path: &Path, text: &str) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let name = name.strip_suffix(".gz").unwrap_or(&name);
    if name.ends_with(".folded") || name.ends_with(".collapsed") {
        return true;
    }
    let starts = |line: &str| !line.starts_with(['#', ';', ' ', '\t']) && line.contains(';');
    text.lines().any(starts)
        && text.lines().all(|line| is_blank_or_comment(line) || LINE.is_match(line))
}

pub fn read(path: &Path, text: &str) -> Result<Option<Profile>> {
    if !detect(path, text) {
        return Ok(None);
    }
    let mut builder = Builder::default();
    let mut frames: HashMap<&str, Frame> = HashMap::new();
    let mut thread = Thread { name: "all".into(), ..Thread::default() };
    let mut rows: HashMap<u32, usize> = HashMap::new();
    let mut has_files = false;
    let mut comparison = true;
    let mut skipped = 0;
    for line in text.lines().filter(|line| !is_blank_or_comment(line)) {
        let Some(m) = LINE.captures(line) else {
            skipped += 1;
            continue;
        };
        let (names, count) = (m.get(1).unwrap().as_str(), m[2].parse::<f64>()?);
        // Those of difffolded.pl have two counts.
        comparison = comparison && COUNT.is_match(names);
        if count <= 0.0 {
            continue;
        }
        let mut stack = None;
        for name in names.split(';').map(str::trim).filter(|name| !name.is_empty()) {
            let frame = *frames.entry(name).or_insert_with(|| {
                let (func, line) = parse(name);
                has_files |= func.file.is_some();
                let func = builder.func(func);
                if let Some(line) = line {
                    builder.saw_line(func, line);
                }
                Frame { func, line, ..Frame::default() }
            });
            stack = Some(builder.stack(stack, frame));
        }
        if let Some(stack) = stack {
            let row = *rows.entry(stack).or_insert_with(|| {
                thread.stacks.push(Some(stack));
                thread.weights.push(0.0);
                thread.stacks.len() - 1
            });
            thread.weights[row] += count;
        }
    }
    if thread.stacks.is_empty() {
        bail!("it has no folded stacks");
    }
    if comparison {
        bail!("it compares two profiles, as those of difffolded.pl, which can't be shown");
    }
    let profile = &mut builder.profile;
    if skipped > 0 {
        profile.warnings.push(format!("skipped {skipped} lines that are not folded stacks"));
    }
    profile.format = "folded stacks";
    profile.mode = Mode::Unknown;
    profile.group_label = if has_files { "file" } else { "library" }.into();
    profile.threads.push(thread);
    builder.finish().map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> Result<Option<Profile>> {
        read(Path::new("x.txt"), text)
    }

    fn rows(profile: &Profile) -> Vec<(f64, String)> {
        let thread = &profile.threads[0];
        let name = |f: u32| profile.funcs[profile.frames[f as usize].func as usize].name.clone();
        (0..thread.stacks.len())
            .map(|i| {
                let frames = profile.stacks.items(thread.stacks[i].unwrap());
                let names: Vec<_> = frames.into_iter().map(name).collect();
                (thread.weight(i), names.join(";"))
            })
            .collect()
    }

    #[test]
    fn stacks_and_counts() {
        let text = "# a comment 3\nmain;a b;c(int, char) 3\r\n\nmain 2.0
main;a b;c(int, char)\t4\nmain;;x 1\nmain;zero 0";
        let profile = read_text(text).unwrap().unwrap();
        assert_eq!(
            rows(&profile),
            [(7.0, "main;a b;c(int, char)".into()), (2.0, "main".into()), (1.0, "main;x".into())]
        );
        assert!(!profile.is_timed());
    }

    #[test]
    fn detection() {
        for text in ["", "hello 3\nworld 4", "a;b 3\nsomething else", ";; a;b 3\n(:format 2)"] {
            assert!(read_text(text).unwrap().is_none(), "{text:?}");
        }
        let named = read(Path::new("x.folded.gz"), "main 3\njunk").unwrap().unwrap();
        assert_eq!(rows(&named), [(3.0, "main".into())]);
        assert_eq!(named.warnings.len(), 1);
        assert!(read(Path::new("x.collapsed"), "junk").is_err());
        assert!(read_text("a;b 3 4\na;c 0 1").is_err());
        // A name that ends in a number is no comparison.
        assert!(read_text("a;b 3 4\na;c 1").unwrap().is_some());
    }

    #[test]
    fn frames() {
        let check = |frame, name: &str, group: Option<&str>, kind, line| {
            let (func, found) = parse(frame);
            assert_eq!((&*func.name, func.group.as_deref(), func.kind), (name, group, kind));
            assert_eq!(found, line);
            assert_eq!(func.file.is_some(), line.is_some());
        };
        check("vfs_read_[k]", "vfs_read", Some("kernel"), Kind::Foreign, None);
        check("small_[i]", "small", None, Kind::Code, None);
        check("[unknown]", "[unknown]", None, Kind::Unknown, None);
        check("[libc.so.6]", "[libc.so.6]", Some("libc.so.6"), Kind::Unknown, None);
        check("libc.so.1`read", "read", Some("libc.so.1"), Kind::Code, None);
        let odd = "std::map<int, (anonymous)>::at";
        check(odd, odd, None, Kind::Code, None);
        check("load (a/b.py:12)", "load", Some("a/b.py"), Kind::Code, Some(12));
        check("block in run - /x/y.rb:7", "block in run", Some("/x/y.rb"), Kind::Code, Some(7));
    }

    #[test]
    fn lines_of_a_function_are_one_function() {
        let profile = read_text("f (a.py:4);g (b.py:1) 2\nf (a.py:3) 5\n").unwrap().unwrap();
        assert_eq!(profile.funcs.len(), 2);
        assert_eq!((profile.funcs[0].line, profile.frames.len()), (Some(3), 3));
        assert_eq!(profile.group_label, "file");
    }
}
