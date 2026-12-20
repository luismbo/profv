//! Boxes of stack charts and flame graphs, and the timeline's CPU usage.

use crate::tree::CallTree;
use crate::{Profile, StackId, Thread};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: f64,
    pub end: f64,
    pub stack: StackId,
}

/// Rows of boxes, one per stack depth. In each, boxes are in order and don't
/// overlap.
#[derive(Debug, Default)]
pub struct Chart {
    pub rows: Vec<Vec<Span>>,
}

/// What to draw for one box, or for several that are too narrow to tell apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Visible {
    /// In pixels from the left of the chart.
    pub x: f32,
    pub width: f32,
    /// The first box, as an index into its row.
    pub first: usize,
    pub count: usize,
}

impl Chart {
    /// The calls of a thread over time.
    pub fn stack_chart(profile: &Profile, thread: &Thread) -> Self {
        let mut rows: Vec<Vec<Span>> = Vec::new();
        let mut open: Vec<(StackId, f64)> = Vec::new();
        let mut path = Vec::new();
        let mut previous = None;
        let mut close = |open: &mut Vec<(StackId, f64)>, depth: usize, end: f64| {
            while open.len() > depth {
                let (stack, start) = open.pop().unwrap();
                let row = open.len();
                if rows.len() <= row {
                    rows.resize_with(row + 1, Vec::new);
                }
                rows[row].push(Span { start, end, stack });
            }
        };
        for (i, &stack) in thread.stacks.iter().enumerate() {
            if stack == previous {
                continue;
            }
            let start = thread.span(i, profile.range.start).start;
            profile.stacks.path(stack, &mut path);
            let common = open.iter().zip(&path).take_while(|(o, p)| o.0 == **p).count();
            close(&mut open, common, start);
            open.extend(path[common..].iter().map(|&id| (id, start)));
            previous = stack;
        }
        close(&mut open, 0, thread.times.last().copied().unwrap_or(profile.range.start));
        Chart { rows }
    }

    /// A flame graph, whose unit is samples, without the calls that have fewer
    /// than `least` samples.
    pub fn flame_graph(tree: &CallTree, least: f64) -> Self {
        let mut rows: Vec<Vec<Span>> = Vec::new();
        let mut level = vec![(None, 0.0)];
        while !level.is_empty() {
            let mut row = Vec::new();
            let mut next = Vec::new();
            for (parent, mut start) in level {
                for stack in tree.children(parent) {
                    let total = tree.total[stack as usize] as f64;
                    // The ones after it have even fewer.
                    if total < least {
                        break;
                    }
                    let end = start + total;
                    row.push(Span { start, end, stack });
                    next.push((Some(stack), start));
                    start = end;
                }
            }
            if !row.is_empty() {
                rows.push(row);
            }
            level = next;
        }
        Chart { rows }
    }

    /// What to draw of a row to show `range` in `width` pixels. Boxes narrower
    /// than `min` pixels are merged with other narrow ones next to them, so
    /// the work depends on the width and not on how many boxes there are.
    pub fn visible(&self, row: usize, range: &Range<f64>, width: f32, min: f32) -> Vec<Visible> {
        let Some(spans) = self.rows.get(row) else { return Vec::new() };
        let scale = width as f64 / (range.end - range.start);
        let mut result: Vec<Visible> = Vec::new();
        let mut after_narrow = false;
        let mut i = spans.partition_point(|s| s.end <= range.start);
        while let Some(span) = spans.get(i).filter(|s| s.start < range.end) {
            let start = span.start.max(range.start);
            let mut end = span.end.min(range.end);
            let mut next = i + 1;
            let least = start + min as f64 / scale;
            let narrow = end < least;
            if narrow {
                next = skip(spans, next, least);
                // The next box can start inside this pixel, and is wide enough
                // to have its own.
                let limit = spans.get(next).map_or(range.end, |s| s.start.min(range.end));
                end = least.min(limit).max(end);
            }
            let x = ((start - range.start) * scale) as f32;
            let width = ((end - start) * scale) as f32;
            match result.last_mut() {
                Some(last) if narrow && after_narrow && x - (last.x + last.width) < min => {
                    last.width = x + width - last.x;
                    last.count += next - i;
                }
                _ => result.push(Visible { x, width, first: i, count: next - i }),
            }
            after_narrow = narrow;
            i = next;
        }
        result
    }

    /// The box at `position` in a row.
    pub fn at(&self, row: usize, position: f64) -> Option<&Span> {
        let spans = self.rows.get(row)?;
        let i = spans.partition_point(|s| s.end <= position);
        spans.get(i).filter(|s| s.start <= position)
    }

    pub fn len(&self) -> usize {
        self.rows.iter().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// The first box from index `from` on that ends after `time`. It is usually
/// near, so look there first.
fn skip(spans: &[Span], from: usize, time: f64) -> usize {
    let (mut low, mut step) = (from, 1);
    while spans.get(low + step - 1).is_some_and(|s| s.end <= time) {
        low += step;
        step *= 2;
    }
    let high = (low + step - 1).min(spans.len());
    low + spans[low..high].partition_point(|s| s.end <= time)
}

/// How busy a thread was in each of `bins` equal parts of `range`, from 0 to 1.
pub fn activity(profile: &Profile, thread: &Thread, range: &Range<f64>, bins: usize) -> Vec<f32> {
    let mut busy = vec![0f64; bins];
    let size = (range.end - range.start) / bins as f64;
    for i in thread.samples_in(range) {
        if thread.stacks[i].is_none() {
            continue;
        }
        let span = thread.span(i, profile.range.start);
        let start = (span.start.max(range.start) - range.start) / size;
        let end = (span.end.min(range.end) - range.start) / size;
        let mut bin = start as usize;
        while bin < bins && (bin as f64) < end {
            busy[bin] += end.min(bin as f64 + 1.0) - start.max(bin as f64);
            bin += 1;
        }
    }
    busy.into_iter().map(|b| b as f32).collect()
}
