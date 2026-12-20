//! What the keys do.

use crate::flame::{FlameGraph, Position};
use crate::keys::typed;
use crate::tables::{Callers, Choose, Cursor, FunctionList, Picker};
use crate::timeline::Timeline;
use crate::tree::{Snapshot, TreeView};
use model::FuncId;
use model::commands::{self, Command, Group, MAIN_MENU, Place, TRANSFORM_MENU};
use model::state::{Selection, State};
use model::text::count_text;
use model::view::{Transform, matches};
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ask {
    Filter,
    Search,
}

/// What takes the keys instead of the view, at the bottom of the screen.
pub enum Panel {
    Menu { title: String, groups: &'static [Group] },
    Prompt { ask: Ask, text: String },
    Picker(Picker),
}

/// What the views showed, to go back to it.
#[derive(Clone)]
struct Shown {
    tree: Snapshot,
    flame: Position,
}

pub struct App {
    pub state: State,
    pub place: Place,
    pub tree: TreeView,
    pub flame: FlameGraph,
    pub functions: FunctionList,
    pub callers: Option<Callers>,
    /// The view to go back to from the callers.
    before_callers: Place,
    pub timeline: Timeline,
    /// What the views showed before the timeline's selection began to change,
    /// so that places without samples in some of it are not lost.
    before_selection: Option<Shown>,
    pub panel: Option<Panel>,
    pub search: Option<String>,
    /// Whether each function matches the search.
    pub matching: Vec<bool>,
    pub message: String,
    /// What there was before each transform, if it was shown.
    history: Vec<Option<Shown>>,
    /// Where the rows of the view were drawn.
    pub body: Rect,
    pub quit: bool,
}

impl App {
    pub fn new(state: State) -> Self {
        let history = vec![None; state.transforms().len()];
        let message = match &state.profile.warnings[..] {
            [] => "Press ? for a menu of commands".to_owned(),
            warnings => format!("Warning: {}", warnings.join("; ")),
        };
        App {
            tree: TreeView::new(&state, false),
            flame: FlameGraph::new(),
            functions: FunctionList::new(&state, None),
            place: Place::CallTree,
            callers: None,
            before_callers: Place::CallTree,
            timeline: Timeline::new(&state),
            before_selection: None,
            panel: None,
            search: None,
            matching: Vec::new(),
            message,
            history,
            body: Rect::default(),
            quit: false,
            state,
        }
    }

    /// Where the keys go.
    pub fn focus(&self) -> Place {
        if self.timeline.focused { Place::Timeline } else { self.place }
    }

    /// The function that commands apply to.
    pub fn selected(&self) -> Option<FuncId> {
        match self.place {
            Place::FunctionList => self.functions.selected(),
            Place::FlameGraph => self.flame.selected.map(|node| self.state.view.func(node)),
            Place::Callers => self.callers.as_ref()?.selected(),
            _ => self.tree.selected().map(|row| row.func),
        }
    }

    /// The cursor of the view, and how many rows it has. The flame graph has
    /// its own.
    pub fn cursor(&mut self) -> (&mut Cursor, usize) {
        match (self.place, &mut self.callers) {
            (Place::FunctionList, _) => (&mut self.functions.cursor, self.functions.rows.len()),
            (Place::Callers, Some(callers)) => (&mut callers.cursor, callers.rows.len()),
            _ => (&mut self.tree.cursor, self.tree.rows.len()),
        }
    }

