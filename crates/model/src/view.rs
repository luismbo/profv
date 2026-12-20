//! The stacks of a profile after transforms and filters.
//!
//! As in the Firefox Profiler, a transform rewrites stacks, or drops their
//! samples. Each stack is rewritten once, however many samples it has.

use crate::tree::Callees;
use crate::{FuncId, NodeId, PathTable, Profile, StackId};
use std::ops::Range;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transform {
    /// Show only what the call node with these functions calls. If inverted,
    /// the path goes from the innermost function outwards.
    FocusNode {
        path: Vec<FuncId>,
        inverted: bool,
    },
    /// Show only what the function calls, merging all its calls.
    FocusFunction(FuncId),
    /// Remove a call node, charging what it did to its caller.
    MergeNode(Vec<FuncId>),
    /// Remove the function from every stack.
    MergeFunction(FuncId),
    /// Drop the samples with the function on their stack.
    DropFunction(FuncId),
    /// Charge whatever the function calls to itself.
    CollapseSubtree(FuncId),
    /// Join recursive calls of the function, even through others.
    CollapseRecursion(FuncId),
    CollapseDirectRecursion(FuncId),
    /// Replace consecutive functions of a group by one, from
    /// `Profile::group_func`.
    CollapseGroup {
        group: String,
        func: FuncId,
    },
}

impl Transform {
    /// Rewrite `stack`, outermost function first, or return `None` to drop it.
    pub fn apply(&self, profile: &Profile, mut stack: Vec<FuncId>) -> Option<Vec<FuncId>> {
        let first = |f: FuncId| stack.iter().position(|&g| g == f);
        match self {
            Transform::FocusNode { path, inverted: false } => {
                return stack.starts_with(path).then(|| stack.split_off(path.len() - 1));
            }
            Transform::FocusNode { path, inverted: true } => {
                let matches = path.len() <= stack.len()
                    && path.iter().eq(stack.iter().rev().take(path.len()));
                stack.truncate((stack.len() + 1).saturating_sub(path.len()));
                return matches.then_some(stack);
            }
            Transform::FocusFunction(f) => return first(*f).map(|i| stack.split_off(i)),
            Transform::MergeNode(path) => {
                if stack.starts_with(path) {
                    stack.remove(path.len() - 1);
                }
            }
            Transform::MergeFunction(f) => stack.retain(|g| g != f),
            Transform::DropFunction(f) => return first(*f).is_none().then_some(stack),
            Transform::CollapseSubtree(f) => {
                if let Some(i) = first(*f) {
                    stack.truncate(i + 1);
                }
            }
            Transform::CollapseRecursion(f) => {
                if let (Some(i), Some(j)) = (first(*f), stack.iter().rposition(|g| g == f)) {
                    stack.drain(i + 1..=j);
                }
            }
            Transform::CollapseDirectRecursion(f) => stack.dedup_by(|a, b| a == b && b == f),
            Transform::CollapseGroup { group, func } => {
                for f in &mut stack {
                    if profile.funcs[*f as usize].group.as_ref() == Some(group) {
                        *f = *func;
                    }
                }
                stack.dedup_by(|a, b| a == b && b == func);
            }
        }
        Some(stack)
    }
}

/// What to do to the stacks of a profile.
#[derive(Debug, Clone, Default)]
pub struct ViewOptions {
    /// In the order to apply them.
    pub transforms: Vec<Transform>,
    /// Show only samples with a function that matches: see `matches`.
    pub filter: Option<String>,
}

#[derive(Debug)]
pub struct View {
    /// Paths of functions.
    pub nodes: PathTable,
    of_stack: Vec<Option<NodeId>>,
    pub(crate) callees: Arc<Callees>,
}

/// Whether `name` has any of the comma-separated strings of `pattern`, in
/// upper or lower case.
pub fn matches(pattern: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    let mut parts = pattern.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    parts.any(|part| name.contains(&part))
}

