//! Comparisons of two profiles, such as before and after a change.
//!
//! Functions of each are the same if they have the same name and group, as
//! their ids differ. As profiles have more or fewer samples by chance, what
//! counts is the share of each that functions have, in percent.

use crate::state::State;
use crate::stats;
use crate::{
    CategoryId, Frame, FrameId, Func, FuncId, Marker, Mode, NodeId, Profile, StackId, Thread, Unit,
};
use std::collections::HashMap;

/// A function, or a node of the call tree, in both profiles or one of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub old: Option<FuncId>,
    pub new: Option<FuncId>,
    /// Percentages of what each profile shows, or weights if absolute, with
    /// the function running and on the stack.
    pub old_own: f64,
    pub old_total: f64,
    pub new_own: f64,
    pub new_total: f64,
}

impl Change {
    pub fn own(&self) -> f64 {
        self.new_own - self.old_own
    }

    pub fn total(&self) -> f64 {
        self.new_total - self.old_total
    }
}

/// What tells functions apart across profiles.
fn key(profile: &Profile, id: FuncId) -> (&str, Option<&str>) {
    let func = &profile.funcs[id as usize];
    (&func.name, func.group.as_deref())
}

/// The functions that have samples in either, by how much their own share
/// changed, and then their total share, most first. If `absolute`, by how
/// much their weights changed instead, which makes sense if both count the
/// same, such as milliseconds of CPU.
pub fn compare(old: &State, new: &State, absolute: bool) -> Vec<Change> {
    let value = |state: &State, weight: f64| if absolute { weight } else { state.percent(weight) };
    let mut changes: Vec<Change> = Vec::new();
    let mut found: HashMap<(&str, Option<&str>), usize> = HashMap::new();
    for row in stats::functions(&old.profile, &old.view, &old.tree) {
        found.insert(key(&old.profile, row.func), changes.len());
        changes.push(Change {
            old: Some(row.func),
            new: None,
            old_own: value(old, row.own),
            old_total: value(old, row.total),
            new_own: 0.0,
            new_total: 0.0,
        });
    }
    for row in stats::functions(&new.profile, &new.view, &new.tree) {
        let i = *found.entry(key(&new.profile, row.func)).or_insert_with(|| {
            let change = Change {
                old: None,
                new: None,
                old_own: 0.0,
                old_total: 0.0,
                new_own: 0.0,
                new_total: 0.0,
            };
            changes.push(change);
            changes.len() - 1
        });
        let change = &mut changes[i];
        change.new = Some(row.func);
        change.new_own = value(new, row.own);
        change.new_total = value(new, row.total);
    }
    changes.sort_by(|a, b| {
        let own = b.own().abs().total_cmp(&a.own().abs());
        own.then(b.total().abs().total_cmp(&a.total().abs()))
    });
    changes
}

/// The callees of `parents`, nodes of the old and new call trees, or the
/// roots, paired by function, by how much their total changed, most first.
/// Their own and total values are as those of `compare`.
pub fn children(
    old: &State,
    new: &State,
    parents: (Option<NodeId>, Option<NodeId>),
    absolute: bool,
) -> Vec<Change> {
    let value = |state: &State, weight: f64| if absolute { weight } else { state.percent(weight) };
    let none =
        Change { old: None, new: None, old_own: 0.0, old_total: 0.0, new_own: 0.0, new_total: 0.0 };
    let mut changes: Vec<Change> = Vec::new();
    let mut found: HashMap<(&str, Option<&str>), usize> = HashMap::new();
    // A parent in one only has children in that one.
    if parents.0.is_some() || parents.1.is_none() {
        for node in old.tree.children(parents.0) {
            found.insert(key(&old.profile, old.view.func(node)), changes.len());
            let (own, total) = (old.tree.own[node as usize], old.tree.total[node as usize]);
            let change = Change {
                old: Some(node),
                old_own: value(old, own),
                old_total: value(old, total),
                ..none.clone()
            };
            changes.push(change);
        }
    }
    if parents.1.is_some() || parents.0.is_none() {
        for node in new.tree.children(parents.1) {
            let i = *found.entry(key(&new.profile, new.view.func(node))).or_insert_with(|| {
                changes.push(none.clone());
                changes.len() - 1
            });
            let change = &mut changes[i];
            change.new = Some(node);
            change.new_own = value(new, new.tree.own[node as usize]);
            change.new_total = value(new, new.tree.total[node as usize]);
        }
    }
    // The bigger first, if they changed as much.
    let most = |c: &Change| c.old_total.max(c.new_total);
    changes.sort_by(|a, b| {
        b.total().abs().total_cmp(&a.total().abs()).then(most(b).total_cmp(&most(a)))
    });
    changes
}

