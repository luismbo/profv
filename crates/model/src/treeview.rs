//! The call tree as a list: which nodes are expanded, and the rows that this gives.

use crate::cursor::Cursor;
use crate::inverted::InvertedTree;
use crate::state::State;
use crate::view::Transform;
use crate::{CategoryId, FuncId, PathTable, Profile};
use std::collections::{HashMap, HashSet};

/// Trees can have millions of nodes, and inverted ones many more.
const MAX_EXPANDED: usize = 100_000;

/// A node of the tree: a `NodeId`, or an `InvertedId` in inverted ones.
type Id = u32;

#[derive(Debug, Clone, Copy)]
pub struct Row {
    id: Id,
    pub func: FuncId,
    pub category: CategoryId,
    pub depth: usize,
    /// The index of the caller's row.
    parent: Option<usize>,
    pub own: f64,
    pub total: f64,
    pub expandable: bool,
    pub expanded: bool,
}

/// What is expanded and selected, by the functions of each node, which still
/// make sense when the tree changes.
#[derive(Debug, Clone)]
pub struct Snapshot {
    inverted: bool,
    /// Those expanded, and so all of their callers.
    expanded: PathTable,
    selected: Vec<FuncId>,
}

impl Snapshot {
    /// Where things are after `transform`.
    pub fn transformed(&self, state: &State, transform: &Transform) -> Self {
        let apply =
            |path: &[FuncId]| transformed_path(&state.profile, transform, path, self.inverted);
        let mut expanded = PathTable::default();
        for id in 0..self.expanded.len() {
            expanded.intern_path(apply(&self.expanded.items(id as u32)));
        }
        Snapshot { inverted: self.inverted, expanded, selected: apply(&self.selected) }
    }
}

/// Where the node at `path` is after `transform`.
pub fn transformed_path(
    profile: &Profile,
    transform: &Transform,
    path: &[FuncId],
    inverted: bool,
) -> Vec<FuncId> {
    let mut stack = path.to_vec();
    if inverted {
        stack.reverse();
    }
    // What doesn't have the function may be there all the same.
    let Some(mut stack) = transform.apply(profile, stack) else {
        return path.to_vec();
    };
    if inverted {
        stack.reverse();
    }
    stack
}

/// The steps of `CycleTree`, as in Org mode.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cycle {
    Collapsed,
    Hot,
    All,
}

pub struct TreeView {
    inverted: Option<InvertedTree>,
    expanded: HashSet<Id>,
    pub rows: Vec<Row>,
    pub cursor: Cursor,
    cycle: Cycle,
}

impl TreeView {
    /// The tree of `state`, with the heaviest path expanded.
    pub fn new(state: &State, inverted: bool) -> Self {
        let mut tree = TreeView {
            inverted: None,
            expanded: HashSet::new(),
            rows: Vec::new(),
            cursor: Cursor::default(),
            cycle: Cycle::All,
        };
        tree.reset(state, inverted);
        // Inverted, the list of functions matters more.
        let mut next = if inverted { None } else { tree.children(state, None).first().copied() };
        while let Some(id) = next.filter(|_| tree.expanded.len() < MAX_EXPANDED) {
            tree.expanded.insert(id);
            next = tree.children(state, Some(id)).first().copied();
        }
        tree.rebuild(state);
        tree
    }

    fn reset(&mut self, state: &State, inverted: bool) {
        self.inverted = inverted.then(|| InvertedTree::new(&state.view, &state.tree));
        self.expanded.clear();
        self.rows.clear();
    }

    pub fn is_inverted(&self) -> bool {
        self.inverted.is_some()
    }

    fn children(&mut self, state: &State, id: Option<Id>) -> Vec<Id> {
        match &mut self.inverted {
            Some(tree) => tree.children(&state.view, id).collect(),
            None => state.tree.children(id),
        }
    }

    fn func(&self, state: &State, id: Id) -> FuncId {
        self.inverted.as_ref().map_or_else(|| state.view.func(id), |tree| tree.func(id))
    }

    fn total(&self, state: &State, id: Id) -> f64 {
        self.inverted.as_ref().map_or_else(|| state.tree.total[id as usize], |tree| tree.total(id))
    }