    pub fn key(&mut self, key: &str) {
        self.message.clear();
        match self.panel.take() {
            None => {
                let command = commands::find(MAIN_MENU, self.focus(), key)
                    .or_else(|| commands::find(TRANSFORM_MENU, self.focus(), key));
                match command {
                    Some(command) => self.run(command),
                    None if matches!(key, "ESC" | "C-g") => {
                        if self.timeline.focused {
                            self.timeline.cancel();
                        }
                    }
                    None if key == "C-c" => self.quit = true,
                    None => self.message = format!("{key} does nothing here: ? shows the keys"),
                }
            }
            Some(_) if matches!(key, "ESC" | "C-g" | "C-c") => {}
            Some(Panel::Menu { title, groups }) => {
                match commands::find(groups, self.focus(), key) {
                    Some(command) => self.run(command),
                    None if key == "q" => {}
                    None => {
                        self.message = format!("{key} is not in this menu: ESC closes it");
                        self.panel = Some(Panel::Menu { title, groups });
                    }
                }
            }
            Some(Panel::Prompt { ask, mut text }) => {
                if key == "RET" {
                    return self.answer(ask, text.trim());
                }
                edit(&mut text, key);
                self.panel = Some(Panel::Prompt { ask, text });
            }
            Some(Panel::Picker(mut picker)) => {
                let shown = picker.shown();
                let count = shown.len();
                match key {
                    "RET" => match shown.get(picker.cursor.selected).map(|(index, _)| *index) {
                        Some(index) => return self.chosen(picker.choose, index),
                        None => self.message = "Nothing matches".into(),
                    },
                    "<down>" | "C-n" | "TAB" => picker.cursor.go(1, count),
                    "<up>" | "C-p" | "S-TAB" => picker.cursor.go(-1, count),
                    _ => {
                        if edit(&mut picker.typed, key) {
                            picker.cursor = Cursor::default();
                        }
                    }
                }
                self.panel = Some(Panel::Picker(picker));
            }
        }
    }

