//! The flame graph: which box is selected, what it is zoomed into, and the
//! cells of each box.

use crate::layout::Chart;
use crate::state::State;
use crate::stats::Merged;
use crate::tree::CallTree;
use crate::treeview::transformed_path;
use crate::view::{Transform, View};
use crate::{FuncId, NodeId};
use std::ops::Range;

/// A call node on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    /// Columns from the left.
    pub start: usize,
    pub end: usize,
    /// If there are several, too narrow to tell apart, the first one.
    pub node: NodeId,
    pub several: bool,
}

/// What is selected and zoomed into, by functions, which still make sense when
/// the tree changes.
#[derive(Debug, Clone)]
pub struct Position {
    pub selected: Vec<FuncId>,
    /// Without any, the whole graph is shown.
    zoom: Vec<FuncId>,
}

impl Position {
    /// Where things are after `transform`.
    pub fn transformed(&self, state: &State, transform: &Transform) -> Self {
        let apply = |path: &[FuncId]| transformed_path(&state.profile, transform, path, false);
        Position { selected: apply(&self.selected), zoom: apply(&self.zoom) }
    }
}

/// What a flame graph is of.
#[derive(Clone, Copy)]
pub struct Graph<'a> {
    view: &'a View,
    tree: &'a CallTree,
}

impl<'a> From<&'a State> for Graph<'a> {
    fn from(state: &'a State) -> Self {
        Graph { view: &state.view, tree: &state.tree }
    }
}

impl<'a> From<&'a Merged> for Graph<'a> {
    fn from(merged: &'a Merged) -> Self {
        Graph { view: &merged.view, tree: &merged.tree }
    }
}

type Zoom = (Option<NodeId>, Option<NodeId>);

#[derive(Default)]
pub struct FlameGraph {
    pub selected: Option<NodeId>,
    /// The node that takes up all the width.
    pub zoom: Option<NodeId>,
    /// What was zoomed into and selected, before and after going back.
    back: Vec<Zoom>,
    forward: Vec<Zoom>,
    /// Whether outermost functions are at the bottom.
    pub flipped: bool,
    /// By depth.
    pub rows: Vec<Vec<Cell>>,
    /// The first depth on the screen.
    pub top: usize,
    width: usize,
    stale: bool,
}

impl FlameGraph {
    pub fn new() -> Self {
        FlameGraph { width: 80, stale: true, ..FlameGraph::default() }
    }

    fn path(state: &State, node: Option<NodeId>) -> Vec<FuncId> {
        node.map_or(Vec::new(), |node| state.view.nodes.items(node))
    }

    pub fn position(&self, state: &State) -> Position {
        Position { selected: Self::path(state, self.selected), zoom: Self::path(state, self.zoom) }
    }

    /// Show `state`, which changed, at `position`, or the nearest callers left.
    pub fn restore(&mut self, state: &State, position: &Position) {
        self.back.clear();
        self.forward.clear();
        self.selected = state.nearest_node(&position.selected);
        self.zoom = state
            .nearest_node(&position.zoom)
            .filter(|&node| state.view.nodes.items(node).len() == position.zoom.len());
        self.stale = true;
    }

