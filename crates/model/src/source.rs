//! Where in its source, or its code, a function spent its samples.
//!
//! Each frame has the line that was running, or of the call to the next
//! frame, and maybe its address. A line's own samples are those where its
//! function was running there; its total ones, those where it was on the
//! stack there, counted once each, even if the function is recursive.

use crate::state::State;
use crate::{FuncId, StackId};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The weights of one line, or address.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Weights {
    pub own: f64,
    pub total: f64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Annotation {
    /// By line, from 1, or `None` for frames whose line is unknown.
    pub lines: BTreeMap<Option<u32>, Weights>,
    pub addresses: BTreeMap<u64, Weights>,
    /// Of the samples with the function.
    pub total: f64,
}

/// Where `func` spent the samples that `state` shows.
pub fn annotate(state: &State, func: FuncId) -> Annotation {
    let profile = &state.profile;
    let selection = state.selection();
    // Stacks are many fewer than samples.
    let mut weights: HashMap<StackId, f64> = HashMap::new();
    for &thread in &selection.threads {
        let thread = &profile.threads[thread];
        for i in thread.samples_in(selection.range.as_ref()) {
            // Those that transforms drop, or the filter hides, don't count.
            if let Some(stack) = thread.stacks[i]
                && state.view.node(Some(stack)).is_some()
            {
                *weights.entry(stack).or_default() += thread.weight(i);
            }
        }
    }
    let mut annotation = Annotation::default();
    for (stack, weight) in weights {
        let frames = profile.stacks.items(stack);
        let ours = |&&frame: &&u32| profile.frames[frame as usize].func == func;
        if !frames.iter().any(|frame| ours(&frame)) {
            continue;
        }
        annotation.total += weight;
        let (mut lines, mut addresses) = (HashSet::new(), HashSet::new());
        for frame in frames.iter().filter(ours) {
            let frame = &profile.frames[*frame as usize];
            if lines.insert(frame.line) {
                annotation.lines.entry(frame.line).or_default().total += weight;
            }
            if let Some(address) = frame.address
                && addresses.insert(address)
            {
                annotation.addresses.entry(address).or_default().total += weight;
            }
        }
        if let Some(last) = frames.last().filter(|frame| ours(frame)) {
            let frame = &profile.frames[*last as usize];
            annotation.lines.entry(frame.line).or_default().own += weight;
            if let Some(address) = frame.address {
                annotation.addresses.entry(address).or_default().own += weight;
            }
        }
    }
    annotation
}

/// Where the source file `name` is: where it says, or else in one of
/// `roots`, at the same place below it or by its name alone.
pub fn find_file(name: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let name = name.strip_prefix("file://").unwrap_or(name);
    let path = Path::new(name);
    let mut places = vec![path.to_path_buf()];
    let relative = path.strip_prefix("/").unwrap_or(path);
    for root in roots {
        places.push(root.join(relative));
        places.extend(path.file_name().map(|name| root.join(name)));
    }
    places.into_iter().find(|place| place.is_file())
}

/// A line of a listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `None` for the samples of no known line.
    pub line: Option<u32>,
    pub text: String,
    pub weights: Weights,
}

/// The source of a function, with its samples.
#[derive(Debug)]
pub struct Listing {
    pub func: FuncId,
    /// Its file, if it was found and read.
    pub path: Option<PathBuf>,
    /// Why there's no source, if there isn't.
    pub problem: Option<String>,
    /// All lines of the file, or else those with samples.
    pub rows: Vec<Row>,
    pub annotation: Annotation,
}

impl Listing {
    /// Where `func` spent the samples that `state` shows, in its file as
    /// `find_file` finds it.
    pub fn new(state: &State, func: FuncId, roots: &[PathBuf]) -> Self {
        let annotation = annotate(state, func);
        let file = state.profile.funcs[func as usize].file.as_deref();
        let found = file.and_then(|file| find_file(file, roots));
        let text = found.as_ref().map(std::fs::read_to_string);
        let problem = match (file, &text) {
            (None, _) => Some("Its source file is unknown".to_owned()),
            (Some(file), None) => Some(format!("Can't find {file}")),
            (Some(file), Some(Err(error))) => Some(format!("Can't read {file}: {error}")),
            (Some(_), Some(Ok(_))) => None,
        };
        let weights = |line| annotation.lines.get(&line).copied().unwrap_or_default();
        let mut rows = Vec::new();
        if annotation.lines.contains_key(&None) {
            rows.push(Row { line: None, text: "(unknown line)".into(), weights: weights(None) });
        }
        let mut count = 0;
        if let Some(Ok(text)) = &text {
            for (i, text) in text.lines().enumerate() {
                let line = Some(i as u32 + 1);
                rows.push(Row { line, text: text.to_owned(), weights: weights(line) });
                count = i as u32 + 1;
            }
        }
        // Those beyond the end of the file, or all if there's no file.
        for (&line, &weights) in annotation.lines.range(Some(count + 1)..) {
            rows.push(Row { line, text: String::new(), weights });
        }
        let path = found.filter(|_| problem.is_none());
        Listing { func, path, problem, rows, annotation }
    }