    pub fn mouse(&mut self, event: MouseEvent) {
        if self.panel.is_some() {
            return;
        }
        let timeline = &mut self.timeline;
        let point = (event.column, event.row).into();
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) if timeline.plot.contains(point) => {
                let row = timeline.top + (event.row - timeline.plot.y) as usize;
                timeline.focused = true;
                timeline.press(row, (event.column - timeline.plot.x) as usize);
                self.follow();
            }
            MouseEventKind::Down(MouseButton::Left) if timeline.names.contains(point) => {
                let row = timeline.top + (event.row - timeline.names.y) as usize;
                timeline.row = row.min(timeline.order.len() - 1);
                self.show_thread();
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                timeline.drag(&self.state.profile, event.column);
            }
            MouseEventKind::Up(MouseButton::Left) => timeline.release(),
            MouseEventKind::ScrollDown => self.go(3),
            MouseEventKind::ScrollUp => self.go(-3),
            MouseEventKind::Down(MouseButton::Left)
                if self.body.contains((event.column, event.row).into()) =>
            {
                self.timeline.focused = false;
                self.before_selection = None;
                let line = (event.row - self.body.y) as usize;
                if self.place == Place::FlameGraph {
                    let depth = self.flame.depth_of_line(line, self.body.height as usize);
                    let node = self.flame.at(depth, (event.column - self.body.x) as usize);
                    if node.is_some() && node == self.flame.selected {
                        self.key("RET");
                    } else if node.is_some() {
                        self.flame.selected = node;
                    }
                    return;
                }
                let (cursor, count) = self.cursor();
                let row = cursor.top + line;
                if row >= count {
                    return;
                }
                // A second click does what RET does.
                if cursor.selected == row {
                    self.key("RET");
                } else {
                    cursor.selected = row;
                }
            }
            _ => {}
        }
    }

    fn go(&mut self, by: isize) {
        if self.timeline.focused {
            self.timeline.go_to_row(by);
            return self.follow();
        }
        if self.place == Place::FlameGraph {
            let deeper = (by > 0) != self.flame.flipped;
            for _ in 0..by.unsigned_abs() {
                if !self.flame.go_deeper(&self.state, deeper) {
                    break;
                }
            }
            return;
        }
        let (cursor, count) = self.cursor();
        cursor.go(by, count);
    }

    fn run(&mut self, command: Command) {
        if matches!(
            command,
            Command::CallTree | Command::FlameGraph | Command::FunctionList | Command::Callers
        ) {
            self.timeline.focused = false;
        }
        if !self.timeline.focused {
            // What is selected from now on is what the user wants.
            self.apply_selection();
            self.before_selection = None;
        }
        let page = (self.body.height as isize - 1).max(1);
        match command {
            Command::CallTree => {
                if self.place == Place::FlameGraph {
                    self.select_flame_in_tree();
                }
                self.place = Place::CallTree;
            }
            Command::FlameGraph => self.show_flame_graph(),
            Command::FunctionList => {
                let func = self.selected();
                self.place = Place::FunctionList;
                if func.is_some() {
                    self.functions.select(func);
                }
            }
            Command::Callers if self.place == Place::Callers => self.leave_callers(),
            Command::Callers | Command::ShowSelected => self.show_callers(),
            Command::Back => {
                let callers = self.callers.take();
                let Some((func, history)) =
                    callers.and_then(|mut c| Some((c.history.pop()?, c.history)))
                else {
                    return self.leave_callers();
                };
                self.callers = Callers::new(&self.state, func, history);
            }
            Command::Timeline | Command::OtherView if !self.state.profile.is_timed() => {
                self.message = "This profile doesn't say when samples were taken".into();
            }
            Command::Timeline => {
                self.timeline.open = !self.timeline.open;
                self.timeline.focused = false;
                if self.timeline.open {
                    self.message = "o goes to the timeline, to choose a time".into();
                }
            }
            Command::OtherView => {
                self.timeline.focused = !self.timeline.focused;
                self.timeline.open = true;
            }
            Command::EarlierTime | Command::LaterTime => {
                let by = if command == Command::LaterTime { 1 } else { -1 };
                self.timeline.go(&self.state.profile, by);
                self.follow();
            }
            Command::ExtendEarlier | Command::ExtendLater => {
                let by = if command == Command::ExtendLater { 1 } else { -1 };
                self.timeline.extend(&self.state.profile, by);
            }
            Command::MarkTime => {
                if self.timeline.toggle_mark() {
                    self.message = "Move to select a time, and RET zooms into it".into();
                }
            }
            Command::ZoomTime => {
                if !self.timeline.zoom(&self.state.profile) {
                    self.message =
                        "Select a time first: drag the mouse, or use S-<left> and S-<right>".into();
                }
            }
            Command::UndoTime => {
                if !self.timeline.back() {
                    self.message = "The timeline shows the whole profile".into();
                }
            }
            Command::ShowThread => self.show_thread(),
            Command::Filter => self.ask(Ask::Filter, self.state.filter().map(str::to_owned)),
            Command::Search => self.ask(Ask::Search, self.search.clone()),
            Command::NextMatch | Command::PreviousMatch => {
                let forward = command == Command::NextMatch;
                if self.search.is_none() {
                    self.message = "There is no search: s starts one".into();
                    return;
                }
                let found = if self.place == Place::FlameGraph {
                    self.flame.go_to_match(&self.state, &self.matching, forward)
                } else {
                    self.tree.go_to_match(&self.matching, forward)
                };
                if !found {
                    let side = if forward { "after" } else { "before" };
                    self.message = format!("No match {side} this");
                }
            }
            Command::SelectThread => self.pick_thread(),
            Command::UndoTransform => match self.state.transforms().len() {
                0 if self.timeline.back() => {}
                0 => self.message = "There are no transforms to undo".into(),
                count => self.undo_to(count - 1),
            },
            Command::UndoSeveral => {
                let state = &self.state;
                let names = state.transforms().iter().map(|t| state.transform_text(t));
                let items: Vec<_> =
                    std::iter::once("no transforms".to_owned()).chain(names).collect();
                if items.len() == 1 {
                    self.message = "There are no transforms to undo".into();
                    return;
                }
                let last = items.len() - 2;
                let picker = Picker::new("Go back to", Choose::Transforms, items, last);
                self.panel = Some(Panel::Picker(picker));
            }
            Command::MainMenu => {
                self.panel = Some(Panel::Menu { title: "Commands".into(), groups: MAIN_MENU });
            }
            Command::TransformMenu => {
                let Some(func) = self.need_function() else { return };
                let title = format!("Transform {}", self.state.label(func));
                self.panel = Some(Panel::Menu { title, groups: TRANSFORM_MENU });
            }
            Command::FocusFunction
            | Command::FocusNode
            | Command::MergeFunction
            | Command::MergeNode
            | Command::DropFunction
            | Command::CollapseSubtree
            | Command::CollapseRecursion
            | Command::CollapseDirectRecursion
            | Command::CollapseGroup => self.transform(command),
            Command::Toggle => self.tree.toggle(&self.state),
            Command::CycleTree => self.message = self.tree.cycle(&self.state).into(),
            Command::ExpandAll => {
                if self.tree.expand_all(&self.state) {
                    self.message = "Too many nodes to expand: some are still collapsed".into();
                }
            }
            Command::ExpandOrNext => self.tree.expand_or_next(&self.state),
            Command::CollapseOrParent => self.tree.collapse_or_parent(&self.state),
            Command::Parent => self.tree.go_to_parent(),
            Command::Invert => {
                let func = self.selected();
                self.tree = TreeView::new(&self.state, !self.tree.is_inverted());
                if self.tree.is_inverted() {
                    let index = self.tree.rows.iter().position(|row| Some(row.func) == func);
                    self.tree.cursor.selected = index.unwrap_or(0);
                }
                if self.search.is_some() {
                    self.tree.show_matches(&self.state, &self.matching);
                }
            }
            Command::ZoomIn if !self.flame.zoom_in() => {
                self.message = "This is what is zoomed into: u zooms out".into();
            }
            Command::ZoomOut if !self.flame.zoom_out(&self.state) => {
                self.message = "This is the whole graph".into();
            }
            Command::ResetZoom if !self.flame.reset_zoom() => {
                self.message = "This is the whole graph".into();
            }
            Command::ZoomBack if !self.flame.go_back(false) => {
                self.message = "There is no earlier zoom".into();
            }
            Command::ZoomForward if !self.flame.go_back(true) => {
                self.message = "There is no later zoom".into();
            }
            // Done by the conditions above.
            Command::ZoomIn
            | Command::ZoomOut
            | Command::ResetZoom
            | Command::ZoomBack
            | Command::ZoomForward => {}
            Command::NextBox | Command::PreviousBox => {
                self.flame.go_aside(&self.state, command == Command::NextBox);
            }
            Command::Flip => {
                self.flame.flipped = !self.flame.flipped;
                self.flame.top = 0;
            }
            Command::Sort => self.functions.cycle_sort(&self.state),
            Command::Down => self.go(1),
            Command::Up => self.go(-1),
            Command::PageDown => self.go(page),
            Command::PageUp => self.go(-page),
            Command::First => self.go(isize::MIN),
            Command::Last => self.go(isize::MAX),
            Command::Quit if self.timeline.focused => {
                self.timeline.focused = false;
                self.timeline.open = false;
            }
            Command::Quit if self.place == Place::Callers => self.leave_callers(),
            Command::Quit => self.quit = true,
        }
    }

    /// Show the samples of the time chosen in the timeline, if it changed. This
    /// waits until they are needed, as dragging the mouse changes it often.
    pub fn apply_selection(&mut self) {
        let range = self.timeline.shown();
        if range == self.state.selection().range {
            return;
        }
        let shown = self.before_selection.take().unwrap_or_else(|| self.shown());
        let selection = Selection { range, ..self.state.selection().clone() };
        self.state.select(selection);
        self.update(&shown);
        self.before_selection = Some(shown);
    }

    /// Show in the view what was running at the timeline's cursor.
    fn follow(&mut self) {
        self.apply_selection();
        let Some(node) = self.timeline.node(&self.state) else { return };
        self.before_selection = None;
        let path = self.state.view.nodes.items(node);
        let func = self.state.view.func(node);
        match self.place {
            Place::FlameGraph => {
                let node = self.state.nearest_node(&path);
                self.flame.select(&self.state, node);
            }
            Place::FunctionList => {
                if self.functions.rows.iter().any(|row| row.func == func) {
                    self.functions.select(Some(func));
                }
            }
            Place::Callers => {}
            _ if self.tree.is_inverted() => self.tree.select_path(&self.state, &[func]),
            _ => self.tree.select_path(&self.state, &path),
        }
    }

    /// Show only the samples of the timeline's thread, or if it is so, all.
    fn show_thread(&mut self) {
        self.apply_selection();
        let thread = self.timeline.thread();
        let only = self.state.selection().threads == [thread];
        self.before_selection = None;
        self.chosen(Choose::Thread, if only { 0 } else { thread + 1 });
    }

    /// Show the flame graph, at what was selected in the view before.
    fn show_flame_graph(&mut self) {
        let node = match self.place {
            Place::FlameGraph => return,
            Place::CallTree if !self.tree.is_inverted() => {
                self.state.nearest_node(&self.tree.selected_path())
            }
            // Any call of the function will do, so keep the one selected.
            _ => {
                let current = self
                    .flame
                    .selected
                    .filter(|&node| Some(self.state.view.func(node)) == self.selected());
                current.or_else(|| self.state.main_node(self.selected()?))
            }
        };
        self.flame.select(&self.state, node);
        self.place = Place::FlameGraph;
    }

    fn select_flame_in_tree(&mut self) {
        let Some(node) = self.flame.selected else { return };
        if self.tree.is_inverted() {
            self.tree.select_path(&self.state, &[self.state.view.func(node)]);
            return;
        }
        // The one selected in the tree can be too small for the graph, which
        // then selects its caller.
        let path = self.state.view.nodes.items(node);
        if !self.tree.selected_path().starts_with(&path) {
            self.tree.select_path(&self.state, &path);
        }
    }

    fn shown(&self) -> Shown {
        Shown { tree: self.tree.snapshot(), flame: self.flame.position(&self.state) }
    }

    fn need_function(&mut self) -> Option<FuncId> {
        let func = self.selected();
        if func.is_none() {
            self.message = "There is no function here".into();
        }
        func
    }

    fn leave_callers(&mut self) {
        let func = self.callers.take().map(|callers| callers.func);
        self.place = self.before_callers;
        if self.place == Place::FunctionList {
            self.functions.select(func);
        }
    }

    fn show_callers(&mut self) {
        let Some(func) = self.need_function() else { return };
        let mut history = Vec::new();
        match self.callers.take().filter(|_| self.place == Place::Callers) {
            Some(shown) if shown.func == func => {
                self.callers = Some(shown);
                return;
            }
            Some(shown) => {
                history = shown.history;
                history.push(shown.func);
            }
            None => self.before_callers = self.place,
        }
        self.callers = Callers::new(&self.state, func, history);
        self.place = Place::Callers;
    }

    fn ask(&mut self, ask: Ask, text: Option<String>) {
        self.panel = Some(Panel::Prompt { ask, text: text.unwrap_or_default() });
    }

    fn answer(&mut self, ask: Ask, text: &str) {
        let text = (!text.is_empty()).then(|| text.to_owned());
        match ask {
            Ask::Filter => {
                let shown = self.shown();
                self.state.set_filter(text);
                self.update(&shown);
                if self.state.tree.weight == 0.0 {
                    self.message = "No samples match the filter: / changes it".into();
                }
            }
            Ask::Search => {
                self.search = text;
                self.match_search();
                self.functions.update(&self.state, self.search.as_ref().map(|_| &*self.matching));
                if self.search.is_some() {
                    let count = self.tree.show_matches(&self.state, &self.matching);
                    let selected = self.tree.selected().map(|row| row.func as usize);
                    if !selected.is_some_and(|func| self.matching[func]) {
                        let _ = self.tree.go_to_match(&self.matching, true)
                            || self.tree.go_to_match(&self.matching, false);
                    }
                    let selected = self.selected().map(|func| func as usize);
                    if self.place == Place::FlameGraph
                        && !selected.is_some_and(|func| self.matching[func])
                    {
                        let _ = self.flame.go_to_match(&self.state, &self.matching, true)
                            || self.flame.go_to_match(&self.state, &self.matching, false);
                    }
                    let functions = count_text(self.functions.rows.len(), "function");
                    let nodes = count_text(count, "call node");
                    self.message = format!("{functions} in {nodes} match");
                }
            }
        }
    }

    /// Find which functions the search matches.
    fn match_search(&mut self) {
        self.matching = match &self.search {
            Some(search) => self.state.labels.iter().map(|name| matches(search, name)).collect(),
            None => Vec::new(),
        };
    }

    fn pick_thread(&mut self) {
        let state = &self.state;
        let all = format!("all {} threads", state.profile.threads.len());
        let threads = state.profile.threads.iter();
        let names = threads.map(|t| format!("{}  {}", t.name, state.weight_text(t.total())));
        let items = std::iter::once(all).chain(names).collect();
        let selected = match state.selection().threads[..] {
            [thread] => thread + 1,
            _ => 0,
        };
        self.panel = Some(Panel::Picker(Picker::new("Thread", Choose::Thread, items, selected)));
    }

    fn chosen(&mut self, choose: Choose, index: usize) {
        match choose {
            Choose::Transforms => self.undo_to(index),
            Choose::Thread => {
                let mut selection = Selection::all(&self.state.profile);
                selection.range.clone_from(&self.state.selection().range);
                if index > 0 {
                    selection.threads = vec![index - 1];
                }
                let shown = self.shown();
                self.state.select(selection);
                self.update(&shown);
            }
        }
    }

    fn transform(&mut self, command: Command) {
        let Some(func) = self.need_function() else { return };
        let in_graph = self.place == Place::FlameGraph;
        let inverted = self.tree.is_inverted() && !in_graph;
        let shown = self.shown();
        let path = if in_graph { &shown.flame.selected } else { &self.tree.selected_path() };
        let transform = match command {
            Command::FocusNode | Command::MergeNode
                if !in_graph && self.place != Place::CallTree =>
            {
                self.message = "Only the call tree and flame graph have call nodes".into();
                return;
            }
            Command::FocusNode => Transform::FocusNode { path: path.clone(), inverted },
            Command::MergeNode if inverted => {
                self.message = "Call nodes can't be merged in an inverted tree".into();
                return;
            }
            Command::MergeNode => Transform::MergeNode(path.clone()),
            Command::FocusFunction => Transform::FocusFunction(func),
            Command::MergeFunction => Transform::MergeFunction(func),
            Command::DropFunction => Transform::DropFunction(func),
            Command::CollapseSubtree => Transform::CollapseSubtree(func),
            Command::CollapseRecursion => Transform::CollapseRecursion(func),
            Command::CollapseDirectRecursion => Transform::CollapseDirectRecursion(func),
            _ => match self.state.collapse_group(func) {
                Some(transform) => transform,
                None => {
                    let label = &self.state.profile.group_label;
                    self.message = format!("{} has no {label}", self.state.label(func));
                    return;
                }
            },
        };
        let after = Shown {
            tree: shown.tree.transformed(&self.state, &transform),
            flame: shown.flame.transformed(&self.state, &transform),
        };
        self.state.push_transform(transform);
        self.history.push(Some(shown));
        self.update(&after);
        if self.state.tree.weight == 0.0 {
            self.message = "No samples are left: DEL undoes this".into();
        }
    }

    /// Undo all transforms but the first `count`.
    fn undo_to(&mut self, count: usize) {
        if count >= self.state.transforms().len() {
            return;
        }
        let before = self.history[count].take();
        self.history.truncate(count);
        let shown = before.unwrap_or_else(|| self.shown());
        self.state.truncate_transforms(count);
        self.update(&shown);
    }

    /// Update the views after a change of the samples or stacks shown.
    fn update(&mut self, shown: &Shown) {
        self.match_search();
        self.tree.restore(&self.state, &shown.tree);
        self.flame.restore(&self.state, &shown.flame);
        self.functions.update(&self.state, self.search.as_ref().map(|_| &*self.matching));
        if let Some(callers) = self.callers.take() {
            let func = callers.func;
            self.callers = Callers::new(&self.state, func, callers.history);
            if self.callers.is_none() {
                self.leave_callers();
                self.message = format!("{} has no samples now", self.state.label(func));
            }
        }
    }
}

/// Change `text` as `key` does when typing, and return whether it did.
fn edit(text: &mut String, key: &str) -> bool {
    match key {
        "DEL" => text.pop().is_some(),
        "C-u" => !std::mem::take(text).is_empty(),
        _ => match typed(key) {
            Some(c) => {
                text.push(c);
                true
            }
            None => false,
        },
    }
}
