//! The window of a profile: what it shows, and what keys and the mouse do.

use crate::functions::Sandwich;
use crate::graphs::Graphs;
use crate::input::{InputEvent, TextInput};
use crate::markers::MarkerViews;
use crate::menu::{self, Menu, MenuKind};
use crate::network::{NetworkView, has_requests};
use crate::paint::{SCROLL_BAR, scroll_thumb, scrolled_at};
use crate::theme::{FONT_SIZE, ROW, Theme, font_name};
use crate::timeline::{Highlight, RULER, Spot, Timeline};
use crate::tooltip::Breakdown;
use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, KeyDownEvent, Keystroke,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, ScrollStrategy, SharedString, UniformListScrollHandle, Window, canvas, div,
    prelude::*, px,
};
use model::commands::{Command, MAIN_MENU, Place, TRANSFORM_MENU, find};
use model::flame::Position;
use model::functions::{FunctionList, Sort};
use model::markers::Markers;
use model::state::{Selection, State};
use model::text::{brief_length, count_text};
use model::treeview::{Snapshot, TreeView};
use model::view::Only;
use model::{FuncId, Profile};

const SPLITTER: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    CallTree,
    FunctionList,
    FlameGraph,
    StackChart,
    MarkerChart,
    MarkerTable,
    NetworkChart,
}

impl Tab {
    pub const ALL: [(Tab, Command, &str); 7] = [
        (Tab::CallTree, Command::CallTree, "Call Tree"),
        (Tab::FunctionList, Command::FunctionList, "Function List"),
        (Tab::FlameGraph, Command::FlameGraph, "Flame Graph"),
        (Tab::StackChart, Command::StackChart, "Stack Chart"),
        (Tab::MarkerChart, Command::MarkerChart, "Marker Chart"),
        (Tab::MarkerTable, Command::MarkerTable, "Marker Table"),
        (Tab::NetworkChart, Command::NetworkChart, "Network"),
    ];

    fn place(self) -> Place {
        match self {
            Tab::CallTree => Place::CallTree,
            Tab::FunctionList => Place::FunctionList,
            Tab::FlameGraph => Place::FlameGraph,
            Tab::StackChart => Place::StackChart,
            Tab::MarkerChart => Place::MarkerChart,
            Tab::MarkerTable => Place::MarkerTable,
            Tab::NetworkChart => Place::NetworkChart,
        }
    }

    pub fn is_graph(self) -> bool {
        matches!(self, Tab::FlameGraph | Tab::StackChart)
    }

    fn of_markers(self) -> bool {
        matches!(self, Tab::MarkerChart | Tab::MarkerTable | Tab::NetworkChart)
    }
}

/// What moving the mouse does while its button is pressed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// Select time from `time`. It may be only a click, until the mouse moves.
    Select {
        from: Point<Pixels>,
        time: f64,
        moved: bool,
    },
    Start,
    End,
    /// Move the selection, whose start is `offset` before the mouse.
    Grip {
        offset: f64,
    },
    /// Change the height of the timeline, whose end is `offset` after the mouse.
    Splitter {
        offset: f32,
    },
    /// Change the width of the sidebar, whose left side is `offset` before
    /// the mouse.
    Sidebar {
        offset: f32,
    },
    /// Scroll the tracks, or the tree, with the mouse `offset` after the start
    /// of the thumb.
    Tracks {
        offset: f32,
    },
    Tree {
        offset: f32,
    },
    /// Move what a graph shows. It may be only a click, until the mouse moves.
    Graph {
        last: Point<Pixels>,
        moved: bool,
    },
}

/// What is shown of the tree, to have it again.
struct Shown {
    tree: Snapshot,
    flame: Position,
}

pub struct Viewer {
    pub state: State,
    pub tab: Tab,
    pub graphs: Graphs,
    /// The functions of the call node selected in graphs.
    pub path: Vec<FuncId>,
    /// Of the last box that the mouse was on.
    pub breakdown: Option<Breakdown>,
    pub tree: TreeView,
    pub functions: FunctionList,
    /// What `functions` are of: the version of the view and the samples.
    pub functions_of: Option<(u64, Selection)>,
    pub function_list: UniformListScrollHandle,
    pub sandwich: Option<Sandwich>,
    pub markers: Markers,
    pub marker_views: MarkerViews,
    pub network: NetworkView,
    pub marker_filter: Entity<TextInput>,
    pub marker_list: UniformListScrollHandle,
    /// Whether each tab shows its sidebar.
    pub sidebar_open: [bool; Tab::ALL.len()],
    pub sidebar_width: f32,
    pub timeline: Timeline,
    pub filter: Entity<TextInput>,
    pub focus: FocusHandle,
    /// What was expanded and selected when the user last changed that.
    kept: Option<Snapshot>,
    /// What the tree had before each transform.
    history: Vec<Shown>,
    /// Whether the samples to show changed since the tree was made.
    pub stale: bool,
    pub list: UniformListScrollHandle,
    /// How many pixels of the names are to the left of those shown.
    pub scrolled_x: f32,
    highlight: Option<Highlight>,
    /// What `highlight` is of.
    highlighted: (u64, Vec<FuncId>, bool),
    highlights: u64,
    pub drag: Option<Drag>,
    pub menu: Option<Menu>,
    pub message: Option<String>,
    /// If the user changed it.
    timeline_height: Option<f32>,
    font: SharedString,
    /// What the file is called.
    title: SharedString,
    pub source: Option<crate::source::SourceBox>,
    /// Where to look for source files, besides where the profile says.
    pub roots: Vec<std::path::PathBuf>,
}

/// Threads to show at first: the first that did a fair share of what the
/// busiest did. A program's main thread may only wait for others.
fn first_thread(timeline: &Timeline, profile: &Profile) -> Vec<usize> {
    if let Some(thread) = profile.comparison {
        return vec![thread];
    }
    // Of samples that were working: those of threads that wait may be many.
    let total = |thread: usize| profile.busy(&profile.threads[thread]);
    let tracks: Vec<usize> = timeline.tracks.iter().map(|track| track.thread).collect();
    let most = tracks.iter().map(|&thread| total(thread)).fold(0.0, f64::max);
    match tracks.into_iter().find(|&thread| total(thread) > 0.0 && total(thread) >= most / 4.0) {
        Some(thread) => vec![thread],
        None => (0..profile.threads.len()).collect(),
    }
}

