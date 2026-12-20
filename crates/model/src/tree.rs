//! The call tree of some samples.

use crate::view::View;
use crate::{NodeId, PathTable, Profile};
use std::ops::Range;
use std::sync::Arc;

/// The callees of each call node, whether they have samples or not. This
/// depends only on the view, so its trees share it.
#[derive(Debug)]
pub struct Callees {
    /// Grouped by prefix.
    order: Vec<NodeId>,
    /// Where the callees of each node start in `order`. Roots come first.
    starts: Vec<u32>,
}

impl Callees {
    pub fn new(nodes: &PathTable) -> Self {
        let slot = |id: usize| nodes.get(id as NodeId).prefix.map_or(0, |p| p as usize + 1);
        let mut starts = vec![0u32; nodes.len() + 2];
        for id in 0..nodes.len() {
            starts[slot(id) + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut order = vec![0; nodes.len()];
        for id in 0..nodes.len() {
            let place = &mut next[slot(id)];
            order[*place as usize] = id as NodeId;
            *place += 1;
        }
        Callees { order, starts }
    }

    fn of(&self, node: Option<NodeId>) -> &[NodeId] {
        let slot = node.map_or(0, |id| id as usize + 1);
        &self.order[self.starts[slot] as usize..self.starts[slot + 1] as usize]
    }
}

/// The weight of the samples at each call node.
#[derive(Debug)]
pub struct CallTree {
    /// Of those that end there.
    pub own: Vec<f64>,
    pub total: Vec<f64>,
    /// Of all samples shown, or in a comparison, of those of the old profile.
    pub weight: f64,
    /// In a comparison, where old samples weigh less than nothing, the total
    /// of what they weigh either way, which says if there are samples.
    magnitude: Option<Vec<f64>>,
    callees: Arc<Callees>,
}

impl CallTree {
    /// The samples of `threads` in `range`, or at any time.
    pub fn new(
        profile: &Profile,
        view: &View,
        threads: &[usize],
        range: Option<&Range<f64>>,
    ) -> Self {
        let n = view.nodes.len();
        let mut own = vec![0.0; n];
        let mut magnitude = Vec::new();
        let (mut weight, mut old) = (0.0, 0.0);
        for &thread in threads {
            let thread = &profile.threads[thread];
            for i in thread.samples_in(range) {
                if let Some(node) = view.node(thread.stacks[i]) {
                    let w = thread.weight(i);
                    own[node as usize] += w;
                    weight += w;
                    if w < 0.0 {
                        old -= w;
                        if magnitude.is_empty() {
                            magnitude = own.iter().map(|w: &f64| w.abs()).collect();
                            magnitude[node as usize] = 0.0;
                        }
                    }
                    if !magnitude.is_empty() {
                        magnitude[node as usize] += w.abs();
                    }
                }
            }
        }
        if magnitude.is_empty() {
            return Self::of_own(view, own, weight);
        }
        let mut tree = Self::of_own(view, own, old);
        tree.magnitude = Some(Self::of_own(view, magnitude, 0.0).total);
        tree
    }

    /// Whether node `id` has samples.
    pub fn has_samples(&self, id: NodeId) -> bool {
        match &self.magnitude {
            Some(magnitude) => magnitude[id as usize] > 0.0,
            None => self.total[id as usize] > 0.0,
        }
    }

    /// Whether old samples weigh less than nothing, to compare profiles.
    pub fn is_comparison(&self) -> bool {
        self.magnitude.is_some()
    }

    /// The tree of nodes where samples weighing `own`, `weight` in all, end.
    pub(crate) fn of_own(view: &View, own: Vec<f64>, weight: f64) -> Self {
        // Prefixes come before the nodes that use them.
        let mut total = own.clone();
        for id in (0..own.len()).rev() {
            if total[id] != 0.0
                && let Some(prefix) = view.nodes.get(id as NodeId).prefix
            {
                total[prefix as usize] += total[id];
            }
        }
        CallTree { own, total, weight, magnitude: None, callees: view.callees.clone() }
    }

    /// The callees of `node`, or the roots, whether they have samples or not.
    pub(crate) fn all_children(&self, node: Option<NodeId>) -> &[NodeId] {
        self.callees.of(node)
    }

    /// The callees of `node` that have samples, or the roots, by decreasing
    /// total. They are sorted here, as most are never looked at.
    pub fn children(&self, node: Option<NodeId>) -> Vec<NodeId> {
        let callees = self.callees.of(node).iter().copied();
        let mut children: Vec<_> = callees.filter(|&id| self.has_samples(id)).collect();
        // In comparisons, what changed most.
        let total = |id: NodeId| self.total[id as usize].abs();
        children.sort_unstable_by(|&a, &b| total(b).total_cmp(&total(a)).then(a.cmp(&b)));
        children
    }

    pub fn has_children(&self, node: NodeId) -> bool {
        self.callees.of(Some(node)).iter().any(|&id| self.has_samples(id))
    }
}
