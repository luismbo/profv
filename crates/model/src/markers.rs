//! Markers, such as garbage collections, in a chart and in a table.

use crate::cursor::Cursor;
use crate::state::State;
use crate::view::matches;
use crate::{Marker, MarkerKind, Profile};
use std::collections::HashMap;
use std::ops::Range;

/// More lanes than this for a name would hide the others.
const MAX_LANES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sort {
    Start,
    Duration,
    Name,
}

/// Markers that don't overlap, as indices into those of the profile.
pub struct Lane {
    /// Empty for the second and later lanes of a name.
    pub title: String,
    pub markers: Vec<usize>,
}

pub struct Markers {
    /// Those shown, as indices into those of the profile.
    pub rows: Vec<usize>,
    pub lanes: Vec<Lane>,
    pub sort: Sort,
    pub cursor: Cursor,
    /// The first lane on the screen.
    pub top: usize,
    /// The one that was selected, if it is now left out.
    lost: Option<usize>,
}

pub fn times(profile: &Profile, marker: &Marker) -> Range<f64> {
    marker.start..marker.end.unwrap_or(profile.range.end).max(marker.start)
}

/// The markers that `state` shows, in order of time.
fn shown(state: &State, search: Option<&str>) -> Vec<usize> {
    let profile = &state.profile;
    let selection = state.selection();
    let is_shown = |marker: &Marker| {
        let times = times(profile, marker);
        marker.thread.is_none_or(|thread| selection.threads.contains(&thread))
            && selection.range.as_ref().is_none_or(|r| times.start < r.end && times.end >= r.start)
            && search.is_none_or(|search| {
                matches(search, &marker.name)
                    || marker.details.as_ref().is_some_and(|details| matches(search, details))
            })
    };
    (0..profile.markers.len()).filter(|&i| is_shown(&profile.markers[i])).collect()
}

/// Put `markers`, in order of time, in lanes where they don't overlap. If
/// `by_name`, those of each name have their own, with those of each kind
/// together: first collections of garbage, then traces, then the others.
pub fn lanes(profile: &Profile, markers: &[usize], by_name: bool) -> Vec<Lane> {
    let mut groups: Vec<Vec<(f64, Lane)>> = Vec::new();
    let mut kinds: Vec<MarkerKind> = Vec::new();
    let mut of_name: HashMap<&str, usize> = HashMap::new();
    for &i in markers {
        let marker = &profile.markers[i];
        let name = if by_name { marker.name.as_str() } else { "" };
        let group = *of_name.entry(name).or_insert_with(|| {
            groups.push(Vec::new());
            kinds.push(marker.kind);
            groups.len() - 1
        });
        let group = &mut groups[group];
        let times = times(profile, marker);
        match group.iter().position(|(end, _)| *end <= times.start) {
            Some(free) => {
                group[free].0 = times.end;
                group[free].1.markers.push(i);
            }
            None if group.len() < MAX_LANES => {
                let title = if group.is_empty() { name.to_owned() } else { String::new() };
                group.push((times.end, Lane { title, markers: vec![i] }));
            }
            // They are in the table.
            None => {}
        }
    }
    let mut groups: Vec<_> = kinds.into_iter().zip(groups).collect();
    if by_name {
        groups.sort_by_key(|(kind, _)| kind_order(*kind));
    }
    groups.into_iter().flat_map(|(_, group)| group).map(|(_, lane)| lane).collect()
}

/// Where markers of `kind` go among others.
pub fn kind_order(kind: MarkerKind) -> usize {
    match kind {
        MarkerKind::Gc => 0,
        MarkerKind::Trace => 1,
        MarkerKind::Network => 2,
        MarkerKind::Ipc => 3,
        MarkerKind::User => 4,
    }
}

/// The lanes of markers of `thread`, or of all threads, that `state` shows, to
/// go above its stacks.
pub fn lanes_of_thread(state: &State, thread: usize) -> Vec<Lane> {
    let mut markers = shown(state, None);
    markers.retain(|&i| state.profile.markers[i].thread.is_none_or(|t| t == thread));
    lanes(&state.profile, &markers, false)
}

/// The columns of each marker of `lane` when `width` columns show `range`.
/// Those that others leave without any are left out, but never `selected`.
pub fn cells(
    profile: &Profile,
    lane: &Lane,
    range: &Range<f64>,
    width: usize,
    selected: Option<usize>,
) -> Vec<(Range<usize>, usize)> {
    let scale = width as f64 / (range.end - range.start);
    let column = |time: f64| ((time - range.start) * scale).clamp(0.0, width as f64);
    let mut cells: Vec<(Range<usize>, usize)> = Vec::new();
    for &i in &lane.markers {
        let times = times(profile, &profile.markers[i]);
        if times.start >= range.end || times.end < range.start {
            continue;
        }
        let start = (column(times.start) as usize).min(width - 1);
        let end = (column(times.end).round() as usize).max(start + 1);
        let taken = cells.last().map_or(0, |(columns, _)| columns.end);
        if selected == Some(i) && start < taken {
            // Take them from the ones before.
            while cells.last().is_some_and(|(columns, _)| columns.start >= start) {
                cells.pop();
            }
            if let Some((columns, _)) = cells.last_mut() {
                columns.end = columns.end.min(start);
            }
            cells.push((start..end, i));
        } else if start.max(taken) < end {
            cells.push((start.max(taken)..end, i));
        }
    }
    cells
}