    /// Update the rows after a change in what is expanded. If the selected one
    /// is gone, select its nearest caller.
    fn rebuild(&mut self, state: &State) {
        let mut wanted = HashMap::new();
        let mut next = self.rows.get(self.cursor.selected);
        while let Some(row) = next {
            wanted.insert(row.id, wanted.len());
            next = row.parent.map(|parent| &self.rows[parent]);
        }
        let mut rows = Vec::new();
        let roots = self.children(state, None);
        let mut pending: Vec<_> = roots.into_iter().rev().map(|id| (id, 0, None)).collect();
        let mut best = None;
        while let Some((id, depth, parent)) = pending.pop() {
            let index = rows.len();
            if let Some(&rank) = wanted.get(&id)
                && best.is_none_or(|(other, _)| rank < other)
            {
                best = Some((rank, index));
            }
            let total = self.total(state, id);
            let expanded = self.expanded.contains(&id);
            let expandable = match &self.inverted {
                Some(tree) => tree.has_children(&state.view, id),
                None => state.tree.has_children(id),
            };
            let own = match &self.inverted {
                // Only the first level was running.
                Some(_) if depth > 0 => 0.0,
                Some(_) => total,
                None => state.tree.own[id as usize],
            };
            let func = self.func(state, id);
            let category = match &self.inverted {
                Some(tree) => tree.category(&state.view, id),
                None => state.view.category(id),
            };
            let row = Row { id, func, category, depth, parent, own, total, expandable, expanded };
            rows.push(row);
            if expanded {
                let children = self.children(state, Some(id)).into_iter().rev();
                pending.extend(children.map(|child| (child, depth + 1, Some(index))));
            }
        }
        self.rows = rows;
        self.cursor.selected = best.map_or(0, |(_, index)| index);
    }

    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(self.cursor.selected)
    }

    /// The functions from the root to the row at `index`.
    fn path(&self, index: usize) -> Vec<FuncId> {
        let mut path = Vec::new();
        let mut next = Some(index);
        while let Some(row) = next.and_then(|index| self.rows.get(index)) {
            path.push(row.func);
            next = row.parent;
        }
        path.reverse();
        path
    }

    pub fn selected_path(&self) -> Vec<FuncId> {
        self.path(self.cursor.selected)
    }

    pub fn toggle(&mut self, state: &State) {
        if let Some(&Row { id, expandable: true, .. }) = self.selected() {
            if !self.expanded.remove(&id) {
                self.expanded.insert(id);
            }
            self.rebuild(state);
        }
    }

    pub fn go_to_parent(&mut self) {
        if let Some(parent) = self.selected().and_then(|row| row.parent) {
            self.cursor.selected = parent;
        }
    }

    pub fn expand_or_next(&mut self, state: &State) {
        match self.selected() {
            Some(row) if row.expandable && !row.expanded => self.toggle(state),
            Some(row) if row.expanded => self.cursor.selected += 1,
            _ => {}
        }
    }

    pub fn collapse_or_parent(&mut self, state: &State) {
        match self.selected() {
            Some(row) if row.expanded => self.toggle(state),
            _ => self.go_to_parent(),
        }
    }

    /// Expand the nodes in `pending` and all below them that have at least
    /// `least`, and return whether they were too many.
    fn expand_below(&mut self, state: &State, mut pending: Vec<Id>, least: f64) -> bool {
        while let Some(id) = pending.pop() {
            let mut children = self.children(state, Some(id));
            children.retain(|&child| self.total(state, child) >= least);
            if children.is_empty() {
                continue;
            }
            if self.expanded.len() >= MAX_EXPANDED {
                return true;
            }
            self.expanded.insert(id);
            pending.extend(children.into_iter().rev());
        }
        false
    }

    /// Expand everything below the selected node, and return whether it was
    /// too much.
    pub fn expand_all(&mut self, state: &State) -> bool {
        let Some(id) = self.selected().map(|row| row.id) else { return false };
        let too_many = self.expand_below(state, vec![id], 0.0);
        self.rebuild(state);
        too_many
    }

    /// Collapse everything, or else expand the hot paths, or all. Return a
    /// message.
    pub fn cycle(&mut self, state: &State) -> &'static str {
        self.cycle = match self.cycle {
            Cycle::All => Cycle::Collapsed,
            Cycle::Collapsed => Cycle::Hot,
            Cycle::Hot => Cycle::All,
        };
        self.expanded.clear();
        let least = if self.cycle == Cycle::Hot { state.tree.weight / 100.0 } else { 0.0 };
        let mut too_many = false;
        if self.cycle != Cycle::Collapsed {
            let roots = self.children(state, None);
            too_many = self.expand_below(state, roots.into_iter().rev().collect(), least);
        }
        self.rebuild(state);
        match self.cycle {
            _ if too_many => "Too many nodes to expand: some are still collapsed",
            Cycle::Collapsed => "Collapsed all",
            Cycle::Hot => "Expanded nodes with a callee of 1% or more",
            Cycle::All => "Expanded all",
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut expanded = PathTable::default();
        // The path of each row, if it is expanded.
        let mut paths: Vec<Option<u32>> = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let prefix = row.parent.and_then(|parent| paths[parent]);
            paths.push(row.expanded.then(|| expanded.intern(prefix, row.func)));
        }
        Snapshot { inverted: self.is_inverted(), expanded, selected: self.selected_path() }
    }

    /// Show the tree of `state`, which changed, with what `snapshot` had
    /// expanded and selected, or its nearest caller left.
    pub fn restore(&mut self, state: &State, snapshot: &Snapshot) {
        self.reset(state, snapshot.inverted);
        let mut pending: Vec<(Id, Option<u32>)> =
            self.children(state, None).into_iter().map(|id| (id, None)).collect();
        while let Some((id, prefix)) = pending.pop() {
            let path = snapshot.expanded.find(prefix, self.func(state, id));
            if path.is_some() {
                self.expanded.insert(id);
                let children = self.children(state, Some(id));
                pending.extend(children.into_iter().map(|child| (child, path)));
            }
        }
        self.select_path(state, &snapshot.selected);
    }

    /// Select the node at `path`, or its nearest caller there is, expanding
    /// what is needed to see it.
    pub fn select_path(&mut self, state: &State, path: &[FuncId]) {
        let mut selected = None;
        for &func in path {
            let children = self.children(state, selected);
            let Some(id) = children.into_iter().find(|&id| self.func(state, id) == func) else {
                break;
            };
            self.expanded.extend(selected);
            selected = Some(id);
        }
        self.rebuild(state);
        let index = self.rows.iter().position(|row| Some(row.id) == selected);
        self.cursor.selected = index.unwrap_or(0);
    }

    /// Expand what is needed to see the functions in `matching`, and return
    /// how many nodes have them. In inverted trees, whose nodes are not known
    /// in advance, look only at those shown.
    pub fn show_matches(&mut self, state: &State, matching: &[bool]) -> usize {
        if self.is_inverted() {
            return self.rows.iter().filter(|row| matching[row.func as usize]).count();
        }
        let mut count = 0;
        for id in 0..state.view.nodes.len() as Id {
            let node = state.view.nodes.get(id);
            if state.tree.total[id as usize] == 0.0 || !matching[node.item as usize] {
                continue;
            }
            count += 1;
            let mut prefix = node.prefix;
            while let Some(id) = prefix.filter(|&id| self.expanded.insert(id)) {
                prefix = state.view.nodes.get(id).prefix;
            }
        }
        // Nodes that were expanded can be below others that were not.
        for id in self.expanded.clone() {
            let mut prefix = state.view.nodes.get(id).prefix;
            let mut path = Vec::new();
            while let Some(id) = prefix.filter(|id| !self.expanded.contains(id)) {
                path.push(id);
                prefix = state.view.nodes.get(id).prefix;
            }
            self.expanded.extend(path);
        }
        self.rebuild(state);
        count
    }

    /// Go to the next row, or the previous one, with a function in `matching`.
    pub fn go_to_match(&mut self, matching: &[bool], forward: bool) -> bool {
        let is_match = |&i: &usize| matching[self.rows[i].func as usize];
        let selected = self.cursor.selected;
        let found = if forward {
            (selected + 1..self.rows.len()).find(is_match)
        } else {
            (0..selected).rev().find(is_match)
        };
        self.cursor.selected = found.unwrap_or(selected);
        found.is_some()
    }
}
