//! Lists: of functions, of callers and callees, and of things to choose.

use crate::sandwich::Sandwich;
use formats::assembly;
use model::FuncId;
use model::cursor::Cursor;
use model::source::Listing;
use model::state::State;
use model::stats;
use model::view::matches;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relation {
    Caller,
    This,
    Callee,
}

pub struct Callers {
    pub func: FuncId,
    pub total: f64,
    /// Callers, the function and callees. `None` calls the outermost ones.
    pub rows: Vec<(Relation, Option<FuncId>, f64)>,
    pub cursor: Cursor,
    /// The functions shown before.
    pub history: Vec<FuncId>,
    /// If they are shown as flame graphs.
    pub graphs: Option<Sandwich>,
}

impl Callers {
    /// Those of `func`, as `graphs` or a list, or `None` if it has no samples.
    pub fn new(state: &State, func: FuncId, history: Vec<FuncId>, graphs: bool) -> Option<Self> {
        let found = stats::neighbors(&state.view, &state.tree, func);
        if found.total == 0.0 {
            return None;
        }
        let mut callers = found.callers;
        // The main ones next to the function.
        callers.reverse();
        let cursor = Cursor { selected: callers.len(), top: 0 };
        let mut rows: Vec<_> =
            callers.into_iter().map(|(f, weight)| (Relation::Caller, f, weight)).collect();
        rows.push((Relation::This, Some(func), found.total));
        let callees = found.callees.into_iter();
        rows.extend(callees.map(|(f, weight)| (Relation::Callee, Some(f), weight)));
        let graphs = graphs.then(|| Sandwich::new(state, func));
        Some(Callers { func, total: found.total, rows, cursor, history, graphs })
    }

    pub fn selected(&self) -> Option<FuncId> {
        if let Some(graphs) = &self.graphs {
            return graphs.selected();
        }
        self.rows.get(self.cursor.selected).and_then(|row| row.1)
    }
}

/// The source of a function, with its samples by line, or its machine
/// code, with them by instruction.
pub struct Source {
    pub listing: Listing,
    pub cursor: Cursor,
    /// Its code, once it was shown, and whether it is.
    pub assembly: Option<(assembly::Listing, Cursor)>,
    pub showing_assembly: bool,
}

/// The cursor at `selected`, with some rows above it.
fn at(selected: usize) -> Cursor {
    Cursor { selected, top: selected.saturating_sub(8) }
}

impl Source {
    /// That of `func`, at its busiest line.
    pub fn new(state: &State, func: FuncId, roots: &[PathBuf]) -> Self {
        let listing = Listing::new(state, func, roots);
        let cursor = at(listing.hottest().unwrap_or(0));
        Source { listing, cursor, assembly: None, showing_assembly: false }
    }

    /// Show the code instead of the source, or the other way round.
    pub fn toggle_assembly(&mut self, state: &State, roots: &[PathBuf]) {
        self.showing_assembly = !self.showing_assembly;
        if self.showing_assembly && self.assembly.is_none() {
            let listing = assembly::Listing::new(state, self.listing.func, roots);
            let cursor = at(listing.hottest().unwrap_or(0));
            self.assembly = Some((listing, cursor));
        }
    }

    /// The code, if it is shown.
    pub fn shown_assembly(&self) -> Option<&assembly::Listing> {
        self.assembly.as_ref().filter(|_| self.showing_assembly).map(|(listing, _)| listing)
    }

    /// The cursor of what is shown, and how many rows it has.
    pub fn cursor(&mut self) -> (&mut Cursor, usize) {
        match &mut self.assembly {
            Some((listing, cursor)) if self.showing_assembly => (cursor, listing.rows.len()),
            _ => (&mut self.cursor, self.listing.rows.len()),
        }
    }

    /// The line of source of the selected row, if it is in the function's
    /// file.
    pub fn selected_line(&self) -> Option<u32> {
        match &self.assembly {
            Some((listing, cursor)) if self.showing_assembly => {
                let row = listing.rows.get(cursor.selected)?;
                row.source.as_deref()?.parse().ok()
            }
            _ => self.listing.rows.get(self.cursor.selected)?.line,
        }
    }

    /// The same, after a change of the samples shown.
    pub fn update(&mut self, state: &State, roots: &[PathBuf]) {
        self.listing = Listing::new(state, self.listing.func, roots);
        if let Some((listing, _)) = &mut self.assembly {
            *listing = assembly::Listing::new(state, listing.func, roots);
        }
    }
}

/// What choosing something does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choose {
    Thread,
    /// How many transforms to keep.
    Transforms,
}

/// Things to choose from, narrowed by typing part of their name.
pub struct Picker {
    pub title: &'static str,
    pub choose: Choose,
    items: Vec<String>,
    pub typed: String,
    pub cursor: Cursor,
}

impl Picker {
    pub fn new(title: &'static str, choose: Choose, items: Vec<String>, selected: usize) -> Self {
        let cursor = Cursor { selected, top: 0 };
        Picker { title, choose, items, typed: String::new(), cursor }
    }

    /// The items that match what was typed, with their indices.
    pub fn shown(&self) -> Vec<(usize, &str)> {
        let items = self.items.iter().map(String::as_str).enumerate();
        items.filter(|(_, item)| self.typed.is_empty() || matches(&self.typed, item)).collect()
    }
}
