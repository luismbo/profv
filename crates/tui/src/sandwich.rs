//! The callers of a function as a flame graph above it, and its callees as
//! another below, with all of its calls merged.

use crate::flame::{Cell, FlameGraph, Graph};
use crate::tables::Cursor;
use model::state::State;
use model::stats::{self, Merged};
use model::{FuncId, NodeId};

pub struct Side {
    pub merged: Merged,
    pub flame: FlameGraph,
}

impl Side {
    fn new(merged: Merged) -> Self {
        Side { merged, flame: FlameGraph::new() }
    }

    fn graph(&self) -> Graph<'_> {
        (&self.merged).into()
    }

    fn depth(&self) -> usize {
        self.flame.depth(self.graph())
    }

    fn go_deeper(&mut self, deeper: bool) -> bool {
        self.flame.go_deeper(&self.merged, deeper)
    }

    pub fn func(&self, node: NodeId) -> FuncId {
        self.merged.view.func(node)
    }
}

pub struct Sandwich {
    /// Both start from the function, which is only drawn for the callees.
    callers: Side,
    callees: Side,
    /// Whether the selected box is a caller.
    in_callers: bool,
    /// How many lines the callers have.
    above: usize,
}

impl Sandwich {
    pub fn new(state: &State, func: FuncId) -> Self {
        Sandwich {
            callers: Side::new(stats::merged_callers(&state.view, &state.tree, func)),
            callees: Side::new(stats::merged_callees(&state.view, &state.tree, func)),
            in_callers: false,
            above: 0,
        }
    }

    /// The side with the selected box.
    pub fn side(&self) -> &Side {
        if self.in_callers { &self.callers } else { &self.callees }
    }

    pub fn selected(&self) -> Option<FuncId> {
        let side = self.side();
        // Nothing is, until it is drawn, but the function.
        Some(side.func(side.flame.selected.unwrap_or(0)))
    }

    /// Update the boxes, and scroll as needed to show the selected one.
    pub fn set_size(&mut self, width: usize, height: usize) {
        for side in [&mut self.callers, &mut self.callees] {
            side.flame.set_width(width);
            side.flame.update(&side.merged);
        }
        let callers = self.callers.flame.rows.len().saturating_sub(1);
        let callees = self.callees.flame.rows.len();
        // Half for each, unless one needs less.
        self.above = callers.min((height / 2).max(height.saturating_sub(callees)));
        let selected = if self.in_callers { self.callers.depth().max(1) - 1 } else { 0 };
        let mut cursor = Cursor { selected, top: self.callers.flame.top };
        cursor.scroll(callers, self.above);
        self.callers.flame.top = cursor.top;
        self.callees.flame.scroll(&self.callees.merged, height - self.above);
    }

    /// The side and depth shown in `line`.
    fn place(&self, line: usize) -> (bool, usize) {
        match self.above.checked_sub(line + 1) {
            Some(up) => (true, self.callers.flame.top + up + 1),
            None => (false, self.callees.flame.top + line - self.above),
        }
    }

    /// The boxes in `line`, and what they are of.
    pub fn row(&self, line: usize) -> (&Side, &[Cell]) {
        let (in_callers, depth) = self.place(line);
        let side = if in_callers { &self.callers } else { &self.callees };
        (side, side.flame.rows.get(depth).map_or(&[], Vec::as_slice))
    }

    pub fn is_selected(&self, side: &Side, node: NodeId) -> bool {
        std::ptr::eq(side, self.side()) && side.flame.selected == Some(node)
    }

    /// Select the box at `line` and `column`, and return whether it already
    /// was, or `None` if there is none.
    pub fn press(&mut self, line: usize, column: usize) -> Option<bool> {
        let (in_callers, depth) = self.place(line);
        let side = if in_callers { &mut self.callers } else { &mut self.callees };
        let node = side.flame.at(depth, column)?;
        let was = self.in_callers == in_callers && side.flame.selected == Some(node);
        side.flame.selected = Some(node);
        self.in_callers = in_callers;
        Some(was)
    }

    fn step(&mut self, down: bool) -> bool {
        if self.in_callers {
            if !down {
                return self.callers.go_deeper(true);
            }
            self.callers.go_deeper(false);
            if self.callers.depth() == 0 {
                self.in_callers = false;
                self.callees.flame.selected = Some(0);
            }
            return true;
        }
        if down || self.callees.depth() > 0 {
            return self.callees.go_deeper(down);
        }
        self.callers.flame.selected = Some(0);
        self.in_callers = self.callers.go_deeper(true);
        self.in_callers
    }

    /// Go `by` lines down.
    pub fn go(&mut self, by: isize) {
        for _ in 0..by.unsigned_abs() {
            if !self.step(by > 0) {
                break;
            }
        }
    }

    pub fn go_aside(&mut self, forward: bool) {
        let side = if self.in_callers { &mut self.callers } else { &mut self.callees };
        side.flame.go_aside(&side.merged, forward);
    }
}