impl Viewer {
    pub fn new(
        mut state: State,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let filter = cx.new(|cx| TextInput::new("Enter filter terms (/)", cx));
        cx.subscribe_in(&filter, window, |this, _, event, window, cx| match event {
            InputEvent::Changed => this.filter_changed(cx),
            InputEvent::Done => window.focus(&this.focus, cx),
        })
        .detach();
        let marker_filter = cx.new(|cx| TextInput::new("Enter filter terms (/)", cx));
        cx.subscribe_in(&marker_filter, window, |this, _, event, window, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Done => window.focus(&this.focus, cx),
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
        let mut timeline = Timeline::new(&state.profile);
        let threads = first_thread(&timeline, &state.profile);
        let first = timeline.tracks.iter().position(|t| t.of_samples() && threads == [t.thread]);
        timeline.reveal = first;
        state.select(Selection { threads, range: None });
        let tree = TreeView::new(&state, false);
        let mut functions = FunctionList::new(&state, None);
        functions.set_sort(&state, Sort::Total);
        functions.cursor.selected = 0;
        let markers = Markers::new(&state);
        let warnings = &state.profile.warnings;
        Viewer {
            message: (!warnings.is_empty()).then(|| warnings.join(" ")),
            state,
            tab: Tab::CallTree,
            graphs: Graphs::new(),
            path: Vec::new(),
            breakdown: None,
            tree,
            functions,
            functions_of: None,
            function_list: UniformListScrollHandle::new(),
            sandwich: None,
            markers,
            marker_views: MarkerViews::default(),
            network: NetworkView::default(),
            marker_filter,
            marker_list: UniformListScrollHandle::new(),
            sidebar_width: crate::sidebar::WIDTH,
            sidebar_open: Tab::ALL.map(|(tab, ..)| matches!(tab, Tab::CallTree | Tab::MarkerTable)),
            timeline,
            filter,
            focus,
            kept: None,
            history: Vec::new(),
            stale: false,
            list: UniformListScrollHandle::new(),
            scrolled_x: 0.0,
            highlight: None,
            highlighted: (0, Vec::new(), false),
            highlights: 0,
            drag: None,
            menu: None,
            timeline_height: None,
            font: font_name(cx),
            title: title.into(),
            source: None,
            roots: Vec::new(),
        }
    }

    // What is shown

    /// Show the samples selected, if that changed.
    pub fn refresh(&mut self) {
        if self.stale {
            self.show_threads(self.state.selection().threads.clone());
        }
    }

    /// Show the samples of `threads`, in the time selected.
    fn show_threads(&mut self, threads: Vec<usize>) {
        self.stale = false;
        let kept = self.kept.take().unwrap_or_else(|| self.tree.snapshot());
        let flame = self.graphs.flame.position(&self.state);
        let other_threads = threads != self.state.selection().threads;
        self.state.select(Selection { threads, range: self.timeline.shown() });
        self.tree.restore(&self.state, &kept);
        self.kept = Some(kept);
        if !self.tree.rows.iter().any(|row| row.expanded) && !self.tree.is_inverted() {
            // It has nothing in common with what was shown.
            self.tree = TreeView::new(&self.state, false);
            if other_threads {
                self.kept = None;
            }
        }
        self.restore_graphs(&flame);
        if self.tab.is_graph() && self.state.tree.is_comparison() {
            self.tab = Tab::CallTree;
            self.message = Some(COMPARISON.into());
        }
    }

    /// Show the graphs of the samples that there are now, at `flame`.
    fn restore_graphs(&mut self, flame: &Position) {
        self.graphs.flame.restore(&self.state, flame);
        self.breakdown = None;
        self.update_path();
    }

    /// Go on after the user selects something else.
    pub fn changed_selection(&mut self) {
        self.kept = None;
        self.show_selected();
    }

    fn show_tab(&mut self, tab: Tab) {
        if tab == Tab::NetworkChart && !has_requests(&self.state.profile) {
            self.message = Some("This profile has no requests over the network".into());
            return;
        }
        if tab.is_graph() && self.state.tree.is_comparison() {
            self.message = Some(COMPARISON.into());
            return;
        }
        self.tab = tab;
        self.graphs.mouse = None;
        self.show_selected();
    }

    /// What commands are about: a function, the path to it, and whether that
    /// is of an inverted tree.
    pub fn target(&self) -> Option<(FuncId, Vec<FuncId>, bool)> {
        match self.tab {
            Tab::CallTree => {
                let func = self.tree.selected()?.func;
                Some((func, self.tree.selected_path(), self.tree.is_inverted()))
            }
            Tab::FunctionList => {
                // Of all of its calls, the one with most samples.
                let func = self.functions.selected()?;
                let node = self.state.main_node(func)?;
                Some((func, self.state.view.nodes.items(node), false))
            }
            Tab::MarkerChart | Tab::MarkerTable | Tab::NetworkChart => None,
            Tab::FlameGraph | Tab::StackChart => {
                Some((*self.path.last()?, self.path.clone(), false))
            }
        }
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh();
        let text = self.filter.read(cx).text().trim().to_owned();
        let kept = self.kept.take().unwrap_or_else(|| self.tree.snapshot());
        let flame = self.graphs.flame.position(&self.state);
        self.state.set_filter((!text.is_empty()).then_some(text));
        self.tree.restore(&self.state, &kept);
        self.kept = Some(kept);
        self.restore_graphs(&flame);
        cx.notify();
    }

    /// Change the stacks shown with `change`, keeping what is expanded and
    /// where graphs are.
    pub fn with_view_change<T>(&mut self, change: impl FnOnce(&mut State) -> T) -> T {
        self.refresh();
        let kept = self.kept.take().unwrap_or_else(|| self.tree.snapshot());
        let flame = self.graphs.flame.position(&self.state);
        let result = change(&mut self.state);
        self.tree.restore(&self.state, &kept);
        self.kept = Some(kept);
        self.restore_graphs(&flame);
        self.changed_selection();
        result
    }

    fn transform(&mut self, command: Command) {
        let Some((func, path, inverted)) = self.target() else { return };
        let transform = match self.state.transform_for(command, func, &path, inverted) {
            Ok(transform) => transform,
            Err(message) => {
                self.message = Some(message);
                return;
            }
        };
        let flame = self.graphs.flame.position(&self.state);
        let before = Shown { tree: self.tree.snapshot(), flame };
        let tree = before.tree.transformed(&self.state, &transform);
        let flame = before.flame.transformed(&self.state, &transform);
        self.state.push_transform(transform);
        self.history.push(before);
        self.tree.restore(&self.state, &tree);
        self.restore_graphs(&flame);
        self.changed_selection();
    }

    /// Undo all transforms but the first `count`.
    fn undo_transforms(&mut self, count: usize) {
        if count < self.history.len() {
            let before = self.history.swap_remove(count);
            self.history.truncate(count);
            self.state.truncate_transforms(count);
            self.tree.restore(&self.state, &before.tree);
            self.restore_graphs(&before.flame);
            self.changed_selection();
        }
    }

    fn invert(&mut self) {
        let func = self.tree.selected().map(|row| row.func);
        self.tree = TreeView::new(&self.state, !self.tree.is_inverted());
        if self.tree.is_inverted() {
            let index = self.tree.rows.iter().position(|row| Some(row.func) == func);
            self.tree.cursor.selected = index.unwrap_or(0);
        }
        self.kept = None;
        self.scrolled_x = 0.0;
        self.show_selected();
    }

    /// Tell apart the samples of the selected call node.
    fn update_highlight(&mut self) {
        self.update_path();
        let (path, inverted) = self.target().map_or((Vec::new(), false), |(_, p, i)| (p, i));
        let of = (self.state.version(), path, inverted);
        let threads = &self.state.selection().threads;
        let same = self.highlight.as_ref().is_some_and(|h| h.threads == *threads);
        if (self.highlight.is_none() || !same || of != self.highlighted) && !of.1.is_empty() {
            self.highlights += 1;
            self.highlight = Some(Highlight {
                id: self.highlights,
                threads: threads.clone(),
                nodes: self.state.nodes_below(&of.1, of.2),
            });
        } else if of.1.is_empty() {
            self.highlight = None;
        }
        self.highlighted = of;
    }

    // Commands

    /// Scroll the tree to show the selected row.
    pub fn show_selected(&mut self) {
        self.graphs.reveal = true;
        self.marker_views.reveal = true;
        self.network.reveal = true;
        let function = self.functions.cursor.selected;
        self.function_list.scroll_to_item(function, ScrollStrategy::Nearest);
        self.marker_list.scroll_to_item(self.markers.cursor.selected, ScrollStrategy::Nearest);
        self.list.scroll_to_item(self.tree.cursor.selected, ScrollStrategy::Nearest);
        let width = self.names_width();
        if let Some(row) = self.tree.selected() {
            let start = row.depth as f32 * crate::tree::INDENT;
            if start < self.scrolled_x || start > self.scrolled_x + (width - 150.0).max(20.0) {
                self.scrolled_x = (start - 50.0).max(0.0);
            }
        }
    }

    pub fn names_width(&self) -> f32 {
        let width = self.list.0.borrow().base_handle.bounds().size.width.as_f32();
        (width - crate::tree::NAMES).max(0.0)
    }

    /// The list of the tab shown, if it has one, and how many rows it has.
    fn shown_list(&self) -> Option<(&UniformListScrollHandle, usize)> {
        match self.tab {
            Tab::CallTree => Some((&self.list, self.tree.rows.len())),
            Tab::FunctionList => Some((&self.function_list, self.functions.rows.len())),
            Tab::MarkerTable => Some((&self.marker_list, self.markers.rows.len())),
            _ => None,
        }
    }

    /// How many whole rows of the list are shown.
    pub fn page(&self) -> isize {
        let height = match self.tab {
            Tab::MarkerChart => self.marker_views.bounds.size.height,
            Tab::NetworkChart => self.network.bounds.size.height,
            _ => self.tree_bounds().size.height,
        };
        ((height / ROW) as isize - 1).max(1)
    }

    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh();
        self.message = None;
        cx.notify();
        self.update_path();
        match command {
            _ if Tab::ALL.iter().any(|tab| tab.1 == command) => {
                let tab = Tab::ALL.iter().find(|tab| tab.1 == command);
                return self.show_tab(tab.map_or(self.tab, |tab| tab.0));
            }
            Command::Filter => {
                let filter = if self.tab.of_markers() { &self.marker_filter } else { &self.filter };
                window.focus(&filter.read(cx).focus.clone(), cx);
                return filter.update(cx, |filter, cx| filter.select_all(cx));
            }
            Command::CycleOnly => {
                let message = self.with_view_change(|state| state.cycle_only());
                self.message = Some(message);
                return;
            }
            Command::UndoTransform => {
                return match self.history.len() {
                    0 => self.message = Some("There are no transforms to undo".into()),
                    count => self.undo_transforms(count - 1),
                };
            }
            Command::ViewSource => return self.toggle_source(),
            Command::ViewAssembly => return self.toggle_assembly(),
            Command::CopyName => {
                if let Some((func, ..)) = self.target() {
                    let name = self.state.profile.funcs[func as usize].name.clone();
                    self.message = Some(format!("Copied {name}"));
                    cx.write_to_clipboard(ClipboardItem::new_string(name));
                }
                return;
            }
            _ if menu::is_transform(command) => return self.transform(command),
            _ if self.tab.is_graph() => {
                self.run_in_graph(command);
                return;
            }
            _ if self.tab == Tab::NetworkChart => {
                self.run_in_network(command, cx);
                return;
            }
            _ if self.tab.of_markers() => {
                self.run_in_markers(command, cx);
                return;
            }
            _ if self.tab == Tab::FunctionList => return self.run_in_functions(command),
            _ => {}
        }
        let rows = self.tree.rows.len();
        let cursor = &mut self.tree.cursor;
        match command {
            Command::Down => cursor.go(1, rows),
            Command::Up => cursor.go(-1, rows),
            Command::PageDown | Command::PageUp => {
                let page = self.page() * if command == Command::PageUp { -1 } else { 1 };
                self.tree.cursor.go(page, rows);
            }
            Command::First => cursor.selected = 0,
            Command::Last => cursor.selected = rows.saturating_sub(1),
            Command::Toggle => self.tree.toggle(&self.state),
            Command::ExpandOrNext => self.tree.expand_or_next(&self.state),
            Command::CollapseOrParent => self.tree.collapse_or_parent(&self.state),
            Command::Parent => self.tree.go_to_parent(),
            Command::CycleTree => self.message = Some(self.tree.cycle(&self.state).into()),
            Command::ExpandAll => {
                if self.tree.expand_all(&self.state) {
                    self.message =
                        Some("Too many nodes to expand: some are still collapsed".into());
                }
            }
            Command::Invert => return self.invert(),
            _ => return,
        }
        self.changed_selection();
    }

