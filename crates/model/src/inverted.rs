//! Call trees that start at the functions that were running.
//!
//! Reversed stacks have little in common, so a whole inverted tree can have
//! as many nodes as the frames of all stacks. This finds the callers of a
//! node only when asked for them.

use crate::tree::CallTree;
use crate::view::View;
use crate::{CategoryId, FuncId, NodeId};
use std::ops::Range;

/// The index of a node of an inverted tree, for that tree only.
pub type InvertedId = u32;

#[derive(Debug)]
struct Node {
    func: FuncId,
    total: f64,
    /// The call nodes that this one stands for, with the weight of the samples
    /// that came through each.
    calls: Vec<(NodeId, f64)>,
    /// Once they are known.
    callers: Option<Range<InvertedId>>,
}

#[derive(Debug)]
pub struct InvertedTree {
    nodes: Vec<Node>,
    roots: Range<InvertedId>,
}

impl InvertedTree {
    /// The samples of `tree`, of `view`, inverted.
    pub fn new(view: &View, tree: &CallTree) -> Self {
        let own = tree.own.iter().enumerate().filter(|(_, weight)| **weight != 0.0);
        let calls = own.map(|(id, &weight)| (id as NodeId, weight)).collect();
        let mut inverted = InvertedTree { nodes: Vec::new(), roots: 0..0 };
        inverted.roots = inverted.add(view, calls);
        inverted
    }

    /// Add a node for each function of `calls`, by decreasing total.
    fn add(&mut self, view: &View, mut calls: Vec<(NodeId, f64)>) -> Range<InvertedId> {
        calls.sort_unstable_by_key(|&(id, _)| (view.func(id), id));
        calls.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            if same {
                kept.1 += next.1;
            }
            same
        });
        let start = self.nodes.len();
        for calls in calls.chunk_by(|a, b| view.func(a.0) == view.func(b.0)) {
            self.nodes.push(Node {
                func: view.func(calls[0].0),
                total: calls.iter().map(|(_, weight)| weight).sum(),
                calls: calls.to_vec(),
                callers: None,
            });
        }
        // Keeps the order of functions for those with the same total.
        self.nodes[start..].sort_by(|a, b| b.total.total_cmp(&a.total));
        start as InvertedId..self.nodes.len() as InvertedId
    }

    pub fn func(&self, node: InvertedId) -> FuncId {
        self.nodes[node as usize].func
    }

    /// That of the first call node that `node` stands for.
    pub fn category(&self, view: &View, node: InvertedId) -> CategoryId {
        view.category(self.nodes[node as usize].calls[0].0)
    }

    /// The weight of the samples where the function was called through this
    /// path. Those of the roots are the functions' own.
    pub fn total(&self, node: InvertedId) -> f64 {
        self.nodes[node as usize].total
    }

    /// Whether something called `node`.
    pub fn has_children(&self, view: &View, node: InvertedId) -> bool {
        self.nodes[node as usize].calls.iter().any(|&(id, _)| view.nodes.get(id).prefix.is_some())
    }

    /// The callers of `node`, or the roots, by decreasing total.
    pub fn children(&mut self, view: &View, node: Option<InvertedId>) -> Range<InvertedId> {
        let Some(node) = node.map(|node| node as usize) else { return self.roots.clone() };
        if let Some(callers) = &self.nodes[node].callers {
            return callers.clone();
        }
        let calls = self.nodes[node].calls.iter();
        let prefixes =
            calls.filter_map(|&(id, weight)| Some((view.nodes.get(id).prefix?, weight))).collect();
        let callers = self.add(view, prefixes);
        self.nodes[node].callers = Some(callers.clone());
        callers
    }
}
