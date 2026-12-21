//! Functions with their samples, and their callers and callees.

use crate::tree::CallTree;
use crate::view::View;
use crate::{CategoryId, FuncId, NodeId, PathTable, Profile};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuncStats {
    pub func: FuncId,
    /// The weight of samples where it was running.
    pub own: f64,
    /// The weight of samples with it on the stack, each counted once.
    pub total: f64,
}

/// Every function with samples in `tree`, of `view`, by decreasing own
/// weight.
pub fn functions(profile: &Profile, view: &View, tree: &CallTree) -> Vec<FuncStats> {
    let mut own = vec![0.0; profile.funcs.len()];
    let mut total = vec![0.0; profile.funcs.len()];
    // Visit the tree depth first. Each function counts where it is outermost,
    // which is where it is not yet open.
    let mut open = vec![0u32; profile.funcs.len()];
    // In comparisons, totals can be 0 for functions with samples.
    let mut seen = vec![false; profile.funcs.len()];
    enum Step {
        Enter(NodeId),
        Leave(FuncId),
    }
    let roots = tree.all_children(None);
    let mut steps: Vec<_> = roots.iter().map(|&node| Step::Enter(node)).collect();
    while let Some(step) = steps.pop() {
        match step {
            Step::Leave(func) => open[func as usize] -= 1,
            Step::Enter(node) if !tree.has_samples(node) => {}
            Step::Enter(node) => {
                let func = view.func(node);
                seen[func as usize] = true;
                own[func as usize] += tree.own[node as usize];
                if open[func as usize] == 0 {
                    total[func as usize] += tree.total[node as usize];
                }
                open[func as usize] += 1;
                steps.push(Step::Leave(func));
                steps.extend(tree.all_children(Some(node)).iter().map(|&node| Step::Enter(node)));
            }
        }
    }
    let mut stats: Vec<_> = (0..profile.funcs.len())
        .filter(|&f| seen[f])
        .map(|f| FuncStats { func: f as FuncId, own: own[f], total: total[f] })
        .collect();
    stats.sort_by(|a, b| {
        let name = |s: &FuncStats| &profile.funcs[s.func as usize].name;
        b.own
            .total_cmp(&a.own)
            .then(b.total.total_cmp(&a.total))
            .then_with(|| name(a).cmp(name(b)))
            .then(a.func.cmp(&b.func))
    });
    stats
}

/// Who called a function, and what it called. Each sample counts once, for
/// the outermost call of the function, so both add up to `total`.
#[derive(Debug, PartialEq)]
pub struct Neighbors {
    pub own: f64,
    pub total: f64,
    /// `None` is for calls from nothing.
    pub callers: Vec<(Option<FuncId>, f64)>,
    /// Without the function's own weight in its outermost calls.
    pub callees: Vec<(FuncId, f64)>,
}

pub fn neighbors(view: &View, tree: &CallTree, func: FuncId) -> Neighbors {
    let mut callers: HashMap<Option<FuncId>, f64> = HashMap::new();
    let mut callees: HashMap<FuncId, f64> = HashMap::new();
    let (mut own, mut total) = (0.0, 0.0);
    // Whether each node is the function, or below it. Prefixes come first.
    let mut inside = vec![false; view.nodes.len()];
    for id in 0..view.nodes.len() {
        let node = view.nodes.get(id as NodeId);
        let is_func = node.item == func;
        let below = node.prefix.is_some_and(|prefix| inside[prefix as usize]);
        inside[id] = is_func || below;
        if is_func {
            own += tree.own[id];
        }
        // Outermost calls only.
        if !is_func || below || tree.total[id] == 0.0 {
            continue;
        }
        total += tree.total[id];
        *callers.entry(node.prefix.map(|prefix| view.func(prefix))).or_default() += tree.total[id];
        for &callee in tree.all_children(Some(id as NodeId)) {
            if tree.total[callee as usize] != 0.0 {
                *callees.entry(view.func(callee)).or_default() += tree.total[callee as usize];
            }
        }
    }
    Neighbors { own, total, callers: sorted(callers), callees: sorted(callees) }
}

fn sorted<K: Ord + Copy>(weights: HashMap<K, f64>) -> Vec<(K, f64)> {
    let mut list: Vec<_> = weights.into_iter().collect();
    list.sort_by(|a, b| match b.1.total_cmp(&a.1) {
        Ordering::Equal => a.0.cmp(&b.0),
        order => order,
    });
    list
}

/// Stacks from a function on, with all of its calls merged. The function is
/// node 0.
#[derive(Debug)]
pub struct Merged {
    pub view: View,
    pub tree: CallTree,
}

impl Merged {
    fn new(nodes: PathTable, categories: Vec<CategoryId>, mut own: Vec<f64>) -> Self {
        own.resize(nodes.len(), 0.0);
        let view = View::of_nodes(nodes, categories);
        let weight = own.iter().sum();
        let tree = CallTree::of_own(&view, own, weight);
        Merged { view, tree }
    }
}

/// Say that `node` is of `category`, if it is new.
fn categorize(categories: &mut Vec<CategoryId>, node: NodeId, category: CategoryId) {
    if categories.len() == node as usize {
        categories.push(category);
    }
}

fn add(own: &mut Vec<f64>, node: NodeId, weight: f64) {
    if own.len() <= node as usize {
        own.resize(node as usize + 1, 0.0);
    }
    own[node as usize] += weight;
}

/// What `func` called, and what that did. As in `neighbors`, each sample
/// counts once, for the outermost call.
pub fn merged_callees(view: &View, tree: &CallTree, func: FuncId) -> Merged {
    let mut nodes = PathTable::default();
    nodes.intern(None, func);
    let mut categories = Vec::new();
    let mut own = Vec::new();
    // The merged node of each one that is the function, or below it.
    let mut merged: Vec<Option<NodeId>> = vec![None; view.nodes.len()];
    for id in 0..view.nodes.len() {
        let node = view.nodes.get(id as NodeId);
        let prefix = node.prefix.and_then(|prefix| merged[prefix as usize]);
        if tree.total[id] == 0.0 || (prefix.is_none() && node.item != func) {
            continue;
        }
        let new = nodes.intern(prefix, node.item);
        categorize(&mut categories, new, view.category(id as NodeId));
        merged[id] = Some(new);
        add(&mut own, new, tree.own[id]);
    }
    categorize(&mut categories, 0, 0);
    Merged::new(nodes, categories, own)
}

/// Who called `func`, and who called them.
pub fn merged_callers(view: &View, tree: &CallTree, func: FuncId) -> Merged {
    let mut nodes = PathTable::default();
    nodes.intern(None, func);
    let mut own = Vec::new();
    let mut categories = Vec::new();
    let mut inside = vec![false; view.nodes.len()];
    for id in 0..view.nodes.len() {
        let node = view.nodes.get(id as NodeId);
        let below = node.prefix.is_some_and(|prefix| inside[prefix as usize]);
        inside[id] = below || node.item == func;
        if below || node.item != func || tree.total[id] == 0.0 {
            continue;
        }
        categorize(&mut categories, 0, view.category(id as NodeId));
        let mut last = 0;
        let mut next = node.prefix;
        while let Some(caller) = next {
            last = nodes.intern(Some(last), view.func(caller));
            categorize(&mut categories, last, view.category(caller));
            next = view.nodes.get(caller).prefix;
        }
        add(&mut own, last, tree.total[id]);
    }
    // Of the function, if nothing called it.
    categorize(&mut categories, 0, 0);
    Merged::new(nodes, categories, own)
}
