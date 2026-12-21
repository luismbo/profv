//! The stacks of a profile after transforms and filters.
//!
//! As in the Firefox Profiler, a transform rewrites stacks, or drops their
//! samples. Each stack is rewritten once, however many samples it has.

use crate::tree::Callees;
use crate::{CategoryId, FuncId, Kind, NodeId, PathTable, Profile, StackId};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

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

/// Which frames to show, of profiles with the program's own code and the
/// foreign code that runs it, as the Firefox Profiler's JavaScript and
/// native code. The others are taken out of stacks, as if merged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Only {
    #[default]
    All,
    /// The program's own, and the foreign functions that show with it.
    Code,
    /// What isn't the program's own, nor code that a JIT compiler made,
    /// which has no name nor library.
    Native,
}

impl Only {
    pub const ALL: [Only; 3] = [Only::All, Only::Code, Only::Native];

    /// Whether to show `func`.
    pub fn keeps(self, profile: &Profile, func: FuncId) -> bool {
        let func = &profile.funcs[func as usize];
        match self {
            Only::All => true,
            Only::Code => func.kind == Kind::Code || func.kind == Kind::Group || func.with_code,
            Only::Native => {
                let jitted = func.group.is_none() && func.name.starts_with("0x");
                func.kind != Kind::Code && !jitted
            }
        }
    }

    /// Its name, in `profile`.
    pub fn name(self, profile: &Profile) -> &str {
        match self {
            Only::All => "All frames",
            Only::Code => profile.code_name(),
            Only::Native => "Native",
        }
    }
}

/// What to do to the stacks of a profile.
#[derive(Debug, Clone, Default)]
pub struct ViewOptions {
    /// In the order to apply them.
    pub transforms: Vec<Transform>,
    /// Applied after the transforms.
    pub only: Only,
    /// Show only samples with a function that matches: see `matches`.
    pub filter: Option<String>,
}

#[derive(Debug)]
pub struct View {
    /// Paths of functions.
    pub nodes: PathTable,
    /// Of each node: that of the frames it was made of.
    categories: Vec<CategoryId>,
    of_stack: Vec<Option<NodeId>>,
    pub(crate) callees: Arc<Callees>,
    /// Of each function, once asked for.
    func_categories: OnceLock<Vec<CategoryId>>,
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
        let (nodes, categories, of_stack) = if options.transforms.is_empty()
            && options.filter.is_none()
            && options.only == Only::All
        {
            Self::plain(profile)
        } else {
            Self::rewritten(profile, options)
        };
        let callees = Arc::new(Callees::new(&nodes));
        View { nodes, categories, of_stack, callees, func_categories: OnceLock::new() }
    }

    /// A view of `nodes`, which are of no stack, of `categories`.
    pub(crate) fn of_nodes(nodes: PathTable, categories: Vec<CategoryId>) -> Self {
        let callees = Arc::new(Callees::new(&nodes));
        View { nodes, categories, of_stack: Vec::new(), callees, func_categories: OnceLock::new() }
    }

    /// The nodes of stacks as they are, each from that of its prefix.
    fn plain(profile: &Profile) -> (PathTable, Vec<CategoryId>, Vec<Option<NodeId>>) {
        let mut used = used_stacks(profile);
        // Prefixes come before the stacks that use them.
        for id in (0..used.len()).rev() {
            if let Some(prefix) = profile.stacks.get(id as StackId).prefix.filter(|_| used[id]) {
                used[prefix as usize] = true;
            }
        }
        let mut nodes = PathTable::default();
        let mut categories = Vec::new();
        let mut of_stack: Vec<Option<NodeId>> = vec![None; used.len()];
        for id in (0..used.len()).filter(|&id| used[id]) {
            let stack = profile.stacks.get(id as StackId);
            let prefix = stack.prefix.and_then(|prefix| of_stack[prefix as usize]);
            let func = profile.frames[stack.item as usize].func;
            let node = nodes.intern(prefix, func);
            if node as usize == categories.len() {
                categories.push(profile.frame_category(stack.item));
            }
            of_stack[id] = Some(node);
        }
        (nodes, categories, of_stack)
    }

    fn rewritten(
        profile: &Profile,
        options: &ViewOptions,
    ) -> (PathTable, Vec<CategoryId>, Vec<Option<NodeId>>) {
        let matching: Option<Vec<bool>> = options
            .filter
            .as_ref()
            .map(|filter| profile.funcs.iter().map(|f| matches(filter, &f.name)).collect());
        let mut nodes = PathTable::default();
        let mut categories = Vec::new();
        let (mut last, mut path): (Vec<FuncId>, Vec<NodeId>) = Default::default();
        let mut rewrite = |id: usize| {
            let frames = profile.stacks.items(id as StackId);
            // A function's, from its innermost frame, if it is still there.
            let category = |func: FuncId| {
                let frame = frames.iter().rev().find(|&&f| profile.frames[f as usize].func == func);
                match frame {
                    Some(&frame) => profile.frame_category(frame),
                    None => profile.funcs[func as usize].kind.category(),
                }
            };
            let funcs = frames.iter().map(|&f| profile.frames[f as usize].func).collect();
            let mut stack = options
                .transforms
                .iter()
                .try_fold(funcs, |stack, transform| transform.apply(profile, stack))?;
            if options.only != Only::All {
                stack.retain(|&func| options.only.keeps(profile, func));
                // Nothing of it is shown.
                if stack.is_empty() {
                    return None;
                }
            }
            if matching.as_ref().is_some_and(|m| !stack.iter().any(|&f| m[f as usize])) {
                return None;
            }
            // Stacks often start as the one before, whose nodes are known.
            let common = stack.iter().zip(&last).take_while(|(a, b)| a == b).count();
            path.truncate(common);
            for &func in &stack[common..] {
                let node = nodes.intern(path.last().copied(), func);
                if node as usize == categories.len() {
                    categories.push(category(func));
                }
                path.push(node);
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
        (nodes, categories, of_stack)
    }

    /// The category of `node`.
    pub fn category(&self, node: NodeId) -> CategoryId {
        self.categories[node as usize]
    }

    /// The category of function `func`: of its first node, or of its kind.
    pub fn func_category(&self, profile: &Profile, func: FuncId) -> CategoryId {
        let categories = self.func_categories.get_or_init(|| {
            let mut categories: Vec<Option<CategoryId>> = vec![None; profile.funcs.len()];
            for node in 0..self.nodes.len() as NodeId {
                categories[self.func(node) as usize].get_or_insert(self.category(node));
            }
            let kind = |func: usize| profile.funcs[func].kind.category();
            categories.iter().enumerate().map(|(f, c)| c.unwrap_or_else(|| kind(f))).collect()
        });
        categories.get(func as usize).copied().unwrap_or(0)
    }

    /// The call node of a sample with `stack`, or `None` if it is not shown.
    pub fn node(&self, stack: Option<StackId>) -> Option<NodeId> {
        stack.and_then(|stack| self.of_stack[stack as usize])
    }

    pub fn func(&self, node: NodeId) -> FuncId {
        self.nodes.get(node).item
    }
}