    /// Select `node`, and zoom out if it isn't in what is shown.
    pub fn select<'a>(&mut self, state: impl Into<Graph<'a>>, node: Option<NodeId>) {
        let state = state.into();
        self.selected = node;
        if let (Some(zoom), Some(node)) = (self.zoom, node)
            && !is_caller(state, zoom, node)
            && !is_caller(state, node, zoom)
        {
            self.zoom_to(None);
        }
    }

    fn zoom_to(&mut self, zoom: Option<NodeId>) {
        self.back.push((self.zoom, self.selected));
        self.forward.clear();
        self.zoom = zoom;
        self.stale = true;
    }

    /// Zoom into the selected box, and return whether that changed anything.
    pub fn zoom_in(&mut self) -> bool {
        let changes = self.selected.is_some() && self.zoom != self.selected;
        if changes {
            self.zoom_to(self.selected);
        }
        changes
    }

    /// Zoom out to the nearest caller with more samples. Others would look the
    /// same.
    pub fn zoom_out<'a>(&mut self, state: impl Into<Graph<'a>>) -> bool {
        let state = state.into();
        let Some(zoom) = self.zoom else { return false };
        let total = |node: NodeId| state.tree.total[node as usize];
        let mut next = state.view.nodes.get(zoom).prefix;
        while let Some(node) = next.filter(|&node| total(node) <= total(zoom)) {
            next = state.view.nodes.get(node).prefix;
        }
        // One with all the samples looks the same as the whole graph.
        self.zoom_to(next.filter(|&node| total(node) < state.tree.weight));
        true
    }

    pub fn reset_zoom(&mut self) -> bool {
        let changes = self.zoom.is_some();
        if changes {
            self.zoom_to(None);
        }
        changes
    }

    /// Go to the zoom before, or after if `forward`.
    pub fn go_back(&mut self, forward: bool) -> bool {
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let Some(view) = from.pop() else { return false };
        to.push((self.zoom, self.selected));
        (self.zoom, self.selected) = view;
        self.stale = true;
        true
    }

    pub fn set_width(&mut self, width: usize) {
        if self.width != width && width > 0 {
            self.width = width;
            self.stale = true;
        }
    }

    /// Update the boxes, if needed, and select one that can be seen.
    pub fn update<'a>(&mut self, state: impl Into<Graph<'a>>) {
        let state = state.into();
        if std::mem::take(&mut self.stale) {
            let range = match self.zoom {
                Some(node) => Chart::flame_span(state.view, state.tree, node),
                None => 0.0..state.tree.weight,
            };
            let least = (range.end - range.start) / self.width as f64 / 100.0;
            let chart = Chart::flame_graph_in(state.tree, least, &range);
            self.rows = chart.rows.iter().map(|row| cells(row, &range, self.width)).collect();
            // Those below have only boxes that are too small.
            let empty = self.rows.iter().position(Vec::is_empty);
            self.rows.truncate(empty.unwrap_or(self.rows.len()));
        }
        // If it can't be seen, its nearest caller that can.
        let mut next = self.selected;
        while let Some(node) = next.filter(|&node| self.find(state, node).is_none()) {
            next = state.view.nodes.get(node).prefix;
        }
        self.selected =
            next.or(self.zoom).or_else(|| self.rows.first()?.first().map(|cell| cell.node));
    }

    /// The depth of `node` and the index of its box there.
    fn find<'a>(&self, state: impl Into<Graph<'a>>, node: NodeId) -> Option<(usize, usize)> {
        let state = state.into();
        let depth = depth(state, node);
        let row = self.rows.get(depth)?;
        Some((depth, row.iter().position(|cell| cell.node == node)?))
    }

    pub fn depth<'a>(&self, state: impl Into<Graph<'a>>) -> usize {
        let state = state.into();
        self.selected.map_or(0, |node| depth(state, node))
    }

    /// Go to the caller, or to the main callee, and return whether there is one.
    pub fn go_deeper<'a>(&mut self, state: impl Into<Graph<'a>>, deeper: bool) -> bool {
        let state = state.into();
        self.update(state);
        let Some(selected) = self.selected else { return false };
        let next = if deeper {
            // Inside what is zoomed into, there is only the way to it.
            match self.zoom.filter(|&zoom| zoom != selected && is_caller(state, selected, zoom)) {
                Some(zoom) => {
                    let mut node = zoom;
                    while let Some(prefix) =
                        state.view.nodes.get(node).prefix.filter(|&prefix| prefix != selected)
                    {
                        node = prefix;
                    }
                    Some(node)
                }
                None => state.tree.children(Some(selected)).first().copied(),
            }
        } else {
            state.view.nodes.get(selected).prefix
        };
        let next = next.filter(|&node| self.find(state, node).is_some());
        self.selected = next.or(self.selected);
        next.is_some()
    }

    /// Go to the next box in the same row, or the previous one.
    pub fn go_aside<'a>(&mut self, state: impl Into<Graph<'a>>, forward: bool) -> bool {
        let state = state.into();
        self.update(state);
        let next = self.selected.and_then(|node| self.find(state, node)).and_then(|(row, i)| {
            let i = if forward { i + 1 } else { i.checked_sub(1)? };
            self.rows[row].get(i)
        });
        let Some(node) = next.map(|cell| cell.node) else { return false };
        self.selected = Some(node);
        true
    }

    /// Go to the next box in `matching`, or the previous one, from the
    /// outermost functions to the innermost.
    pub fn go_to_match<'a>(
        &mut self,
        state: impl Into<Graph<'a>>,
        matching: &[bool],
        forward: bool,
    ) -> bool {
        let state = state.into();
        self.update(state);
        let from = self.selected.and_then(|node| self.find(state, node));
        let boxes = self.rows.iter().enumerate().flat_map(|(depth, row)| {
            row.iter().enumerate().map(move |(i, cell)| ((depth, i), cell.node))
        });
        let mut found = boxes
            .filter(|(_, node)| matching[state.view.func(*node) as usize])
            .filter(|(place, _)| if forward { Some(*place) > from } else { Some(*place) < from });
        let found = if forward { found.next() } else { found.next_back() };
        self.selected = found.map(|(_, node)| node).or(self.selected);
        found.is_some()
    }

    /// Scroll as needed to show the selected box in `height` lines.
    pub fn scroll<'a>(&mut self, state: impl Into<Graph<'a>>, height: usize) {
        let state = state.into();
        let depth = self.depth(state);
        let last = self.rows.len().saturating_sub(height);
        let least = (depth + 1).saturating_sub(height);
        self.top = self.top.clamp(least, depth.max(least)).min(last);
    }

    /// The depth shown in `line` of `height`.
    pub fn depth_of_line(&self, line: usize, height: usize) -> usize {
        self.top + if self.flipped { height - 1 - line } else { line }
    }

    /// The box in `column` of the row at `depth`.
    pub fn at(&self, depth: usize, column: usize) -> Option<NodeId> {
        let row = self.rows.get(depth)?;
        row.iter().find(|cell| (cell.start..cell.end).contains(&column)).map(|cell| cell.node)
    }
}

