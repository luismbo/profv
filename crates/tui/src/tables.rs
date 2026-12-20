//! Lists: of functions, of callers and callees, and of things to choose.

use crate::sandwich::Sandwich;
use model::FuncId;
use model::state::State;
use model::stats::{self, FuncStats};
use model::view::matches;

/// The selected row of a list, and the first one on the screen.
#[derive(Debug, Default, Clone, Copy)]
pub struct Cursor {
    pub selected: usize,
    pub top: usize,
}

impl Cursor {
    pub fn go(&mut self, by: isize, count: usize) {
        self.selected = self.selected.saturating_add_signed(by).min(count.saturating_sub(1));
    }

    /// Scroll as needed to show the selected one of `count` rows in `height`.
    pub fn scroll(&mut self, count: usize, height: usize) {
        self.selected = self.selected.min(count.saturating_sub(1));
        let last = count.saturating_sub(height);
        let least = (self.selected + 1).saturating_sub(height);
        self.top = self.top.clamp(least, self.selected.max(least)).min(last);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sort {
    Own,
    Total,
    Name,
}

pub struct FunctionList {
    pub rows: Vec<FuncStats>,
    pub sort: Sort,
    pub cursor: Cursor,
}

impl FunctionList {
    pub fn new(state: &State, matching: Option<&[bool]>) -> Self {
        let mut list =
            FunctionList { rows: Vec::new(), sort: Sort::Own, cursor: Cursor::default() };
        list.update(state, matching);
        list
    }

    /// List the functions of `state`, or only those in `matching`.
    pub fn update(&mut self, state: &State, matching: Option<&[bool]>) {
        let selected = self.selected();
        self.rows = stats::functions(&state.profile, &state.view, &state.tree);
        self.rows.retain(|row| matching.is_none_or(|matching| matching[row.func as usize]));
        self.sort_rows(state);
        self.select(selected);
    }

    fn sort_rows(&mut self, state: &State) {
        match self.sort {
            Sort::Own => {
                self.rows.sort_by(|a, b| b.own.total_cmp(&a.own).then(b.total.total_cmp(&a.total)))
            }
            Sort::Total => {
                self.rows.sort_by(|a, b| b.total.total_cmp(&a.total).then(b.own.total_cmp(&a.own)))
            }
            Sort::Name => self.rows.sort_by_key(|row| state.label(row.func).to_lowercase()),
        }
    }

    pub fn cycle_sort(&mut self, state: &State) {
        self.sort = match self.sort {
            Sort::Own => Sort::Total,
            Sort::Total => Sort::Name,
            Sort::Name => Sort::Own,
        };
        let selected = self.selected();
        self.sort_rows(state);
        self.select(selected);
    }

    pub fn selected(&self) -> Option<FuncId> {
        self.rows.get(self.cursor.selected).map(|row| row.func)
    }

    /// Select `func`, if it is there, or the first one.
    pub fn select(&mut self, func: Option<FuncId>) {
        let index = self.rows.iter().position(|row| Some(row.func) == func);
        self.cursor.selected = index.unwrap_or(0);
    }
}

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
