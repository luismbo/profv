//! The call tree of some samples.

use crate::{Profile, StackId, StackTable};
use std::cmp::Reverse;
use std::ops::Range;
use std::sync::Arc;

/// The callees of each stack, whether they have samples or not. This depends
/// only on the stacks, so the trees of a profile share it.
#[derive(Debug)]
pub struct Callees {
    /// Grouped by prefix.
    order: Vec<StackId>,
    /// Where the callees of each stack start in `order`. Roots come first.
    starts: Vec<u32>,
}

impl Callees {
    pub fn new(stacks: &StackTable) -> Self {
        let slot = |id: usize| stacks.get(id as StackId).prefix.map_or(0, |p| p as usize + 1);
        let mut starts = vec![0u32; stacks.len() + 2];
        for id in 0..stacks.len() {
            starts[slot(id) + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut order = vec![0; stacks.len()];
        for id in 0..stacks.len() {
            let place = &mut next[slot(id)];
            order[*place as usize] = id as StackId;
            *place += 1;
        }
        Callees { order, starts }
    }

    fn of(&self, stack: Option<StackId>) -> &[StackId] {
        let slot = stack.map_or(0, |id| id as usize + 1);
        &self.order[self.starts[slot] as usize..self.starts[slot + 1] as usize]
    }
}

/// Sample counts of each stack.
#[derive(Debug)]
pub struct CallTree {
    pub own: Vec<u32>,
    pub total: Vec<u32>,
    pub samples: u32,
    callees: Arc<Callees>,
}

impl CallTree {
    pub fn new(
        profile: &Profile,
        callees: &Arc<Callees>,
        threads: &[usize],
        range: &Range<f64>,
    ) -> Self {
        let n = profile.stacks.len();
        let mut own = vec![0u32; n];
        let mut samples = 0;
        for &thread in threads {
            let thread = &profile.threads[thread];
            for stack in thread.stacks[thread.samples_in(range)].iter().flatten() {
                own[*stack as usize] += 1;
                samples += 1;
            }
        }
        // Prefixes come before the stacks that use them.
        let mut total = own.clone();
        for id in (0..n).rev() {
            if total[id] > 0
                && let Some(prefix) = profile.stacks.get(id as StackId).prefix
            {
                total[prefix as usize] += total[id];
            }
        }
        CallTree { own, total, samples, callees: callees.clone() }
    }

    /// The callees of `stack` that have samples, or the outermost stacks, by
    /// decreasing total. They are sorted here, as most are never looked at.
    pub fn children(&self, stack: Option<StackId>) -> Vec<StackId> {
        let callees = self.callees.of(stack).iter().copied();
        let mut children: Vec<_> = callees.filter(|&id| self.total[id as usize] > 0).collect();
        children.sort_unstable_by_key(|&id| (Reverse(self.total[id as usize]), id));
        children
    }

    pub fn has_children(&self, stack: StackId) -> bool {
        self.callees.of(Some(stack)).iter().any(|&id| self.total[id as usize] > 0)
    }
}