fn depth(state: Graph, node: NodeId) -> usize {
    let prefixes = std::iter::successors(Some(node), |&node| state.view.nodes.get(node).prefix);
    prefixes.count() - 1
}

/// Whether `node` is `caller` or below it.
fn is_caller(state: Graph, caller: NodeId, node: NodeId) -> bool {
    std::iter::successors(Some(node), |&node| state.view.nodes.get(node).prefix)
        .any(|node| node == caller)
}

/// The cells of the boxes of a row, for `range` to take up `width` columns.
/// Those too narrow for a column share the ones that are left.
fn cells(row: &[crate::layout::Span], range: &Range<f64>, width: usize) -> Vec<Cell> {
    let scale = width as f64 / (range.end - range.start);
    let column = |position: f64| ((position - range.start) * scale).clamp(0.0, width as f64);
    let bounds = |span: &crate::layout::Span| {
        (column(span.start).round() as usize, column(span.end).round() as usize)
    };
    let mut taken = vec![false; width];
    let mut cells = Vec::new();
    for span in row {
        let (start, end) = bounds(span);
        if start < end {
            taken[start..end].fill(true);
            cells.push(Cell { start, end, node: span.node, several: false });
        }
    }
    let wide = cells.len();
    for span in row.iter().filter(|span| {
        let (start, end) = bounds(span);
        start == end
    }) {
        let start = (column(span.start) as usize).min(width - 1);
        match cells[wide..].last_mut() {
            Some(last) if last.start == start => last.several = true,
            _ if taken[start] => {}
            _ => cells.push(Cell { start, end: start + 1, node: span.node, several: false }),
        }
    }
    cells.sort_by_key(|cell| cell.start);
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Span;

    #[test]
    fn cells_share_columns_only_if_narrow() {
        let spans = [(0.0, 50.0), (50.0, 74.0), (75.0, 77.0), (77.0, 78.0), (90.0, 91.0)];
        let spans: Vec<_> =
            spans.iter().zip(0..).map(|(&(start, end), node)| Span { start, end, node }).collect();
        let cell = |start, end, node, several| Cell { start, end, node, several };
        assert_eq!(
            cells(&spans, &(0.0..100.0), 10),
            [
                cell(0, 5, 0, false),
                cell(5, 7, 1, false),
                cell(7, 8, 2, true),
                cell(9, 10, 4, false)
            ]
        );
        // Those outside of the range are cut.
        assert_eq!(cells(&spans[..2], &(25.0..50.0), 10), [cell(0, 10, 0, false)]);
    }
}