    /// The row of the line with the most samples, running or calling.
    pub fn hottest(&self) -> Option<usize> {
        let known = self.rows.iter().enumerate().filter(|(_, row)| row.line.is_some());
        let busy = known.filter(|(_, row)| row.weights.total != 0.0);
        let key = |row: &Row| (row.weights.total.abs(), row.weights.own.abs());
        busy.max_by(|a, b| key(a.1).partial_cmp(&key(b.1)).unwrap().then(b.0.cmp(&a.0)))
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Selection;
    use crate::view::{Transform, ViewOptions};
    use crate::{Frame, Func, Profile, Thread};

    /// f calls g from line 2 or 3, and itself from line 3; g runs at 10.
    fn profile() -> Profile {
        let mut p = Profile::default();
        for name in ["f", "g"] {
            p.funcs.push(Func { name: name.into(), file: Some("x.c".into()), ..Func::default() });
        }
        let frame = |func, line| Frame {
            func,
            line: Some(line),
            address: Some(u64::from(line) * 16),
            category: None,
        };
        p.frames = vec![frame(0, 2), frame(0, 3), frame(1, 10), frame(0, 5)];
        let stacks = [vec![0, 2], vec![1, 2], vec![1, 1, 2], vec![3], vec![3]];
        let mut thread = Thread::default();
        for stack in stacks {
            thread.stacks.push(p.stacks.intern_path(stack));
        }
        p.threads.push(thread);
        p
    }

    #[test]
    fn lines() {
        let p = profile();
        let selection = Selection::all(&p);
        let state = State::new(p, selection, ViewOptions::default());
        let f = annotate(&state, 0);
        assert_eq!(f.total, 5.0);
        let line = |line, own, total| (Some(line), Weights { own, total });
        // Recursion at line 3 counts once.
        assert_eq!(
            f.lines.into_iter().collect::<Vec<_>>(),
            [line(2, 0.0, 1.0), line(3, 0.0, 2.0), line(5, 2.0, 2.0)]
        );
        assert_eq!(f.addresses[&80], Weights { own: 2.0, total: 2.0 });
        let g = annotate(&state, 1);
        assert_eq!((g.total, g.lines[&Some(10)]), (3.0, Weights { own: 3.0, total: 3.0 }));
        // Without what transforms drop.
        let options =
            ViewOptions { transforms: vec![Transform::DropFunction(1)], ..ViewOptions::default() };
        let p = profile();
        let selection = Selection::all(&p);
        let state = State::new(p, selection, options);
        assert_eq!(annotate(&state, 0).total, 2.0);
    }

    #[test]
    fn listings() {
        let folder = std::env::temp_dir().join(format!("profv-source-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("x.c"), "1\n2\n3\n4\n").unwrap();
        let p = profile();
        let selection = Selection::all(&p);
        let state = State::new(p, selection, ViewOptions::default());
        let missing = Listing::new(&state, 0, &[]);
        assert_eq!(missing.problem.as_deref(), Some("Can't find x.c"));
        let lines: Vec<_> = missing.rows.iter().map(|row| row.line).collect();
        assert_eq!(lines, [Some(2), Some(3), Some(5)]);
        let found = Listing::new(&state, 0, std::slice::from_ref(&folder));
        assert_eq!((&found.problem, &found.path), (&None, &Some(folder.join("x.c"))));
        // Line 5 is past the end.
        let rows: Vec<_> =
            found.rows.iter().map(|row| (row.line.unwrap(), row.text.as_str())).collect();
        assert_eq!(rows, [(1, "1"), (2, "2"), (3, "3"), (4, "4"), (5, "")]);
        // Line 5 runs as long as line 3 calls, but itself.
        assert_eq!(found.hottest(), Some(4));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