    fn run_in_functions(&mut self, command: Command) {
        self.update_functions();
        let rows = self.functions.rows.len();
        let page = self.page();
        let cursor = &mut self.functions.cursor;
        match command {
            Command::Down => cursor.go(1, rows),
            Command::Up => cursor.go(-1, rows),
            Command::PageDown => cursor.go(page, rows),
            Command::PageUp => cursor.go(-page, rows),
            Command::First => cursor.selected = 0,
            Command::Last => cursor.selected = rows.saturating_sub(1),
            Command::Sort => self.functions.cycle_sort(&self.state),
            _ => return,
        }
        self.show_selected();
    }

    /// Copy the functions from the selected one to the outermost.
    pub fn copy_stack(&mut self, cx: &mut Context<Self>) {
        let Some((_, mut path, inverted)) = self.target() else { return };
        if !inverted {
            path.reverse();
        }
        let names: Vec<&str> = path.iter().map(|&func| self.state.label(func)).collect();
        self.message = Some(format!("Copied {}", count_text(names.len(), "function")));
        cx.write_to_clipboard(ClipboardItem::new_string(names.join("\n")));
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let key = key_name(&e.keystroke);
        if key == "ESC" {
            if self.menu.take().is_none() && self.timeline.selection.take().is_some() {
                self.stale = true;
            }
            self.message = None;
        } else {
            self.menu = None;
            let command = match key.as_str() {
                "C-c" => Some(Command::CopyName),
                "C-f" => Some(Command::Filter),
                "C-q" | "C-w" => return window.remove_window(),
                // That would close the window by mistake.
                "q" => None,
                key => find(MAIN_MENU, self.tab.place(), key)
                    .or_else(|| find(TRANSFORM_MENU, self.tab.place(), key))
                    // The source box's own.
                    .or_else(|| {
                        let command = find(MAIN_MENU, Place::Source, key);
                        command.filter(|&c| c == Command::ViewAssembly && self.source.is_some())
                    }),
            };
            let Some(command) = command else { return };
            self.run(command, window, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    // The mouse

    fn on_timeline_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.menu = None;
        let full = &self.state.profile.range;
        let time = self.timeline.time_at(full, e.position.x);
        self.drag = match self.timeline.spot(full, e.position) {
            Spot::Start => Some(Drag::Start),
            Spot::End => Some(Drag::End),
            Spot::Grip => {
                let start = self.timeline.selection.as_ref().map_or(time, |s| s.start);
                Some(Drag::Grip { offset: time - start })
            }
            Spot::Graph(_) | Spot::Ruler => {
                Some(Drag::Select { from: e.position, time, moved: false })
            }
            Spot::ScrollBar => {
                let top = self.timeline.bounds.top() + px(RULER);
                let shown = (self.timeline.bounds.size.height.as_f32() - RULER).max(0.0);
                let at = (e.position.y - top).as_f32();
                let content = self.timeline.content_height();
                let thumb = scroll_thumb(shown, shown, content, self.timeline.scrolled);
                thumb.map(|(start, length)| {
                    let inside = at >= start && at < start + length;
                    Drag::Tracks { offset: if inside { at - start } else { length / 2.0 } }
                })
            }
            Spot::ZoomButton => {
                self.timeline.zoom();
                self.stale = true;
                None
            }
            Spot::Label(track) => {
                self.click_track(track, e.modifiers.control || e.modifiers.platform);
                None
            }
            Spot::Twisty(track) => {
                self.collapse_process(track, !self.timeline.tracks[track].collapsed);
                None
            }
            Spot::TracksButton => {
                if self.timeline.tracks.len() > 1 {
                    let below = gpui::point(e.position.x, self.timeline.bounds.top() + px(RULER));
                    self.open_menu_of(below, MenuKind::Tracks);
                }
                None
            }
            Spot::Nothing => None,
        };
        cx.notify();
    }

    /// Hide `track`, with the others of its process if it is the first, or
    /// show it again, with the first of its process. One is always shown.
    pub fn hide_track(&mut self, track: usize, hide: bool) {
        let before: Vec<_> = self.timeline.tracks.iter().map(|t| (t.hide, t.collapsed)).collect();
        let tracks = &mut self.timeline.tracks;
        tracks[track].hide = hide;
        if let Some(head) = tracks[track].head.filter(|_| !hide) {
            tracks[head].hide = false;
            tracks[head].collapsed = false;
        }
        self.settle_tracks(before);
    }

    /// Fold away the tracks of the process of `head`, or show them again.
    pub fn collapse_process(&mut self, head: usize, collapsed: bool) {
        let before: Vec<_> = self.timeline.tracks.iter().map(|t| (t.hide, t.collapsed)).collect();
        self.timeline.tracks[head].collapsed = collapsed;
        self.settle_tracks(before);
    }

    /// Show only `only`, and the first track of its process.
    pub fn only_track(&mut self, only: usize) {
        let head = self.timeline.tracks[only].head;
        for (i, track) in self.timeline.tracks.iter_mut().enumerate() {
            track.hide = i != only && Some(i) != head;
            if Some(i) == head {
                track.collapsed = false;
            }
        }
        self.timeline.settle();
        self.after_hiding();
    }

    pub fn show_all_tracks(&mut self) {
        for track in &mut self.timeline.tracks {
            track.hide = false;
            track.collapsed = false;
        }
        self.timeline.settle();
    }

    /// Hide what was chosen, unless it would leave no track shown: then go
    /// back to what was `before`.
    fn settle_tracks(&mut self, before: Vec<(bool, bool)>) {
        self.timeline.settle();
        if self.timeline.tracks.iter().all(|track| track.hidden) {
            for (track, (hide, collapsed)) in self.timeline.tracks.iter_mut().zip(before) {
                (track.hide, track.collapsed) = (hide, collapsed);
            }
            self.timeline.settle();
            self.message = Some("This is the only track shown".into());
            return;
        }
        self.after_hiding();
    }

    /// Show only threads of tracks that are shown, or the first of those.
    fn after_hiding(&mut self) {
        self.refresh();
        let tracks = &self.timeline.tracks;
        let shown = |&thread: &usize| {
            tracks.iter().any(|t| t.thread == thread && t.of_samples() && !t.hidden)
        };
        let mut threads: Vec<usize> =
            self.state.selection().threads.iter().copied().filter(shown).collect();
        if threads.is_empty() {
            threads.extend(tracks.iter().find(|track| !track.hidden).map(|track| track.thread));
        }
        if threads != self.state.selection().threads {
            self.show_threads(threads);
        }
    }

    /// Show the thread of `track`, or add or remove it if `several`.
    fn click_track(&mut self, track: usize, several: bool) {
        let thread = self.timeline.tracks[track].thread;
        let mut threads = self.state.selection().threads.clone();
        if !several {
            threads = vec![thread];
        } else if let Some(at) = threads.iter().position(|&t| t == thread) {
            if threads.len() > 1 {
                threads.remove(at);
            }
        } else {
            threads.push(thread);
            threads.sort();
        }
        if threads != self.state.selection().threads {
            self.show_threads(threads);
        }
    }

    /// Show what was running in a graph where it was clicked.
    fn click_graph(&mut self, track: usize, time: f64, several: bool) {
        self.click_track(track, several);
        self.refresh();
        if !self.timeline.tracks[track].of_samples() {
            return;
        }
        let thread = &self.state.profile.threads[self.timeline.tracks[track].thread];
        let node = thread.sample_at(time).and_then(|i| self.state.view.node(thread.stacks[i]));
        if let Some(node) = node {
            self.select_node(node);
        }
    }

    fn on_drag(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        let timeline = &mut self.timeline;
        let full = &self.state.profile.range;
        let mouse = timeline.time_at(full, e.position.x);
        let before = timeline.selection.clone();
        timeline.mouse = Some(e.position);
        match drag {
            Drag::Select { from, time, moved } => {
                if moved || (e.position.x - from.x).abs() >= px(3.0) {
                    self.drag = Some(Drag::Select { from, time, moved: true });
                    timeline.select(full, time, mouse);
                }
            }
            Drag::Start | Drag::End => {
                if let Some(selection) = before.clone() {
                    // Past the other end, it is that one that moves.
                    let fixed = if drag == Drag::Start { selection.end } else { selection.start };
                    self.drag = Some(if mouse < fixed { Drag::Start } else { Drag::End });
                    timeline.select(full, fixed, mouse);
                    if timeline.selection.is_none() {
                        timeline.selection = before.clone();
                    }
                }
            }
            Drag::Grip { offset } => {
                timeline.move_selection(full, mouse - offset);
            }
            Drag::Sidebar { offset } => {
                let right = window.viewport_size().width.as_f32();
                let width = right - (e.position.x.as_f32() - offset);
                self.sidebar_width = width.clamp(150.0, (right - 300.0).max(150.0));
            }
            Drag::Splitter { offset } => {
                let height = (e.position.y - timeline.bounds.top()).as_f32() + offset;
                let most = window.viewport_size().height.as_f32() - 200.0;
                self.timeline_height = Some(height.clamp(RULER + 20.0, most.max(RULER + 20.0)));
            }
            Drag::Tracks { offset } => {
                let shown = (timeline.bounds.size.height.as_f32() - RULER).max(0.0);
                let at = (e.position.y - timeline.bounds.top()).as_f32() - RULER - offset;
                timeline.scroll_to(scrolled_at(at, shown, shown, timeline.content_height()));
            }
            Drag::Tree { offset } => self.scroll_tree(e.position, offset),
            Drag::Graph { last, moved } => {
                let by = e.position - last;
                if moved || by.x.abs().max(by.y.abs()) >= px(3.0) {
                    self.drag = Some(Drag::Graph { last: e.position, moved: true });
                    self.pan_graph(by);
                }
            }
        }
        self.stale |= self.timeline.selection != before;
        cx.notify();
    }

    fn on_drag_end(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let drag = self.drag.take();
        if let Some(Drag::Graph { moved, .. }) = drag {
            if self.tab == Tab::MarkerChart {
                self.marker_views.mouse = Some(e.position);
                if !moved {
                    self.click_marker(e.position, e.click_count);
                }
            } else if self.tab == Tab::NetworkChart {
                self.network.mouse = Some(e.position);
                if !moved {
                    self.click_request(e.position, e.click_count);
                }
            } else if moved {
                self.graphs.mouse = Some(e.position);
            } else {
                self.click_graph_box(e.position, e.click_count);
            }
        }
        if let Some(Drag::Select { time, moved: false, .. }) = drag {
            // It was a click.
            let outside = |range: &std::ops::Range<f64>| !range.contains(&time);
            if self.timeline.selection.as_ref().is_some_and(outside) {
                self.timeline.selection = None;
                self.stale = true;
            } else if let Spot::Graph(track) =
                self.timeline.spot(&self.state.profile.range, e.position)
            {
                self.click_graph(track, time, e.modifiers.control || e.modifiers.platform);
            }
        }
        cx.notify();
    }

    fn on_timeline_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (_, dy) = scroll_delta(e);
        self.timeline.scroll_to(self.timeline.scrolled - dy);
        cx.notify();
    }

    fn tree_bounds(&self) -> Bounds<Pixels> {
        let list = self.shown_list().map_or(&self.list, |(list, _)| list);
        list.0.borrow().base_handle.bounds()
    }

    fn scroll_tree(&mut self, position: Point<Pixels>, offset: f32) {
        let Some((list, rows)) = self.shown_list() else { return };
        let bounds = list.0.borrow().base_handle.bounds();
        let shown = bounds.size.height.as_f32();
        let at = (position.y - bounds.top()).as_f32() - offset;
        let content = rows as f32 * ROW.as_f32();
        let handle = &list.0.borrow().base_handle;
        let y = px(-scrolled_at(at, shown, shown, content));
        handle.set_offset(gpui::point(handle.offset().x, y));
    }

    /// Start scrolling if the mouse is on the scroll bar of the tree.
    pub fn on_tree_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((list, rows)) = self.shown_list() else { return };
        let bounds = list.0.borrow().base_handle.bounds();
        if e.position.x < bounds.right() - SCROLL_BAR {
            return;
        }
        let shown = bounds.size.height.as_f32();
        let content = rows as f32 * ROW.as_f32();
        let scrolled = -list.0.borrow().base_handle.offset().y.as_f32();
        if let Some((start, length)) = scroll_thumb(shown, shown, content, scrolled) {
            let at = (e.position.y - bounds.top()).as_f32();
            let inside = at >= start && at < start + length;
            let offset = if inside { at - start } else { length / 2.0 };
            self.drag = Some(Drag::Tree { offset });
            self.scroll_tree(e.position, offset);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Scroll names sideways. The list scrolls by itself up and down.
    pub fn on_tree_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = scroll_delta(e);
        let dx = if e.modifiers.shift && dx == 0.0 { dy } else { dx };
        if dx != 0.0 {
            let most = self.widest_name() - self.names_width() + 20.0;
            self.scrolled_x = (self.scrolled_x - dx).clamp(0.0, most.max(0.0));
            cx.notify();
        }
    }

    /// About how far the names shown go.
    fn widest_name(&self) -> f32 {
        let handle = &self.list.0.borrow().base_handle;
        let first = (-handle.offset().y / ROW).max(0.0) as usize;
        let count = (handle.bounds().size.height / ROW) as usize + 2;
        let rows = self.tree.rows.iter().skip(first).take(count);
        let width = |row: &model::treeview::Row| {
            let place = self.state.profile.place(row.func).map_or(0, |place| place.len());
            let letters = self.state.profile.funcs[row.func as usize].name.len() + place;
            row.depth as f32 * crate::tree::INDENT + 50.0 + letters as f32 * 6.5
        };
        rows.map(width).fold(0.0, f32::max)
    }

    pub fn select_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.refresh();
        self.menu = None;
        self.message = None;
        self.tree.cursor.selected = index.min(self.tree.rows.len().saturating_sub(1));
        self.kept = None;
        cx.notify();
    }