impl Markers {
    pub fn new(state: &State) -> Self {
        let mut markers = Markers {
            rows: Vec::new(),
            lanes: Vec::new(),
            sort: Sort::Start,
            cursor: Cursor::default(),
            top: 0,
            lost: None,
        };
        markers.update(state, None);
        markers
    }

    /// Show the markers that `state` and `search` leave.
    pub fn update(&mut self, state: &State, search: Option<&str>) {
        let selected = self.lost.or(self.selected());
        self.rows = shown(state, search);
        self.lanes = lanes(&state.profile, &self.rows, true);
        self.sort_rows(&state.profile);
        let found = selected.filter(|&i| self.select(i));
        self.lost = selected.filter(|_| found.is_none());
        self.cursor.selected = self.cursor.selected.min(self.rows.len().saturating_sub(1));
    }

    /// Forget the one selected before, as the user chose another.
    pub fn settle(&mut self) {
        self.lost = None;
    }

    fn sort_rows(&mut self, profile: &Profile) {
        let markers = &profile.markers;
        let length = |i: usize| {
            let times = times(profile, &markers[i]);
            times.end - times.start
        };
        // Those of the profile are in order of time.
        self.rows.sort_unstable();
        match self.sort {
            Sort::Start => {}
            Sort::Duration => self.rows.sort_by(|&a, &b| length(b).total_cmp(&length(a))),
            Sort::Name => self.rows.sort_by(|&a, &b| markers[a].name.cmp(&markers[b].name)),
        }
    }

    pub fn cycle_sort(&mut self, profile: &Profile) {
        let sort = match self.sort {
            Sort::Start => Sort::Duration,
            Sort::Duration => Sort::Name,
            Sort::Name => Sort::Start,
        };
        self.set_sort(profile, sort);
    }

    pub fn set_sort(&mut self, profile: &Profile, sort: Sort) {
        self.sort = sort;
        let selected = self.selected();
        self.sort_rows(profile);
        selected.map(|i| self.select(i));
    }

    pub fn selected(&self) -> Option<usize> {
        self.rows.get(self.cursor.selected).copied()
    }

    pub fn select(&mut self, marker: usize) -> bool {
        let index = self.rows.iter().position(|&i| i == marker);
        self.cursor.selected = index.unwrap_or(self.cursor.selected);
        index.is_some()
    }

    /// The lane of the selected marker, and its index there.
    pub fn place(&self) -> Option<(usize, usize)> {
        let selected = self.selected()?;
        self.lanes.iter().enumerate().find_map(|(lane, Lane { markers, .. })| {
            Some((lane, markers.iter().position(|&i| i == selected)?))
        })
    }

    /// Go `by` lanes down, to the marker nearest in time.
    pub fn go_to_lane(&mut self, profile: &Profile, by: isize) {
        let (Some((lane, _)), Some(selected)) = (self.place(), self.selected()) else { return };
        let lane = lane.saturating_add_signed(by).min(self.lanes.len() - 1);
        let start = profile.markers[selected].start;
        let distance = |&&i: &&usize| (profile.markers[i].start - start).abs();
        let markers = self.lanes[lane].markers.iter();
        if let Some(&nearest) = markers.min_by(|a, b| distance(a).total_cmp(&distance(b))) {
            self.select(nearest);
        }
    }

    pub fn go_aside(&mut self, forward: bool) {
        let Some((lane, i)) = self.place() else { return };
        let next = if forward { Some(i + 1) } else { i.checked_sub(1) };
        if let Some(&marker) = next.and_then(|i| self.lanes[lane].markers.get(i)) {
            self.select(marker);
        }
    }

    pub fn scroll(&mut self, height: usize) {
        let selected = self.place().map_or(0, |(lane, _)| lane);
        let mut cursor = Cursor { selected, top: self.top };
        cursor.scroll(self.lanes.len(), height);
        self.top = cursor.top;
    }
}

/// A moment in loading a page, as Firefox marks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageEvent {
    FirstContentfulPaint,
    DomContentLoaded,
    Load,
}

impl PageEvent {
    pub fn name(self) -> &'static str {
        match self {
            PageEvent::FirstContentfulPaint => "First contentful paint",
            PageEvent::DomContentLoaded => "DOMContentLoaded",
            PageEvent::Load => "Load",
        }
    }
}

/// When pages loaded in `threads`, in order of time, if those threads made
/// requests over the network.
pub fn page_events(profile: &Profile, threads: &[usize]) -> Vec<(f64, PageEvent)> {
    let ours = |marker: &Marker| marker.thread.is_some_and(|thread| threads.contains(&thread));
    if !profile.markers.iter().any(|m| m.kind == MarkerKind::Network && ours(m)) {
        return Vec::new();
    }
    let mut events = Vec::new();
    for marker in profile.markers.iter().filter(|m| m.kind == MarkerKind::User && ours(m)) {
        // Firefox marks how long it took for the first, and the time of the
        // event handlers for the others.
        let event = match marker.name.as_str() {
            "FirstContentfulPaint" => PageEvent::FirstContentfulPaint,
            "DOMContentLoaded" => PageEvent::DomContentLoaded,
            "Load" => PageEvent::Load,
            _ => continue,
        };
        let time = match event {
            PageEvent::FirstContentfulPaint => marker.end.unwrap_or(marker.start),
            _ => marker.start,
        };
        events.push((time, event));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    events
}

/// What to call `marker`: its name and details, or if only one is needed, the
/// details, as its name is nearby.
pub fn text(marker: &Marker, with_name: bool) -> String {
    match &marker.details {
        Some(details) if with_name => format!("{}: {details}", marker.name),
        Some(details) => details.clone(),
        None => marker.name.clone(),
    }
}
