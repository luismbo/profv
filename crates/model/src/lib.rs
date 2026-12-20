//! Profiles, and the layouts of their views, for any interface to draw.

pub mod layout;
pub mod synthetic;
pub mod tree;

use std::collections::HashMap;
use std::ops::Range;

pub type FuncId = u32;
pub type StackId = u32;

#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    pub category: u8,
}

/// A call node: a function, called from the stack `prefix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stack {
    pub prefix: Option<StackId>,
    pub func: FuncId,
}

/// Stacks, each one unique and after its prefix, so that they also are the
/// nodes of the top-down call tree.
#[derive(Debug, Default)]
pub struct StackTable {
    stacks: Vec<Stack>,
    ids: HashMap<Stack, StackId>,
}

impl StackTable {
    pub fn intern(&mut self, stack: Stack) -> StackId {
        if let Some(prefix) = stack.prefix {
            assert!((prefix as usize) < self.stacks.len(), "unknown prefix");
        }
        *self.ids.entry(stack).or_insert_with(|| {
            self.stacks.push(stack);
            (self.stacks.len() - 1) as StackId
        })
    }

    pub fn get(&self, id: StackId) -> Stack {
        self.stacks[id as usize]
    }

    pub fn len(&self) -> usize {
        self.stacks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stacks.is_empty()
    }

    /// Replace `path` with the stacks from the outermost one to `id`.
    pub fn path(&self, id: Option<StackId>, path: &mut Vec<StackId>) {
        path.clear();
        let mut next = id;
        while let Some(id) = next {
            path.push(id);
            next = self.get(id).prefix;
        }
        path.reverse();
    }
}

/// Samples in order of time. Each one stands for the time since the one before.
#[derive(Debug, Default)]
pub struct Thread {
    pub name: String,
    /// In milliseconds.
    pub times: Vec<f64>,
    /// `None` when the thread was idle.
    pub stacks: Vec<Option<StackId>>,
}

impl Thread {
    /// The samples whose time overlaps `range`.
    pub fn samples_in(&self, range: &Range<f64>) -> Range<usize> {
        let start = self.times.partition_point(|&t| t <= range.start);
        let last = self.times.partition_point(|&t| t < range.end);
        start..(last + 1).min(self.times.len()).max(start)
    }

    /// When sample `i` starts and ends.
    pub fn span(&self, i: usize, origin: f64) -> Range<f64> {
        let start = if i == 0 { origin } else { self.times[i - 1] };
        start..self.times[i]
    }
}

#[derive(Debug, Default)]
pub struct Profile {
    pub funcs: Vec<Func>,
    pub stacks: StackTable,
    pub threads: Vec<Thread>,
    /// In milliseconds.
    pub range: Range<f64>,
}

impl Profile {
    pub fn func_of(&self, stack: StackId) -> &Func {
        &self.funcs[self.stacks.get(stack).func as usize]
    }
}

#[cfg(test)]
mod tests;