    // Drawing

    fn height_of_timeline(&self, window: &Window) -> f32 {
        let most = window.viewport_size().height.as_f32() * 0.4;
        self.timeline_height.unwrap_or_else(|| {
            (RULER + self.timeline.content_height() + 1.0).min(most.max(RULER + 60.0))
        })
    }

    fn render_timeline(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (viewer, painter) = (cx.entity(), cx.entity());
        let spot = self.timeline.mouse.map(|at| self.timeline.spot(&self.state.profile.range, at));
        let cursor = match (self.drag, spot) {
            (Some(Drag::Grip { .. }), _) => CursorStyle::ClosedHand,
            (Some(Drag::Start | Drag::End), _) => CursorStyle::ResizeLeftRight,
            (Some(_), _) => CursorStyle::Arrow,
            (_, Some(Spot::Start | Spot::End)) => CursorStyle::ResizeLeftRight,
            (_, Some(Spot::Grip)) => CursorStyle::OpenHand,
            _ => CursorStyle::Arrow,
        };
        div()
            .id("timeline")
            .flex_none()
            .h(px(self.height_of_timeline(window)))
            .w_full()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_timeline_down))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let full = &this.state.profile.range;
                    if let Spot::Label(track) | Spot::Twisty(track) =
                        this.timeline.spot(full, e.position)
                    {
                        this.open_menu_of(e.position, MenuKind::Track(track));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    this.timeline.mouse = Some(e.position);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.drag.is_none() {
                    this.timeline.mouse = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::on_timeline_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        viewer.update(cx, |this, _| {
                            this.timeline.layout(
                                &this.state,
                                bounds,
                                scale,
                                this.highlight.as_ref(),
                            );
                        });
                    },
                    move |_, _, window, cx| {
                        // What draws text needs all of `cx`, so take what is drawn.
                        let timeline =
                            painter.update(cx, |this, _| std::mem::take(&mut this.timeline));
                        let selected = painter.read(cx).state.selection().threads.clone();
                        let profile_range = painter.read(cx).state.profile.range.clone();
                        timeline.paint(&selected, &profile_range, &theme, window, cx);
                        painter.update(cx, |this, _| this.timeline = timeline);
                    },
                )
                .size_full(),
            )
    }

    /// The ranges zoomed into, at the top of the window.
    fn render_ranges(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let full = &self.state.profile.range;
        let mut crumbs = Vec::new();
        if !self.timeline.tracks.is_empty() {
            crumbs.push(format!("Full Range ({})", brief_length(full.end - full.start)));
        }
        crumbs.extend(self.timeline.zooms.iter().map(|r| brief_length(r.end - r.start)));
        let selected = self.timeline.selection.as_ref().map(|r| brief_length(r.end - r.start));
        let click = cx.listener(|this, &count: &usize, _, cx| {
            if count < this.timeline.zooms.len() || this.timeline.selection.is_some() {
                this.timeline.zooms.truncate(count);
                this.timeline.selection = None;
                this.stale = true;
                cx.notify();
            }
        });
        breadcrumbs("range", crumbs, selected, theme, click)
    }

    /// The transforms applied, above the tree.
    fn render_transforms(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let root = match self.state.selection().threads[..] {
            [thread] => format!("Complete “{}”", self.state.profile.threads[thread].name),
            ref threads => format!("Complete {}", count_text(threads.len(), "thread")),
        };
        let mut crumbs = vec![root];
        crumbs.extend(self.state.transforms().iter().map(|transform| {
            let (what, name) = self.state.transform_parts(transform);
            let (first, rest) = what.split_at(1);
            format!("{}{rest}: {name}", first.to_uppercase())
        }));
        let click = cx.listener(|this, &count: &usize, _, cx| {
            this.refresh();
            this.undo_transforms(count);
            cx.notify();
        });
        breadcrumbs("transform", crumbs, None, theme, click)
    }

    fn render_settings(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let inverted = self.tree.is_inverted();
        let several = self.state.selection().threads.len() > 1;
        let markers = self.tab.of_markers();
        let only = (several && self.tab == Tab::StackChart).then(|| {
            let thread = &self.state.profile.threads[self.chart_thread()];
            format!("Shows only “{}” of the threads selected", thread.name)
        });
        bar(25.0, theme)
            .bg(theme.raised)
            .when(self.tab == Tab::CallTree, |this| {
                this.child(checkbox("invert", "Invert call stack", inverted, theme).on_click(
                    cx.listener(|this, _, window, cx| this.run(Command::Invert, window, cx)),
                ))
            })
            .when(self.tab == Tab::StackChart, |this| {
                let shown = self.graphs.stack.markers;
                this.child(checkbox("markers", "Show markers", shown, theme).on_click(
                    cx.listener(|this, _, window, cx| this.run(Command::ChartMarkers, window, cx)),
                ))
            })
            .when(!markers && self.state.profile.mixes_code(), |this| {
                this.children(Only::ALL.map(|only| {
                    let name = only.name(&self.state.profile).to_owned();
                    let chosen = self.state.only() == only;
                    radio(only as usize, name, chosen, theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.with_view_change(|state| state.set_only(only));
                            cx.notify();
                        },
                    ))
                }))
            })
            .children(only.map(|only| div().px(px(11.0)).text_color(theme.dim_text).child(only)))
            .child(div().flex_1())
            .child(if markers { "Filter Markers:" } else { "Filter stacks:" })
            .child(div().w(px(300.0)).h(px(20.0)).mx(px(4.0)).child(if markers {
                self.marker_filter.clone()
            } else {
                self.filter.clone()
            }))
    }

    fn render_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let requests = has_requests(&self.state.profile);
        let tabs = Tab::ALL.into_iter().filter(|(tab, ..)| *tab != Tab::NetworkChart || requests);
        let tabs = tabs.map(|(tab, command, name)| {
            let chosen = tab == self.tab;
            let line = if chosen { theme.accent } else { gpui::transparent_black() };
            let (hover, hover_line) = (theme.tab_hover, theme.tab_hover_line);
            div()
                .id(name)
                .group(name)
                .flex()
                .justify_center()
                .min_w(px(104.0))
                .px(px(16.0))
                .h_full()
                .pt(px(4.0))
                .border_r_1()
                .border_b_1()
                .text_size(px(12.0))
                .relative()
                .map(|this| match chosen {
                    true => this.border_color(theme.raised).bg(theme.raised),
                    false => this.border_color(theme.border).hover(move |this| this.bg(hover)),
                })
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(2.0))
                        .bg(line)
                        .when(!chosen, |this| {
                            this.group_hover(name, move |this| this.bg(hover_line))
                        }),
                )
                .child(name)
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.run(command, window, cx);
                }))
        });
        let tabs: Vec<_> = tabs.collect();
        div()
            .flex()
            .flex_none()
            .h(px(28.0))
            .bg(theme.lowered)
            .children(tabs)
            .child(div().flex_1().h_full().border_b_1().border_color(theme.border))
            .when(crate::sidebar::has_sidebar(self.tab), |this| {
                let open = self.sidebar_open[self.tab as usize];
                this.child(
                    div()
                        .id("sidebar-button")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(28.0))
                        .h_full()
                        .border_b_1()
                        .border_color(theme.border)
                        .hover(|this| this.bg(theme.hover))
                        .child(
                            // A panel at the right of a window.
                            div()
                                .w(px(14.0))
                                .h(px(12.0))
                                .border_1()
                                .border_color(theme.arrow)
                                .flex()
                                .justify_end()
                                .child(
                                    div()
                                        .w(px(4.0))
                                        .h_full()
                                        .border_l_1()
                                        .border_color(theme.arrow)
                                        .when(open, |this| this.bg(theme.arrow)),
                                ),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let open = &mut this.sidebar_open[this.tab as usize];
                            *open = !*open;
                            cx.notify();
                        })),
                )
            })
    }
}

