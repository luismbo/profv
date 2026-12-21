//! Where in its source, or its code, a function spent its samples.
//!
//! Each frame has the line that was running, or of the call to the next
//! frame, and maybe its address. A line's own samples are those where its
//! function was running there; its total ones, those where it was on the
//! stack there, counted once each, even if the function is recursive.

use crate::state::State;
use crate::{FuncId, StackId};
use std::collections::{BTreeMap, HashMap, HashSet};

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
        let frame =
            |func, line| Frame { func, line: Some(line), address: Some(u64::from(line) * 16) };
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
}
