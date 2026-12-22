//! What the keys do.

use crate::keys::typed;
use crate::sandwich::Sandwich;
use crate::system::Request;
use crate::tables::{Callers, Choose, Picker, Source};
use crate::timeline::Timeline;
use model::commands::{self, Command, Group, MAIN_MENU, Place, TRANSFORM_MENU};
use model::cursor::Cursor;
use model::flame::{FlameGraph, Position};
use model::functions::FunctionList;
use model::markers::{self, Markers};
use model::stack::StackChart;
use model::state::{Selection, State};
use model::text::count_text;
use model::treeview::{Snapshot, TreeView};
use model::view::matches;
use model::{FuncId, NodeId};
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ask {
    Filter,
    Search,
    /// The file to export to.
    Export,
    /// Whether to replace that file.
    Overwrite,
}

/// What takes the keys instead of the view, at the bottom of the screen.
pub enum Panel {
    Menu { title: String, groups: &'static [Group] },
    Prompt { ask: Ask, text: String },
    Picker(Picker),
    Description(FuncId),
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
    pub source: Option<Source>,
    /// The view to go back to from the source.
    before_source: Place,
    /// Where to look for source files, besides where the profile says.
    pub roots: Vec<PathBuf>,
    /// Whether callers and callees are flame graphs.
    pub side_graphs: bool,
    pub stack: StackChart,
    pub markers: Markers,
    pub timeline: Timeline,
    /// What the views showed before the timeline's selection began to change,
    /// so that places without samples in some of it are not lost.
    before_selection: Option<Shown>,
    pub panel: Option<Panel>,
    pub search: Option<String>,
    /// Whether each function matches the search.
    pub matching: Vec<bool>,
    pub message: String,
    /// What to ask of other programs.
    pub request: Option<Request>,
    /// The last file asked for to export to.
    pub export: String,
    /// What there was before each transform, if it was shown.
    history: Vec<Option<Shown>>,
    /// Where the rows of the view were drawn.
    pub body: Rect,
    /// The columns of it before charts of time, to line them up with the
    /// timeline.
    pub margin: usize,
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
            source: None,
            before_source: Place::CallTree,
            roots: Vec::new(),
            side_graphs: false,
            stack: StackChart::new(),
            markers: Markers::new(&state),
            timeline: Timeline::new(&state),
            before_selection: None,
            panel: None,
            search: None,
            matching: Vec::new(),
            message,
            request: None,
            export: "profile.json".into(),
            history,
            body: Rect::default(),
            margin: 0,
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
            // The stack chart selects there too.
            Place::FlameGraph | Place::StackChart => {
                self.flame.selected.map(|node| self.state.view.func(node))
            }
            Place::Callers => self.callers.as_ref()?.selected(),
            Place::Source => self.source.as_ref().map(|source| source.listing.func),
            Place::MarkerChart | Place::MarkerTable => None,
            _ => self.tree.selected().map(|row| row.func),
        }
    }

    /// The cursor of the view, and how many rows it has. Graphs and charts have
    /// their own.
    pub fn cursor(&mut self) -> (&mut Cursor, usize) {
        if let (Place::Source, Some(source)) = (self.place, &mut self.source) {
            return source.cursor();
        }
        match (self.place, &mut self.callers) {
            (Place::FunctionList, _) => (&mut self.functions.cursor, self.functions.rows.len()),
            (Place::Callers, Some(callers)) => (&mut callers.cursor, callers.rows.len()),
            (Place::MarkerTable, _) => (&mut self.markers.cursor, self.markers.rows.len()),
            _ => (&mut self.tree.cursor, self.tree.rows.len()),
        }
    }

    /// The flame graphs of callers and callees, if they are shown.
    pub fn graphs(&mut self) -> Option<&mut Sandwich> {
        let callers = self.callers.as_mut().filter(|_| self.place == Place::Callers)?;
        callers.graphs.as_mut()
    }

    /// The thread of the stack chart: the one selected, or else the busiest.
    pub fn chart_thread(&self) -> usize {
        let selected = &self.state.selection().threads;
        let mut busiest = self.timeline.order.iter().filter(|thread| selected.contains(thread));
        busiest.next().copied().unwrap_or(0)
    }

    /// The time that charts show.
    pub fn chart_range(&self) -> std::ops::Range<f64> {
        self.timeline.shown().unwrap_or_else(|| self.state.profile.range.clone())
    }

    /// Update the stack chart after a change, and what is selected with it.
    pub fn update_stack_chart(&mut self) {
        self.stack.update(&self.state, self.chart_thread(), self.chart_range());
        self.flame.selected = self.stack.node();
    }

    /// How many lanes of markers are above the stack chart.
    pub fn lanes_above(&self) -> usize {
        if !self.stack.markers {
            return 0;
        }
        // Leave most of the room to the stacks.
        markers::lanes_of_thread(&self.state, self.chart_thread())
            .len()
            .min(4)
            .min(self.body.height as usize / 3)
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
            Some(Panel::Description(_)) => {
                // Any other command is for the view.
                if !matches!(key, "RET" | "q" | "=") {
                    self.key(key);
                }
            }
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
        match self.panel {
            Some(Panel::Description(_)) if matches!(event.kind, MouseEventKind::Down(_)) => {
                self.panel = None;
            }
            Some(_) => return,
            None => {}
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
                let column = (event.column - self.body.x) as usize;
                if matches!(self.place, Place::StackChart | Place::MarkerChart) {
                    let Some(column) = column.checked_sub(self.margin) else { return };
                    if self.press_in_chart(line, column) == Some(true) {
                        self.key("RET");
                    }
                    return;
                }
                if let Some(graphs) = self.graphs() {
                    if graphs.press(line, column) == Some(true) {
                        self.key("RET");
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

    /// Select what is at `line` and `column` of a chart of time, and return
    /// whether it already was, or `None` if there is nothing.
    fn press_in_chart(&mut self, line: usize, column: usize) -> Option<bool> {
        if self.place == Place::StackChart {
            let depth = self.stack.top + line.checked_sub(self.lanes_above())?;
            let was = self.stack.press(depth, column)?;
            self.update_stack_chart();
            return Some(was);
        }
        let range = self.chart_range();
        let width = (self.body.width as usize).checked_sub(self.margin).filter(|w| *w > 0)?;
        let selected = self.markers.selected();
        let lane = self.markers.lanes.get(self.markers.top + line)?;
        let cells = markers::cells(&self.state.profile, lane, &range, width, selected);
        let &(_, marker) = cells.iter().find(|(columns, _)| columns.contains(&column))?;
        self.markers.select(marker);
        Some(selected == Some(marker))
    }

    fn go(&mut self, by: isize) {
        if self.timeline.focused {
            self.timeline.go_to_row(by);
            return self.follow();
        }
        if let Some(graphs) = self.graphs() {
            return graphs.go(by);
        }
        if self.place == Place::StackChart {
            self.stack.go_deeper(by);
            return self.update_stack_chart();
        }
        if self.place == Place::MarkerChart {
            return self.markers.go_to_lane(&self.state.profile, by);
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
            Command::CallTree
                | Command::FlameGraph
                | Command::FunctionList
                | Command::Callers
                | Command::StackChart
                | Command::MarkerChart
                | Command::MarkerTable
        ) {
            self.timeline.focused = false;
        }
        if !self.timeline.focused {
            // What is selected from now on is what the user wants.
            self.apply_selection();
            self.before_selection = None;
            if command != Command::UndoTime {
                self.markers.settle();
            }
        }
        let page = (self.body.height as isize - 1).max(1);
        match command {
            Command::CallTree => {
                if matches!(self.place, Place::FlameGraph | Place::StackChart) {
                    self.select_flame_in_tree();
                }
                self.place = Place::CallTree;
            }
            Command::FlameGraph | Command::StackChart | Command::Callers
                if self.state.tree.is_comparison() =>
            {
                self.message = COMPARISON.into();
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
            Command::Back if self.place == Place::Source => self.leave_source(),
            Command::Back => {
                let callers = self.callers.take();
                let Some((func, history)) =
                    callers.and_then(|mut c| Some((c.history.pop()?, c.history)))
                else {
                    return self.leave_callers();
                };
                self.callers = Callers::new(&self.state, func, history, self.side_graphs);
            }
            Command::Timeline | Command::OtherView | Command::StackChart
                if !self.state.profile.is_timed() =>
            {
                self.message = "This profile doesn't say when samples were taken".into();
            }
            Command::StackChart => {
                let node = self.node_to_show();
                self.place = Place::StackChart;
                self.update_stack_chart();
                if let Some(node) = node {
                    self.stack.select(&self.state, node);
                    self.update_stack_chart();
                }
            }
            Command::MarkerChart | Command::MarkerTable => {
                let profile = &self.state.profile;
                if profile.markers.is_empty() {
                    self.message = match profile.records_markers {
                        true => "This profile has no markers".into(),
                        false => "The profiler, or the file's format, has no markers".into(),
                    };
                } else if command == Command::MarkerChart {
                    self.place = Place::MarkerChart;
                } else {
                    self.place = Place::MarkerTable;
                }
            }
            Command::NetworkChart => {
                self.message = "The network chart is only in the window, of profv gui".into();
            }
            Command::ZoomIntoBox => {
                let span = self.stack.span();
                let profile = &self.state.profile;
                if !span.is_some_and(|span| self.timeline.zoom_into(profile, &span)) {
                    self.message = "This takes all the time shown: u zooms out".into();
                }
            }
            Command::ChartMarkers => self.stack.markers = !self.stack.markers,
            Command::ZoomIntoMarker
            | Command::SelectMarkerTime
            | Command::SelectFromStart
            | Command::SelectFromEnd
            | Command::SelectToStart
            | Command::SelectToEnd => self.use_marker(command),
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
            Command::Describe => self.panel = self.need_function().map(Panel::Description),
            Command::CopyName => {
                let text = match (self.place, self.markers.selected()) {
                    (Place::MarkerChart | Place::MarkerTable, Some(marker)) => {
                        markers::text(&self.state.profile.markers[marker], true)
                    }
                    (Place::MarkerChart | Place::MarkerTable, None) => {
                        self.message = "There is no marker here".into();
                        return;
                    }
                    _ => {
                        let Some(func) = self.need_function() else { return };
                        self.state.profile.funcs[func as usize].name.clone()
                    }
                };
                self.request = Some(Request::Copy(text));
            }
            Command::ViewSource if self.place == Place::Source => self.leave_source(),
            Command::ViewSource => {
                let Some(func) = self.need_function() else { return };
                let source = Source::new(&self.state, func, &self.roots);
                if source.listing.annotation.total == 0.0 {
                    self.message = format!("{} has no samples here", self.state.label(func));
                    return;
                }
                if let Some(problem) = &source.listing.problem {
                    self.message = problem.clone();
                }
                self.source = Some(source);
                self.before_source = self.place;
                self.place = Place::Source;
            }
            Command::EditLine => {
                let Some(source) = self.source.as_ref().filter(|_| self.place == Place::Source)
                else {
                    return;
                };
                match &source.listing.path {
                    None => {
                        let func = &self.state.profile.funcs[source.listing.func as usize];
                        self.message = match &func.file {
                            None => format!("The profile has no file for {}", func.name),
                            Some(file) => format!("There is no file {file} here"),
                        };
                    }
                    Some(path) => {
                        let file = path.to_string_lossy().into_owned();
                        self.request = Some(Request::Edit { file, line: source.selected_line() });
                    }
                }
            }
            Command::ViewAssembly => {
                let Some(source) = self.source.as_mut().filter(|_| self.place == Place::Source)
                else {
                    return;
                };
                source.toggle_assembly(&self.state, &self.roots);
                if let Some(problem) = source.shown_assembly().and_then(|l| l.problem.as_ref()) {
                    self.message = problem.clone();
                }
            }
            Command::Export => self.ask(Ask::Export, Some(self.export.clone())),
            Command::SideGraphs => {
                self.side_graphs = !self.side_graphs;
                if let Some(Callers { func, history, .. }) = self.callers.take() {
                    self.callers = Callers::new(&self.state, func, history, self.side_graphs);
                }
            }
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
            Command::CycleOnly => {
                let shown = self.shown();
                self.message = self.state.cycle_only();
                self.update(&shown);
            }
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
                let forward = command == Command::NextBox;
                match self.place {
                    Place::StackChart => {
                        self.stack.go_aside(forward);
                        self.update_stack_chart();
                    }
                    Place::MarkerChart => self.markers.go_aside(forward),
                    Place::Callers => match self.graphs() {
                        Some(graphs) => graphs.go_aside(forward),
                        None => self.go(if forward { 1 } else { -1 }),
                    },
                    _ => {
                        self.flame.go_aside(&self.state, forward);
                    }
                }
            }
            Command::Flip => {
                self.flame.flipped = !self.flame.flipped;
                self.flame.top = 0;
            }
            Command::Sort if self.place == Place::MarkerTable => {
                self.markers.cycle_sort(&self.state.profile);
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
            Command::Quit if self.place == Place::Source => self.leave_source(),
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

    /// Choose the time to show from that of the selected marker.
    fn use_marker(&mut self, command: Command) {
        let Some(marker) = self.markers.selected() else {
            self.message = "There is no marker here".into();
            return;
        };
        let profile = &self.state.profile;
        let marker = markers::times(profile, &profile.markers[marker]);
        let shown = self.chart_range();
        let full = self.timeline.range(profile);
        let range = match command {
            Command::SelectFromStart => marker.start..shown.end,
            Command::SelectFromEnd => marker.end..shown.end,
            Command::SelectToStart => shown.start..marker.start,
            Command::SelectToEnd => shown.start..marker.end,
            _ => marker,
        };
        let range = range.start.max(full.start)..range.end.min(full.end);
        if range.is_empty() {
            self.message = "That would leave no time to show".into();
        } else if command == Command::ZoomIntoMarker {
            if !self.timeline.zoom_into(profile, &range) {
                self.message = "This takes all the time shown: u zooms out".into();
            }
        } else {
            self.timeline.select(range);
        }
    }

    /// Show in the view what was running at the timeline's cursor.
    fn follow(&mut self) {
        self.apply_selection();
        if self.place == Place::StackChart {
            self.stack.go_to_time(self.timeline.time(&self.state.profile));
            return self.update_stack_chart();
        }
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
            Place::Callers | Place::Source | Place::MarkerChart | Place::MarkerTable => {}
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

    /// The call node of what is selected, to show it in a graph or chart.
    fn node_to_show(&self) -> Option<NodeId> {
        match self.place {
            Place::FlameGraph | Place::StackChart | Place::MarkerChart | Place::MarkerTable => {
                self.flame.selected
            }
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
        }
    }

    /// Show the flame graph, at what was selected in the view before.
    fn show_flame_graph(&mut self) {
        let node = self.node_to_show();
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

    fn leave_source(&mut self) {
        let func = self.source.take().map(|source| source.listing.func);
        self.place = self.before_source;
        if self.place == Place::FunctionList {
            self.functions.select(func);
        }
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
        self.callers = Callers::new(&self.state, func, history, self.side_graphs);
        self.place = Place::Callers;
    }

    fn ask(&mut self, ask: Ask, text: Option<String>) {
        self.panel = Some(Panel::Prompt { ask, text: text.unwrap_or_default() });
    }

    fn answer(&mut self, ask: Ask, text: &str) {
        let text = (!text.is_empty()).then(|| text.to_owned());
        match ask {
            Ask::Export => {
                let Some(text) = text else { return };
                self.export = text;
                let path = self.export_path();
                if formats::format_of(&path).is_ok() && path.is_file() {
                    return self.ask(Ask::Overwrite, None);
                }
                self.write(&path, false);
            }
            Ask::Overwrite => match text.as_deref() {
                Some("y" | "yes") => self.write(&self.export_path(), true),
                _ => self.message = "Nothing was written".into(),
            },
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
                self.markers.update(&self.state, self.search.as_deref());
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
                    let markers = count_text(self.markers.rows.len(), "marker");
                    self.message = match self.place {
                        Place::MarkerChart | Place::MarkerTable => format!("{markers} match"),
                        _ => format!("{functions} in {nodes} match"),
                    };
                }
            }
        }
    }

    fn export_path(&self) -> PathBuf {
        match (self.export.strip_prefix("~/"), std::env::home_dir()) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(&self.export),
        }
    }

    fn write(&mut self, path: &Path, overwrite: bool) {
        self.message = match formats::write_file(path, &self.state, overwrite) {
            Ok(message) => message,
            Err(error) => format!("Not exported: {error:#}"),
        };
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
        let in_graph = matches!(self.place, Place::FlameGraph | Place::StackChart);
        let inverted = self.tree.is_inverted() && !in_graph;
        let shown = self.shown();
        let path = if in_graph { &shown.flame.selected } else { &self.tree.selected_path() };
        let transform = match command {
            Command::FocusNode | Command::MergeNode
                if !in_graph && self.place != Place::CallTree =>
            {
                self.message = "There are no call nodes in this view".into();
                return;
            }
            _ => match self.state.transform_for(command, func, path, inverted) {
                Ok(transform) => transform,
                Err(message) => {
                    self.message = message;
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
        self.markers.update(&self.state, self.search.as_deref());
        let graph = matches!(self.place, Place::FlameGraph | Place::StackChart | Place::Callers);
        if graph && self.state.tree.is_comparison() {
            self.callers = None;
            self.place = Place::CallTree;
            self.message = COMPARISON.into();
        }
        if self.place == Place::StackChart {
            self.update_stack_chart();
        }
        if let Some(source) = &mut self.source {
            source.update(&self.state, &self.roots);
        }
        if let Some(callers) = self.callers.take() {
            let func = callers.func;
            self.callers = Callers::new(&self.state, func, callers.history, self.side_graphs);
            if self.callers.is_none() {
                self.leave_callers();
                self.message = format!("{} has no samples now", self.state.label(func));
            }
        }
    }
}

/// Why some views don't show comparisons.
const COMPARISON: &str = "The call tree and the function list show comparisons, but graphs can't";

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