/// One profile with the threads of `old` and `new`, and a thread that
/// compares them, as the Firefox Profiler does: it has the samples of both,
/// in order of time, those of `old` weighing less than nothing, so that call
/// trees show what changed. Times start at 0 in both.
///
/// Weights become milliseconds if both have intervals, as samples of
/// profiles taken at different rates weigh differently. Otherwise, if both
/// count samples, those of `new` are scaled to weigh as much in all as those
/// of `old`, which makes changes shares of it.
pub fn merge(old: Profile, new: Profile) -> Profile {
    let mut merged = Profile {
        format: "comparison",
        mode: if old.mode == new.mode { old.mode } else { Mode::Unknown },
        unit: old.unit,
        group_label: old.group_label.clone(),
        records_markers: old.records_markers || new.records_markers,
        ..Profile::default()
    };
    let samples = old.unit == Unit::Samples && new.unit == Unit::Samples;
    // What a sample of each weighs.
    let mut scale = [1.0, 1.0];
    if samples && let (Some(a), Some(b)) = (old.interval, new.interval) {
        scale = [a, b];
        merged.unit = Unit::Milliseconds;
    } else if samples {
        let total = |p: &Profile| p.threads.iter().map(Thread::total).sum::<f64>();
        let (a, b) = (total(&old), total(&new));
        if b > 0.0 && a != b {
            scale[1] = a / b;
            let warning = "samples of the new profile weigh as much in all as those of the old one";
            merged.warnings.push(warning.into());
        }
    } else if old.unit != new.unit {
        merged.warnings.push("the profiles count different things".into());
    }
    let mut funcs: HashMap<Func, FuncId> = HashMap::new();
    let mut frames: HashMap<Frame, FrameId> = HashMap::new();
    let mut comparison = Thread { name: "Comparison".into(), ..Thread::default() };
    // The samples of the comparison, as (time, start, stack, weight).
    let mut compared: Vec<(f64, f64, Option<StackId>, f64)> = Vec::new();
    for (which, mut profile) in [old, new].into_iter().enumerate() {
        // When samples start can't be found again in the comparison, which
        // has samples of both at the same times.
        if profile.threads.iter().any(|t| t.is_timed() && t.starts.len() != t.times.len()) {
            profile.find_starts();
        }
        let origin = profile.range.start;
        let library_ids: Vec<u32> = profile
            .libraries
            .iter()
            .map(|library| {
                let found = merged.libraries.iter().position(|l| l == library);
                found.unwrap_or_else(|| {
                    merged.libraries.push(library.clone());
                    merged.libraries.len() - 1
                }) as u32
            })
            .collect();
        let own = Profile::own_categories();
        let category_ids: Vec<CategoryId> = profile
            .categories
            .iter()
            .map(|category| {
                let found = merged.categories.iter().position(|c| c == category);
                own + found.unwrap_or_else(|| {
                    merged.categories.push(category.clone());
                    merged.categories.len() - 1
                }) as CategoryId
            })
            .collect();
        let category = |id: CategoryId| match id.checked_sub(own) {
            Some(i) => category_ids[i as usize],
            None => id,
        };
        let func_ids: Vec<FuncId> = profile
            .funcs
            .iter()
            .map(|func| {
                // Builds of a program differ, but their functions are the
                // same: the binary is that of the first.
                let library = func.library.map(|l| library_ids[l as usize]);
                *funcs.entry(Func { library: None, ..func.clone() }).or_insert_with(|| {
                    merged.funcs.push(Func { library, ..func.clone() });
                    (merged.funcs.len() - 1) as FuncId
                })
            })
            .collect();
        let frame_ids: Vec<FrameId> = profile
            .frames
            .iter()
            .map(|frame| {
                let func = func_ids[frame.func as usize];
                let frame = Frame { func, category: frame.category.map(category), ..*frame };
                *frames.entry(frame).or_insert_with(|| {
                    merged.frames.push(frame);
                    (merged.frames.len() - 1) as FrameId
                })
            })
            .collect();
        let mut stacks: HashMap<StackId, Option<StackId>> = HashMap::new();
        let first = merged.threads.len();
        let label = ["Old", "New"][which];
        for thread in &profile.threads {
            let mut copy = Thread {
                name: format!("{label}: {}", thread.name),
                times: thread.times.iter().map(|time| time - origin).collect(),
                starts: thread.starts.iter().map(|time| time - origin).collect(),
                ..thread.clone()
            };
            copy.stacks = thread
                .stacks
                .iter()
                .map(|stack| {
                    let stack = (*stack)?;
                    *stacks.entry(stack).or_insert_with(|| {
                        let items = profile.stacks.items(stack).into_iter();
                        merged.stacks.intern_path(items.map(|frame| frame_ids[frame as usize]))
                    })
                })
                .collect();
            let sign = if which == 0 { -1.0 } else { 1.0 };
            copy.weights =
                (0..copy.stacks.len()).map(|i| thread.weight(i) * scale[which]).collect();
            for i in 0..copy.stacks.len() {
                let time = copy.times.get(i).copied().unwrap_or(0.0);
                let start = copy.starts.get(i).copied().unwrap_or(time);
                compared.push((time, start, copy.stacks[i], sign * copy.weights[i]));
            }
            merged.threads.push(copy);
        }
        for marker in profile.markers {
            let thread = marker.thread.map(|thread| first + thread);
            let start = marker.start - origin;
            let end = marker.end.map(|end| end - origin);
            merged.markers.push(Marker { thread, start, end, ..marker });
        }
        let length = profile.range.end - origin;
        merged.range.end = merged.range.end.max(length);
    }
    compared.sort_by(|a, b| a.0.total_cmp(&b.0));
    let timed = merged.is_timed();
    for (time, start, stack, weight) in compared {
        if timed {
            comparison.times.push(time);
            comparison.starts.push(start);
        }
        comparison.stacks.push(stack);
        comparison.weights.push(weight);
    }
    merged.comparison = Some(merged.threads.len());
    merged.threads.push(comparison);
    merged.markers.sort_by(|a, b| a.start.total_cmp(&b.start));
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Selection;
    use crate::view::ViewOptions;
    use crate::{Frame, Func, Thread};

    /// A profile with `count` samples of each stack of letters, outermost
    /// first, whose functions are made in the order of `names`.
    fn letters(names: &str, stacks: &[(&str, usize)]) -> State {
        let mut p = Profile::default();
        for (i, name) in names.chars().enumerate() {
            p.funcs.push(Func { name: name.into(), ..Func::default() });
            p.frames.push(Frame { func: i as FuncId, ..Frame::default() });
        }
        let mut thread = Thread::default();
        for &(stack, count) in stacks {
            let items: Vec<u32> = stack.chars().map(|c| names.find(c).unwrap() as u32).collect();
            for _ in 0..count {
                thread.stacks.push(p.stacks.intern_path(items.iter().copied()));
            }
        }
        p.threads.push(thread);
        let selection = Selection::all(&p);
        State::new(p, selection, ViewOptions::default())
    }

    #[test]
    fn changes() {
        // Ids differ.
        let old = letters("mab", &[("ma", 3), ("mb", 1)]);
        let new = letters("cam", &[("ma", 1), ("mc", 1)]);
        let changes = compare(&old, &new, false);
        let name = |change: &Change| match change.old {
            Some(id) => old.profile.funcs[id as usize].name.clone(),
            None => new.profile.funcs[change.new.unwrap() as usize].name.clone(),
        };
        let rows: Vec<_> = changes.iter().map(|c| (name(c), c.own(), c.total())).collect();
        let expected =
            [("c", 50.0, 50.0), ("a", -25.0, -25.0), ("b", -25.0, -25.0), ("m", 0.0, 0.0)];
        let expected: Vec<_> = expected.iter().map(|&(n, o, t)| (n.to_owned(), o, t)).collect();
        assert_eq!(rows, expected);
        assert_eq!((changes[1].old, changes[1].new), (Some(1), Some(1)));
        assert_eq!((changes[1].old_own, changes[1].new_own), (75.0, 50.0));
        let absolute = compare(&old, &new, true);
        let a = absolute.iter().find(|c| c.old == Some(1)).unwrap();
        assert_eq!((a.old_own, a.new_own, a.own()), (3.0, 1.0, -2.0));
    }

    #[test]
    fn merging() {
        let profile = |names, stacks, interval| {
            let mut profile = letters(names, stacks).profile;
            let thread = &mut profile.threads[0];
            thread.name = "main".into();
            thread.times = (0..thread.stacks.len()).map(|i| 10.0 + i as f64).collect();
            profile.range = 10.0..10.0 + thread.stacks.len() as f64;
            profile.interval = interval;
            profile
        };
        let merged = merge(
            profile("mab", &[("ma", 3), ("mb", 1)], None),
            profile("bam", &[("ma", 1), ("mb", 1)], None),
        );
        let names: Vec<_> = merged.threads.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Old: main", "New: main", "Comparison"]);
        assert_eq!(merged.comparison, Some(2));
        assert_eq!(merged.funcs.len(), 3);
        assert_eq!(merged.range, 0.0..4.0);
        // New samples are scaled to weigh as much as the old ones.
        assert_eq!(merged.threads[1].weights, [2.0, 2.0]);
        let state =
            State::new(merged, Selection { threads: vec![2], range: None }, ViewOptions::default());
        assert_eq!(state.tree.weight, 4.0);
        let main = state.tree.children(None)[0];
        assert_eq!(state.tree.total[main as usize], 0.0);
        assert!(state.tree.has_samples(main));
        let below: Vec<_> = state
            .tree
            .children(Some(main))
            .iter()
            .map(|&n| {
                let name = &state.profile.funcs[state.view.func(n) as usize].name;
                (name.clone(), state.percent(state.tree.total[n as usize]))
            })
            .collect();
        assert_eq!(below, [("a".to_owned(), -25.0), ("b".to_owned(), 25.0)]);
        // With intervals, milliseconds.
        let merged =
            merge(profile("ma", &[("ma", 2)], Some(1.0)), profile("ma", &[("ma", 1)], Some(2.0)));
        assert_eq!(
            (merged.unit, merged.threads[2].weights.clone()),
            (Unit::Milliseconds, vec![-1.0, 2.0, -1.0])
        );
    }

    #[test]
    fn trees() {
        let old = letters("mab", &[("ma", 3), ("mab", 1)]);
        let new = letters("bam", &[("ma", 1), ("mb", 1), ("mab", 2)]);
        let roots = children(&old, &new, (None, None), false);
        assert_eq!(roots.len(), 1);
        assert_eq!((roots[0].old_total, roots[0].new_total), (100.0, 100.0));
        let below = children(&old, &new, (roots[0].old, roots[0].new), false);
        let name =
            |c: &Change| new.profile.funcs[new.view.func(c.new.unwrap()) as usize].name.clone();
        let rows: Vec<_> = below.iter().map(|c| (name(c), c.old_total, c.new_total)).collect();
        assert_eq!(rows, [("a".to_owned(), 100.0, 75.0), ("b".to_owned(), 0.0, 25.0)]);
        // Only in the new one.
        let b = &below[1];
        assert_eq!(b.old, None);
        assert!(children(&old, &new, (b.old, b.new), false).is_empty());
        let under_a = children(&old, &new, (below[0].old, below[0].new), true);
        assert_eq!((under_a[0].old_total, under_a[0].new_total), (1.0, 2.0));
    }
}