/// Where in `name` are the strings of `pattern`, in order and without overlaps.
pub fn match_ranges(pattern: &str, name: &str) -> Vec<Range<usize>> {
    let lower = name.to_lowercase();
    // Few letters take other space in lower case. Then nobody knows where.
    if lower.len() != name.len() {
        return Vec::new();
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for part in pattern.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
        ranges.extend(lower.match_indices(&part).map(|(at, part)| at..at + part.len()));
    }
    ranges.retain(|r| name.is_char_boundary(r.start) && name.is_char_boundary(r.end));
    ranges.sort_by_key(|r| r.start);
    let mut end = 0;
    ranges.retain(|r| {
        let apart = r.start >= end;
        if apart {
            end = r.end;
        }
        apart
    });
    ranges
}

/// Whether each stack has samples of its own.
fn used_stacks(profile: &Profile) -> Vec<bool> {
    let mut used = vec![false; profile.stacks.len()];
    for stack in profile.threads.iter().flat_map(|t| t.stacks.iter().flatten()) {
        used[*stack as usize] = true;
    }
    used
}

impl View {
    pub fn new(profile: &Profile, options: &ViewOptions) -> Self {
        let (nodes, of_stack) = if options.transforms.is_empty() && options.filter.is_none() {
            Self::plain(profile)
        } else {
            Self::rewritten(profile, options)
        };
        let callees = Arc::new(Callees::new(&nodes));
        View { nodes, of_stack, callees }
    }

    /// A view of `nodes`, which are of no stack.
    pub(crate) fn of_nodes(nodes: PathTable) -> Self {
        let callees = Arc::new(Callees::new(&nodes));
        View { nodes, of_stack: Vec::new(), callees }
    }

    /// The nodes of stacks as they are, each from that of its prefix.
    fn plain(profile: &Profile) -> (PathTable, Vec<Option<NodeId>>) {
        let mut used = used_stacks(profile);
        // Prefixes come before the stacks that use them.
        for id in (0..used.len()).rev() {
            if let Some(prefix) = profile.stacks.get(id as StackId).prefix.filter(|_| used[id]) {
                used[prefix as usize] = true;
            }
        }
        let mut nodes = PathTable::default();
        let mut of_stack: Vec<Option<NodeId>> = vec![None; used.len()];
        for id in (0..used.len()).filter(|&id| used[id]) {
            let stack = profile.stacks.get(id as StackId);
            let prefix = stack.prefix.and_then(|prefix| of_stack[prefix as usize]);
            let func = profile.frames[stack.item as usize].func;
            of_stack[id] = Some(nodes.intern(prefix, func));
        }
        (nodes, of_stack)
    }

    fn rewritten(profile: &Profile, options: &ViewOptions) -> (PathTable, Vec<Option<NodeId>>) {
        let matching: Option<Vec<bool>> = options
            .filter
            .as_ref()
            .map(|filter| profile.funcs.iter().map(|f| matches(filter, &f.name)).collect());
        let mut nodes = PathTable::default();
        let (mut last, mut path): (Vec<FuncId>, Vec<NodeId>) = Default::default();
        let mut rewrite = |id: usize| {
            let frames = profile.stacks.items(id as StackId);
            let funcs = frames.iter().map(|&f| profile.frames[f as usize].func).collect();
            let stack = options
                .transforms
                .iter()
                .try_fold(funcs, |stack, transform| transform.apply(profile, stack))?;
            if matching.as_ref().is_some_and(|m| !stack.iter().any(|&f| m[f as usize])) {
                return None;
            }
            // Stacks often start as the one before, whose nodes are known.
            let common = stack.iter().zip(&last).take_while(|(a, b)| a == b).count();
            path.truncate(common);
            for &func in &stack[common..] {
                path.push(nodes.intern(path.last().copied(), func));
            }
            last = stack;
            path.last().copied()
        };
        let used = used_stacks(profile);
        let of_stack = used
            .iter()
            .enumerate()
            .map(|(id, used)| if *used { rewrite(id) } else { None })
            .collect();
        (nodes, of_stack)
    }

    /// The call node of a sample with `stack`, or `None` if it is not shown.
    pub fn node(&self, stack: Option<StackId>) -> Option<NodeId> {
        stack.and_then(|stack| self.of_stack[stack as usize])
    }

    pub fn func(&self, node: NodeId) -> FuncId {
        self.nodes.get(node).item
    }
}
