//! The timeline: a strip above the view with how busy each thread was, where
//! one chooses what time to show.

use model::layout::{activity, pauses};
use model::state::State;
use model::{NodeId, Profile};
use ratatui::layout::Rect;
use std::ops::Range;

/// How the time from `anchor` to the cursor came to be selected.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Extending {
    /// With a mark: any movement extends it.
    Mark,
    /// With shifted arrows, until another movement.
    Shift,
    Mouse,
}

/// How busy threads were in each column.
pub struct Usage {
    range: Range<f64>,
    pub threads: Vec<Vec<f32>>,
    /// The share of time that collecting garbage stopped them all.
    pub pauses: Vec<f32>,
}

#[derive(Default)]
pub struct Timeline {
    pub open: bool,
    pub focused: bool,
    /// The ranges zoomed into, each inside the one before.
    zooms: Vec<Range<f64>>,
    pub selection: Option<Range<f64>>,
    /// The threads, busiest first.
    pub order: Vec<usize>,
    /// The cursor, as an index into `order` and a column.
    pub row: usize,
    pub column: usize,
    /// Whether the view shows what was running at the cursor.
    pub spot: bool,
    anchor: Option<(usize, Extending)>,
    pub top: usize,
    usage: Option<Usage>,
    /// Where the names of threads and their usage were drawn.
    pub names: Rect,
    pub plot: Rect,
    columns: usize,
}

impl Timeline {
    pub fn new(state: &State) -> Self {
        let threads = &state.profile.threads;
        let totals: Vec<f64> = threads.iter().map(|t| t.total()).collect();
        let mut order: Vec<_> = (0..threads.len()).collect();
        order.sort_by(|&a, &b| totals[b].total_cmp(&totals[a]));
        let selection = state.selection().range.clone();
        Timeline {
            open: state.profile.is_timed(),
            order,
            selection,
            columns: 80,
            ..Timeline::default()
        }
    }

    /// The time that it shows.
    pub fn range(&self, profile: &Profile) -> Range<f64> {
        self.zooms.last().unwrap_or(&profile.range).clone()
    }

    /// The time that the views show, or `None` for all of it.
    pub fn shown(&self) -> Option<Range<f64>> {
        self.selection.as_ref().or(self.zooms.last()).cloned()
    }

    pub fn thread(&self) -> usize {
        self.order[self.row]
    }

    pub fn set_columns(&mut self, columns: usize) {
        if self.columns != columns.max(1) {
            // Keep the cursor at the same time.
            self.column = self.column * columns.max(1) / self.columns;
            self.columns = columns.max(1);
            self.anchor = None;
            self.usage = None;
        }
    }

    pub fn usage(&mut self, profile: &Profile) -> &Usage {
        let range = self.range(profile);
        if self.usage.as_ref().is_some_and(|usage| usage.range != range) {
            self.usage = None;
        }
        self.usage.get_or_insert_with(|| Usage {
            threads: self
                .order
                .iter()
                .map(|&i| activity(profile, &profile.threads[i], &range, self.columns))
                .collect(),
            pauses: pauses(profile, &range, self.columns),
            range,
        })
    }

    /// The times from the start of column `first` to the end of `last`.
    fn times(&self, profile: &Profile, first: usize, last: usize) -> Range<f64> {
        let range = self.range(profile);
        let size = (range.end - range.start) / self.columns as f64;
        let end = if last + 1 == self.columns {
            range.end
        } else {
            range.start + size * (last + 1) as f64
        };
        range.start + size * first as f64..end
    }

    /// The time at the cursor.
    pub fn time(&self, profile: &Profile) -> f64 {
        let times = self.times(profile, self.column, self.column);
        (times.start + times.end) / 2.0
    }

    /// The columns that are selected, at least in part.
    pub fn selected_columns(&self, profile: &Profile) -> Range<usize> {
        let Some(selection) = &self.selection else { return 0..0 };
        let range = self.range(profile);
        let scale = self.columns as f64 / (range.end - range.start);
        // The limits of columns can be off by a rounding error.
        let start = ((selection.start - range.start) * scale + 1e-6).max(0.0) as usize;
        let end = ((selection.end - range.start) * scale - 1e-6).ceil().max(0.0) as usize;
        start.min(self.columns)..end.min(self.columns)
    }

    fn select_from_anchor(&mut self, profile: &Profile) {
        if let Some((anchor, _)) = self.anchor {
            let (first, last) = (anchor.min(self.column), anchor.max(self.column));
            self.selection = Some(self.times(profile, first, last));
        }
    }

    fn set_column(&mut self, by: isize) {
        self.column = self.column.saturating_add_signed(by).min(self.columns - 1);
    }

    /// Move the cursor `by` columns.
    pub fn go(&mut self, profile: &Profile, by: isize) {
        self.set_column(by);
        self.spot = true;
        match self.anchor {
            Some((_, Extending::Mark)) => self.select_from_anchor(profile),
            _ => self.anchor = None,
        }
    }

    pub fn go_to_row(&mut self, by: isize) {
        self.row = self.row.saturating_add_signed(by).min(self.order.len().saturating_sub(1));
        self.spot = true;
    }

