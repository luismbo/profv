//! Boxes of stack charts and flame graphs, and the timeline's CPU usage.

use crate::tree::CallTree;
use crate::view::View;
use crate::{MarkerKind, NodeId, Profile, Thread};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: f64,
    pub end: f64,
    pub node: NodeId,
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
    pub fn stack_chart(profile: &Profile, view: &View, thread: &Thread) -> Self {
        let mut rows: Vec<Vec<Span>> = Vec::new();
        let mut open: Vec<(NodeId, f64)> = Vec::new();
        let mut path = Vec::new();
        let mut previous = None;
        let mut last_end = profile.range.start;
        let mut close = |open: &mut Vec<(NodeId, f64)>, depth: usize, end: f64| {
            while open.len() > depth {
                let (node, start) = open.pop().unwrap();
                let row = open.len();
                if rows.len() <= row {
                    rows.resize_with(row + 1, Vec::new);
                }
                rows[row].push(Span { start, end, node });
            }
        };
        for i in 0..thread.times.len() {
            let node = view.node(thread.stacks[i]);
            let Range { start, end } = thread.span(i, profile.range.start);
            if start > last_end {
                // Nobody knows what it did until now: it was waiting.
                close(&mut open, 0, last_end);
                previous = None;
            }
            last_end = end;
            if node == previous {
                continue;
            }
            view.nodes.path(node, &mut path);
            let common = open.iter().zip(&path).take_while(|(o, p)| o.0 == **p).count();
            close(&mut open, common, start);
            open.extend(path[common..].iter().map(|&id| (id, start)));
            previous = node;
        }
        close(&mut open, 0, thread.times.last().copied().unwrap_or(profile.range.start));
        Chart { rows }
    }

    /// A flame graph, in the unit of the samples, without the calls that have fewer
    /// than `least`.
    pub fn flame_graph(tree: &CallTree, least: f64) -> Self {
        Self::flame_graph_in(tree, least, &(0.0..tree.weight))
    }

    /// Where `node` is in the flame graph of `tree`.
    pub fn flame_span(view: &View, tree: &CallTree, node: NodeId) -> Range<f64> {
        let mut start = 0.0;
        let mut next = Some(node);
        while let Some(id) = next {
            next = view.nodes.get(id).prefix;
            let before = tree.children(next).into_iter().take_while(|&other| other != id);
            start += before.map(|other| tree.total[other as usize]).sum::<f64>();
        }
        start..start + tree.total[node as usize]
    }

    /// The part of a flame graph that is in `range`, with whole boxes.
    pub fn flame_graph_in(tree: &CallTree, least: f64, range: &Range<f64>) -> Self {
        let mut rows: Vec<Vec<Span>> = Vec::new();
        let mut level = vec![(None, 0.0)];
        while !level.is_empty() {
            let mut row = Vec::new();
            let mut next = Vec::new();
            for (parent, mut start) in level {
                for node in tree.children(parent) {
                    let total = tree.total[node as usize];
                    // The ones after it have even fewer.
                    if total < least {
                        break;
                    }
                    let end = start + total;
                    if start >= range.end {
                        break;
                    }
                    if end > range.start {
                        row.push(Span { start, end, node });
                        next.push((Some(node), start));
                    }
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

    /// The boxes of a row that are in the middle of each of `width` columns of
    /// `range`, as their columns and index. The narrow ones are thus a sample
    /// of them all.
    pub fn columns(
        &self,
        row: usize,
        range: &Range<f64>,
        width: usize,
    ) -> Vec<(Range<usize>, usize)> {
        let Some(spans) = self.rows.get(row) else { return Vec::new() };
        let size = (range.end - range.start) / width as f64;
        let mut columns: Vec<(Range<usize>, usize)> = Vec::new();
        let mut i = spans.partition_point(|s| s.end <= range.start);
        let mut column = 0;
        while column < width {
            let middle = range.start + (column as f64 + 0.5) * size;
            i = skip(spans, i, middle);
            let Some(span) = spans.get(i) else { break };
            if span.start > middle {
                // Nothing is here, nor until it starts.
                let next = ((span.start - range.start) / size - 0.5).ceil();
                column = (next as usize).max(column + 1);
                continue;
            }
            let end = ((span.end - range.start) / size - 0.5).ceil() as usize;
            let end = end.clamp(column + 1, width);
            columns.push((column..end, i));
            column = end;
        }
        columns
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

/// How much of each of `bins` equal parts of `range` a thread was running,
/// from 0 to 1. That is the CPU time it used, if known, or else the time that
/// it has a stack.
pub fn activity(profile: &Profile, thread: &Thread, range: &Range<f64>, bins: usize) -> Vec<f32> {
    activity_layers(profile, thread, range, bins, 1, |_| 0).remove(0)
}

/// The activity of a thread, split in `layers`: `layer` has the one of each
/// sample. Together they are at most 1.
pub fn activity_layers(
    profile: &Profile,
    thread: &Thread,
    range: &Range<f64>,
    bins: usize,
    layers: usize,
    layer: impl Fn(usize) -> usize,
) -> Vec<Vec<f32>> {
    let mut busy = vec![Vec::new(); layers];
    if thread.is_timed() {
        for i in thread.samples_in(Some(range)) {
            let span = thread.span(i, profile.range.start);
            let share = match thread.cpu.get(i).copied().flatten() {
                Some(cpu) => (cpu / (span.end - span.start)).clamp(0.0, 1.0),
                None => thread.stacks[i].is_some() as u8 as f64,
            };
            if share > 0.0 {
                let busy = &mut busy[layer(i)];
                busy.resize(bins, 0f64);
                spread(busy, range, &span, share);
            }
        }
    }
    for layer in &mut busy {
        layer.resize(bins, 0.0);
    }
    for bin in 0..bins {
        let total: f64 = busy.iter().map(|layer| layer[bin]).sum();
        if total > 1.0 {
            busy.iter_mut().for_each(|layer| layer[bin] /= total);
        }
    }
    busy.into_iter().map(|layer| layer.into_iter().map(|b| b as f32).collect()).collect()
}

/// How much of each of `bins` equal parts of `range` was spent in garbage
/// collections that stopped every thread, from 0 to 1.
pub fn pauses(profile: &Profile, range: &Range<f64>, bins: usize) -> Vec<f32> {
    let mut paused = vec![0f64; bins];
    for marker in profile.markers.iter().filter(|m| m.kind == MarkerKind::Gc) {
        let span = marker.start..marker.end.unwrap_or(profile.range.end);
        if span.start < range.end && span.end > range.start {
            spread(&mut paused, range, &span, 1.0);
        }
    }
    paused.into_iter().map(|p| p.min(1.0) as f32).collect()
}

/// Add `share` to the `bins` of `range`, for as much of each as `span` takes.
fn spread(bins: &mut [f64], range: &Range<f64>, span: &Range<f64>, share: f64) {
    let size = (range.end - range.start) / bins.len() as f64;
    let start = (span.start.max(range.start) - range.start) / size;
    let end = (span.end.min(range.end) - range.start) / size;
    let mut bin = start as usize;
    while bin < bins.len() && (bin as f64) < end {
        bins[bin] += share * (end.min(bin as f64 + 1.0) - start.max(bin as f64));
        bin += 1;
    }
}
