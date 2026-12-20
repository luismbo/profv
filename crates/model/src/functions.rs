//! The functions that have samples, with their weights, in a list.

use crate::FuncId;
use crate::cursor::Cursor;
use crate::state::State;
use crate::stats::{self, FuncStats};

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
        // In comparisons, by how much they changed.
        let (own, total) = (|row: &FuncStats| row.own.abs(), |row: &FuncStats| row.total.abs());
        match self.sort {
            Sort::Own => self
                .rows
                .sort_by(|a, b| own(b).total_cmp(&own(a)).then(total(b).total_cmp(&total(a)))),
            Sort::Total => self
                .rows
                .sort_by(|a, b| total(b).total_cmp(&total(a)).then(own(b).total_cmp(&own(a)))),
            Sort::Name => self.rows.sort_by_key(|row| state.label(row.func).to_lowercase()),
        }
    }

    pub fn cycle_sort(&mut self, state: &State) {
        let sort = match self.sort {
            Sort::Own => Sort::Total,
            Sort::Total => Sort::Name,
            Sort::Name => Sort::Own,
        };
        self.set_sort(state, sort);
    }

    pub fn set_sort(&mut self, state: &State, sort: Sort) {
        self.sort = sort;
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