/// A box to tick, and what it is for.
fn checkbox(
    id: &'static str,
    text: &'static str,
    checked: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(11.0))
        .child(
            div()
                .size(px(13.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.0))
                .border_1()
                .border_color(theme.arrow)
                .text_size(px(10.0))
                .when(checked, |this| this.bg(theme.chosen).text_color(gpui::white()).child("✓")),
        )
        .child(text)
}

/// One of some choices, of which one is `chosen`.
fn radio(id: usize, text: String, chosen: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let dot = div().size(px(5.0)).rounded_full().bg(gpui::white());
    div()
        .id(("only", id))
        .flex()
        .items_center()
        .gap(px(5.0))
        .pl(px(11.0))
        .child(
            div()
                .size(px(13.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(theme.arrow)
                .when(chosen, |this| this.bg(theme.chosen).border_color(theme.chosen).child(dot)),
        )
        .child(text)
}

/// Why some tabs don't show comparisons.
const COMPARISON: &str = "The call tree and the function list show comparisons, but graphs can't";

pub fn scroll_delta(e: &ScrollEvent) -> (f32, f32) {
    match e.delta {
        ScrollDelta::Pixels(p) => (p.x.as_f32(), p.y.as_f32()),
        ScrollDelta::Lines(p) => (p.x * 3.0 * ROW.as_f32(), p.y * 3.0 * ROW.as_f32()),
    }
}

fn bar(height: f32, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(px(height))
        .border_b_1()
        .border_color(theme.border)
}

/// `items`, each inside the one before, and one that is not yet chosen.
/// `click` gets the index of the one clicked.
fn breadcrumbs(
    id: &'static str,
    items: Vec<String>,
    next: Option<String>,
    theme: &Theme,
    click: impl Fn(&usize, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let (last, theme) = (items.len().saturating_sub(1), *theme);
    let click = std::rc::Rc::new(click);
    let separator = move || div().flex_none().px(px(6.0)).text_color(theme.arrow).child("›");
    let items = items.into_iter().enumerate().flat_map(move |(i, text)| {
        let click = click.clone();
        let item = div()
            .id((id, i))
            .flex()
            .items_center()
            .h_full()
            .min_w(px(20.0))
            .px(px(6.0))
            .when(i == last, |this| this.text_color(theme.chosen))
            .when(i != last, |this| this.hover(|this| this.bg(theme.hover)))
            .child(div().truncate().child(text))
            .on_click(move |_, window, cx| click(&i, window, cx));
        let before = (i > 0).then(|| separator().into_any_element());
        before.into_iter().chain([item.into_any_element()])
    });
    let next = next.map(|text| div().opacity(0.65).px(px(6.0)).flex_none().child(text));
    div()
        .flex()
        .items_center()
        .h_full()
        .min_w_0()
        .overflow_hidden()
        .children(items)
        .children(next.map(|next| div().flex().child(separator()).child(next)))
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh();
        self.update_highlight();
        let theme = Theme::of(window);
        let timed = !self.timeline.tracks.is_empty();
        let name = self.state.profile.product.clone().map_or(self.title.clone(), Into::into);
        let tooltip = self.render_tooltip(&theme, window);
        let dragging = self.drag.is_some().then(|| cx.entity());
        div()
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(self.font.clone())
            .text_size(FONT_SIZE)
            .line_height(ROW)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(
                bar(24.0, &theme)
                    .bg(theme.lowered)
                    .text_color(theme.lowered_text)
                    .child(
                        div()
                            .px(px(10.0))
                            .flex_none()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(name),
                    )
                    .child(div().w(px(1.0)).h(px(16.0)).mr(px(4.0)).bg(theme.border))
                    .child(self.render_ranges(&theme, cx)),
            )
            .when(timed, |this| {
                this.child(self.render_timeline(theme, window, cx)).child(
                    div()
                        .id("splitter")
                        .flex_none()
                        .w_full()
                        .h(px(SPLITTER))
                        .bg(theme.splitter)
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                let offset =
                                    (this.timeline.bounds.bottom() - e.position.y).as_f32();
                                this.drag = Some(Drag::Splitter { offset });
                                cx.notify();
                            }),
                        ),
                )
            })
            .child(self.render_tabs(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.render_settings(&theme, cx))
                            .when(!self.tab.of_markers(), |this| {
                                this.child(
                                    bar(24.0, &theme)
                                        .bg(theme.raised)
                                        .child(self.render_transforms(&theme, cx)),
                                )
                            })
                            .child(match self.tab {
                                Tab::CallTree => {
                                    self.render_tree(theme, window, cx).into_any_element()
                                }
                                Tab::FunctionList => self.render_functions(theme, window, cx),
                                Tab::FlameGraph | Tab::StackChart => self.render_graph(theme, cx),
                                Tab::MarkerChart => self.render_marker_chart(theme, cx),
                                Tab::MarkerTable => self.render_marker_table(theme, window, cx),
                                Tab::NetworkChart => self.render_network_chart(theme, cx),
                            })
                            .children(self.render_source(theme, window, cx)),
                    )
                    .children(self.render_sidebar(theme, cx)),
            )
            .children(self.message.clone().map(|message| {
                div()
                    .flex_none()
                    .w_full()
                    .px(px(10.0))
                    .py(px(3.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.lowered)
                    .child(message)
            }))
            .children(self.render_menu(&theme, cx))
            .children(tooltip)
            // The mouse can leave the window, or what it was pressed on.
            .children(dragging.map(|viewer| {
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let other = viewer.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                viewer.update(cx, |this, cx| this.on_drag(e, window, cx));
                            }
                        });
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                other.update(cx, |this, cx| this.on_drag_end(e, cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0()
            }))
    }
}

/// The name of a key as Emacs has it, which is how commands know them.
fn key_name(keystroke: &Keystroke) -> String {
    let keys = &keystroke.modifiers;
    let mut prefix = String::new();
    if keys.control || keys.platform {
        prefix.push_str("C-");
    }
    if keys.alt {
        prefix.push_str("M-");
    }
    let shift = if keys.shift { "S-" } else { "" };
    let special = match keystroke.key.as_str() {
        "enter" => "RET",
        "tab" => "TAB",
        "space" => "SPC",
        "backspace" => "DEL",
        "escape" => "ESC",
        "left" => "<left>",
        "right" => "<right>",
        "up" => "<up>",
        "down" => "<down>",
        "pageup" => "<prior>",
        "pagedown" => "<next>",
        "home" => "<home>",
        "end" => "<end>",
        key => {
            // What is typed depends on the keyboard.
            let typed = keystroke.key_char.clone().filter(|_| prefix.is_empty());
            let key = match typed {
                Some(typed) => typed,
                None if keys.shift => key.to_uppercase(),
                None => key.to_owned(),
            };
            return prefix + &key;
        }
    };
    format!("{prefix}{shift}{special}")
}
