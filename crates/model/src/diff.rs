//! Comparisons of two profiles, such as before and after a change.
//!
//! Functions of each are the same if they have the same name and group, as
//! their ids differ. As profiles have more or fewer samples by chance, what
//! counts is the share of each that functions have, in percent.

use crate::state::State;
use crate::stats;
use crate::{FuncId, NodeId, Profile};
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