    /// Move the cursor `by` columns, selecting the time in between.
    pub fn extend(&mut self, profile: &Profile, by: isize) {
        if !matches!(self.anchor, Some((_, Extending::Shift))) {
            self.anchor = Some((self.column, Extending::Shift));
        }
        // The view keeps its place, to show what is selected.
        self.spot = false;
        self.set_column(by);
        self.select_from_anchor(profile);
    }

    /// Start selecting at the cursor, or stop, and return whether it started.
    pub fn toggle_mark(&mut self) -> bool {
        self.anchor = match self.anchor {
            Some((_, Extending::Mark)) => None,
            _ => Some((self.column, Extending::Mark)),
        };
        self.anchor.is_some()
    }

    pub fn press(&mut self, row: usize, column: usize) {
        self.row = row.min(self.order.len().saturating_sub(1));
        self.column = column.min(self.columns - 1);
        self.spot = true;
        self.anchor = Some((self.column, Extending::Mouse));
    }

    /// The mouse went to the column of the screen `x`, with its button pressed.
    /// Return whether it was pressed in the timeline.
    pub fn drag(&mut self, profile: &Profile, x: u16) -> bool {
        let pressed = matches!(self.anchor, Some((_, Extending::Mouse)));
        if pressed {
            self.column = (x.saturating_sub(self.plot.x) as usize).min(self.columns - 1);
            self.spot = false;
            self.select_from_anchor(profile);
        }
        pressed
    }

    pub fn release(&mut self) {
        if matches!(self.anchor, Some((_, Extending::Mouse))) {
            self.anchor = None;
        }
    }

    /// Show only the selected time, and return whether there is one.
    pub fn zoom(&mut self, profile: &Profile) -> bool {
        let Some(selection) = self.selection.take() else { return false };
        let middle = (selection.start + selection.end) / 2.0;
        let time = self.time(profile);
        self.anchor = None;
        self.spot = false;
        // The cursor stays where it was, if that can still be seen.
        let time = if selection.contains(&time) { time } else { middle };
        self.column = ((time - selection.start) / (selection.end - selection.start)
            * self.columns as f64) as usize;
        self.zooms.push(selection);
        true
    }

    /// Show `range` in every view, and the rest only here.
    pub fn select(&mut self, range: Range<f64>) {
        self.anchor = None;
        self.spot = false;
        self.selection = Some(range);
    }

    /// Show only the part of `range` that is here, and return whether that is
    /// less than what is shown now.
    pub fn zoom_into(&mut self, profile: &Profile, range: &Range<f64>) -> bool {
        let shown = self.range(profile);
        let range = range.start.max(shown.start)..range.end.min(shown.end);
        if range.is_empty() || range == shown {
            return false;
        }
        self.select(range);
        self.zoom(profile)
    }

    /// Undo the selection, or else the last zoom, and return whether there was
    /// one.
    pub fn back(&mut self) -> bool {
        self.anchor = None;
        self.selection.take().is_some() || self.zooms.pop().is_some()
    }

    pub fn cancel(&mut self) {
        self.anchor = None;
        self.selection = None;
        self.spot = false;
    }

    /// The call node that was running at the cursor, if the view has it.
    pub fn node(&self, state: &State) -> Option<NodeId> {
        let thread = &state.profile.threads[self.thread()];
        let i = thread.sample_at(self.time(&state.profile))?;
        state.view.node(thread.stacks[i])
    }
}

/// Labels for times in `range`, over `columns` columns, with where each goes.
pub fn ticks(range: &Range<f64>, columns: usize) -> Vec<(usize, String)> {
    let length = range.end - range.start;
    if length <= 0.0 || columns == 0 {
        return Vec::new();
    }
    // The least of 1, 2, 5, 10, 20... with room for its labels.
    let least = length / columns as f64 * 12.0;
    let power = 10f64.powf(least.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].map(|n| n * power).into_iter().find(|s| *s >= least);
    let step = step.unwrap_or(10.0 * power);
    let (scale, unit) = match range.end {
        end if end >= 1000.0 => (1000.0, "s"),
        end if end >= 1.0 => (1.0, "ms"),
        _ => (1e-3, "µs"),
    };
    let digits = (-(step / scale * 1.000001).log10().floor()).max(0.0) as usize;
    let first = (range.start / step - 1e-9).ceil() as i64;
    (first..)
        .map(|i| i as f64 * step)
        .map(|time| (((time - range.start) / length * columns as f64) as usize, time))
        .take_while(|(column, _)| *column < columns)
        .map(|(column, time)| (column, format!("{:.digits$} {unit}", time / scale)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_round() {
        let labels = |range, columns| -> Vec<_> {
            ticks(&range, columns).into_iter().map(|(x, text)| format!("{x} {text}")).collect()
        };
        assert_eq!(
            labels(0.0..100.0, 60),
            ["0 0 ms", "12 20 ms", "24 40 ms", "36 60 ms", "48 80 ms"]
        );
        assert_eq!(labels(900.0..2081.0, 40), ["3 1.0 s", "20 1.5 s", "37 2.0 s"]);
        assert_eq!(labels(0.0..0.05, 24), ["0 0 µs", "24 50 µs"][..1]);
        assert!(labels(0.0..0.0, 10).is_empty());
    }
}
