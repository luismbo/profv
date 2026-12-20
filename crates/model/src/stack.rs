//! The stack chart: the calls of a thread over time.

use crate::NodeId;
use crate::layout::Chart;
use crate::state::State;
use std::ops::Range;

/// A box on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    /// Columns from the left.
    pub start: usize,
    pub end: usize,
    pub node: NodeId,
    /// Its index in the row of the chart.
    index: usize,
}

pub struct StackChart {
    chart: Chart,
    /// What the chart is of: a version of the state's view, and a thread.
    of: Option<(u64, usize)>,
    pub range: Range<f64>,
    width: usize,
    /// The selected box is the one at this depth and time.
    pub depth: usize,
    pub time: f64,
    pub top: usize,
    /// Whether to show markers above.
    pub markers: bool,
}

impl Default for StackChart {
    fn default() -> Self {
        Self::new()
    }
}

impl StackChart {
    pub fn new() -> Self {
        StackChart {
            chart: Chart::default(),
            of: None,
            range: 0.0..0.0,
            width: 80,
            depth: 0,
            time: 0.0,
            top: 0,
            markers: true,
        }
    }

    pub fn set_width(&mut self, width: usize) {
        self.width = width.max(1);
    }

    pub fn chart(&self) -> &Chart {
        &self.chart
    }

    pub fn depths(&self) -> usize {
        self.chart.rows.len()
    }

    /// Show `thread` in `range`, and select a box that is there.
    pub fn update(&mut self, state: &State, thread: usize, range: Range<f64>) {
        let of = Some((state.version(), thread));
        if self.of != of {
            let thread = &state.profile.threads[thread];
            self.chart = Chart::stack_chart(&state.profile, &state.view, thread);
            self.of = of;
        }
        self.range = range;
        if !(self.range.start..=self.range.end).contains(&self.time) {
            self.time = (self.range.start + self.range.end) / 2.0;
        }
        if self.chart.at(0, self.time).is_none() {
            // The thread was idle, so go to the nearest box.
            let column = self.column(self.time);
            let cells = self.cells(0);
            let distance =
                |cell: &&Cell| cell.start.abs_diff(column).min(cell.end.abs_diff(column));
            if let Some(cell) = cells.iter().min_by_key(distance) {
                self.time = self.middle(cell);
            }
        }
        self.depth = self.depth.min(self.depths().saturating_sub(1));
        while self.depth > 0 && self.node().is_none() {
            self.depth -= 1;
        }
    }

    fn column(&self, time: f64) -> usize {
        let share = (time - self.range.start) / (self.range.end - self.range.start);
        ((share * self.width as f64).max(0.0) as usize).min(self.width - 1)
    }

    /// The time in the middle of `column`.
    fn time_of(&self, column: usize) -> f64 {
        let size = (self.range.end - self.range.start) / self.width as f64;
        self.range.start + (column as f64 + 0.5) * size
    }

    fn middle(&self, cell: &Cell) -> f64 {
        self.time_of((cell.start + cell.end - 1) / 2)
    }

    /// The index of the box at `time`.
    fn index(&self, depth: usize, time: f64) -> Option<usize> {
        let spans = self.chart.rows.get(depth)?;
        let i = spans.partition_point(|span| span.end <= time);
        (spans.get(i)?.start <= time).then_some(i)
    }

    pub fn span(&self) -> Option<Range<f64>> {
        self.chart.at(self.depth, self.time).map(|span| span.start..span.end)
    }

    /// The selected call node.
    pub fn node(&self) -> Option<NodeId> {
        self.chart.at(self.depth, self.time).map(|span| span.node)
    }

    /// The boxes of the row at `depth`. Each column has the one that is in its
    /// middle, so the narrow ones seen are a sample of them all.
    pub fn cells(&self, depth: usize) -> Vec<Cell> {
        let mut cells: Vec<Cell> = Vec::new();
        let selected = (depth == self.depth).then(|| self.column(self.time));
        for column in 0..self.width {
            let middle = self.time_of(column);
            let time = if selected == Some(column) { self.time } else { middle };
            let Some(index) = self.index(depth, time) else { continue };
            match cells.last_mut() {
                Some(last) if last.index == index => last.end = column + 1,
                _ => {
                    let node = self.chart.rows[depth][index].node;
                    cells.push(Cell { start: column, end: column + 1, node, index });
                }
            }
        }
        cells
    }

    pub fn is_selected(&self, depth: usize, cell: &Cell) -> bool {
        depth == self.depth && self.index(depth, self.time) == Some(cell.index)
    }

    /// Select the longest call of `node` that is shown, if there is one.
    pub fn select(&mut self, state: &State, node: NodeId) {
        let depth = state.view.nodes.items(node).len() - 1;
        let Some(row) = self.chart.rows.get(depth) else { return };
        let inside = |span: &crate::layout::Span| {
            span.start.max(self.range.start)..span.end.min(self.range.end)
        };
        let shown = row.iter().filter(|span| span.node == node).map(inside);
        let longest = shown
            .filter(|span| span.start < span.end)
            .max_by(|a, b| (a.end - a.start).total_cmp(&(b.end - b.start)));
        if let Some(span) = longest {
            (self.depth, self.time) = (depth, (span.start + span.end) / 2.0);
        }
    }

    /// Select the innermost call at `time`.
    pub fn go_to_time(&mut self, time: f64) {
        self.time = time;
        self.depth = usize::MAX;
    }

    /// Select the box at `depth` and `column`, and return whether it already
    /// was, or `None` if there is none.
    pub fn press(&mut self, depth: usize, column: usize) -> Option<bool> {
        let cells = self.cells(depth);
        let cell = cells.iter().find(|cell| (cell.start..cell.end).contains(&column))?;
        let was = self.is_selected(depth, cell);
        if !was {
            (self.depth, self.time) = (depth, self.time_of(column));
        }
        Some(was)
    }

    pub fn go_deeper(&mut self, by: isize) {
        let step = by.signum();
        for _ in 0..by.unsigned_abs() {
            let Some(depth) = self.depth.checked_add_signed(step) else { break };
            if self.chart.at(depth, self.time).is_none() {
                break;
            }
            self.depth = depth;
        }
    }

    pub fn go_aside(&mut self, forward: bool) {
        let cells = self.cells(self.depth);
        let current = cells.iter().position(|cell| self.is_selected(self.depth, cell));
        let next = current.and_then(|i| if forward { Some(i + 1) } else { i.checked_sub(1) });
        if let Some(cell) = next.and_then(|i| cells.get(i)) {
            self.time = self.middle(cell);
        }
    }

    pub fn scroll(&mut self, height: usize) {
        let last = self.depths().saturating_sub(height);
        let least = (self.depth + 1).saturating_sub(height);
        self.top = self.top.clamp(least, self.depth.max(least)).min(last);
    }
}
