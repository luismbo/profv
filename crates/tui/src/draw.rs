//! Drawing the views. Colors are those of the terminal, to suit any theme.

use crate::app::{App, Ask, Panel};
use crate::sandwich::Sandwich;
use crate::tables::{Callers, Picker, Relation};
use crate::timeline::ticks;
use model::commands::{Command, Group, Place};
use model::cursor::Cursor;
use model::functions::Sort;
use model::layout::activity;
use model::markers::{self, Lane};
use model::stats::neighbors;
use model::text::{count_text, time_text, unit_name};
use model::{FuncId, Kind, Marker, Profile};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::ops::Range;

const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
const DIM: Style = Style::new().add_modifier(Modifier::DIM);
const KEY: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
const BAR: Style = Style::new().add_modifier(Modifier::REVERSED);
const SELECTED: Style = Style::new().add_modifier(Modifier::REVERSED);

/// The width of the columns before names in the call tree.
const TREE_COLUMNS: usize = 29;

impl App {
    pub fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        self.apply_selection();
        let trail = self.trail();
        let panel = self.panel_lines(area);
        // Leave room for the view.
        let rows = (self.timeline.order.len() as u16).min(6).min(area.height / 4);
        let strip = if self.timeline.open && rows > 0 { rows + 2 } else { 0 };
        let [title, steps, strip, header, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(trail.is_some() as u16),
            Constraint::Length(strip),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(panel.len().max(1) as u16),
        ])
        .areas(area);
        self.body = body;
        self.draw_timeline(frame, strip);
        let plot = self.timeline.plot.width > 0;
        self.margin = match self.place {
            Place::MarkerChart => self.left_width(area.width),
            Place::StackChart if plot => self.left_width(area.width),
            _ => 0,
        };
        let width = (body.width as usize).saturating_sub(self.margin);
        if self.place == Place::StackChart {
            self.stack.set_width(width);
            self.update_stack_chart();
            let lanes = self.lanes_above();
            self.stack.scroll(body.height as usize - lanes);
        } else if self.place == Place::MarkerChart {
            self.markers.scroll(body.height as usize);
        } else if self.place == Place::FlameGraph {
            self.flame.set_width(body.width as usize);
            self.flame.update(&self.state);
            self.flame.scroll(&self.state, body.height as usize);
        } else if let Some(graphs) = self.graphs() {
            graphs.set_size(body.width as usize, body.height as usize);
        } else {
            let (cursor, count) = self.cursor();
            cursor.scroll(count, body.height as usize);
        }

        let name = match self.place {
            Place::FunctionList => "Function list",
            Place::FlameGraph => "Flame graph",
            Place::StackChart => "Stack chart",
            Place::MarkerChart => "Marker chart",
            Place::MarkerTable => "Markers",
            Place::Callers => "Callers and callees",
            Place::Source => "Source",
            _ if self.tree.is_inverted() => "Inverted call tree",
            _ => "Call tree",
        };
        let text = match self.place {
            Place::StackChart => {
                let thread = &self.state.profile.threads[self.chart_thread()].name;
                let filter = self.state.selection().range.is_some() || trail.is_some();
                format!(" {name} of {thread:?}{}", if filter { ", in part" } else { "" })
            }
            Place::MarkerChart | Place::MarkerTable => {
                let (shown, all) = (self.markers.rows.len(), self.state.profile.markers.len());
                let count = if shown == all {
                    count_text(all, "marker")
                } else {
                    format!("{shown} of {}", count_text(all, "marker"))
                };
                let selection = self.state.selection().text(&self.state.profile);
                format!(" {name}: {count}, {selection}")
            }
            Place::Source => {
                let source = self.source.as_ref().expect("the view has a function");
                let listing = &source.listing;
                let func = &self.state.profile.funcs[listing.func as usize];
                let (what, file) = match source.shown_assembly() {
                    Some(code) => {
                        let library =
                            func.library.map(|l| &self.state.profile.libraries[l as usize]);
                        let file = match (&code.path, library) {
                            (Some(path), _) => path.display().to_string(),
                            (None, Some(library)) => library.path.clone(),
                            (None, None) => "no binary".into(),
                        };
                        ("Assembly", file)
                    }
                    None => {
                        let file = match &listing.path {
                            Some(path) => path.display().to_string(),
                            None => func.file.clone().unwrap_or_else(|| "no file".into()),
                        };
                        ("Source", file)
                    }
                };
                let weight = self.state.weight_text(listing.annotation.total);
                let percent = self.state.percent(listing.annotation.total);
                format!(
                    " {what} of {} in {file}: {weight} ({percent:.1}%) of {}",
                    self.state.label(listing.func),
                    self.state.summary()
                )
            }
            _ => format!(" {name}: {}", self.state.summary()),
        };
        frame.render_widget(Paragraph::new(text).style(BAR.patch(BOLD)), title);
        if let Some(trail) = trail {
            frame.render_widget(trail, steps);
        }
        let (columns, rows) = match self.place {
            Place::FunctionList => self.function_rows(),
            Place::FlameGraph => self.flame_rows(),
            Place::StackChart => self.stack_rows(width),
            Place::MarkerChart => self.marker_lanes(width),
            Place::MarkerTable => self.marker_rows(),
            Place::Callers => self.caller_rows(),
            Place::Source => self.source_rows(),
            _ => self.tree_rows(),
        };
        frame.render_widget(Paragraph::new(columns).style(BOLD), header);
        let empty = rows.is_empty();
        frame.render_widget(Paragraph::new(rows), body);
        if empty {
            let searching = self.place == Place::FunctionList && self.search.is_some();
            let text = if matches!(self.place, Place::MarkerChart | Place::MarkerTable) {
                " No markers in the time, threads and search shown"
            } else if searching && self.state.tree.weight > 0.0 {
                " No function matches the search: s changes it"
            } else {
                " Nothing to show"
            };
            frame.render_widget(Paragraph::new(text).style(DIM), body);
        }
        self.draw_bottom(frame, bottom, panel);
    }

    /// The columns for names before what shows time, in `width`.
    fn left_width(&self, width: u16) -> usize {
        let threads = self.state.profile.threads.iter().map(|t| t.name.as_str());
        let lanes = self.markers.lanes.iter().map(|lane| lane.title.as_str());
        let lanes = lanes.filter(|_| self.place == Place::MarkerChart);
        let longest = threads.chain(lanes).map(|name| Line::raw(name).width()).max();
        (longest.unwrap_or(0) + 2).min(width as usize / 4).max(1)
    }

    fn draw_timeline(&mut self, frame: &mut Frame, area: Rect) {
        (self.timeline.names, self.timeline.plot) = Default::default();
        if area.height < 3 {
            return;
        }
        let left = self.left_width(area.width) as u16;
        let profile = &self.state.profile;
        let [info, axis, rows] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)])
                .areas(area);
        let [names, plot] =
            Layout::horizontal([Constraint::Length(left), Constraint::Min(1)]).areas(rows);
        let timeline = &mut self.timeline;
        (timeline.names, timeline.plot) = (names, plot);
        timeline.set_columns(plot.width as usize);
        let mut cursor = Cursor { selected: timeline.row, top: timeline.top };
        cursor.scroll(timeline.order.len(), rows.height as usize);
        timeline.top = cursor.top;

        let range = timeline.range(profile);
        let buffer = frame.buffer_mut();
        for (column, label) in ticks(&range, plot.width as usize) {
            let room = plot.width as usize - column;
            // Not a part of it, which could be taken for another time.
            if label.chars().count() < room {
                let x = plot.x + column as u16;
                buffer.set_stringn(x, axis.y, format!("╷{label}"), room, DIM);
            }
        }
        let selected = timeline.selected_columns(profile);
        let (focused, spot, at, top) =
            (timeline.focused, timeline.spot, (timeline.row, timeline.column), timeline.top);
        let order = timeline.order.clone();
        let usage = timeline.usage(profile);
        for y in 0..rows.height as usize {
            let Some(&thread) = order.get(top + y) else { break };
            let shown = self.state.selection().threads.contains(&thread);
            let line = rows.y + y as u16;
            let style = match top + y == at.0 && focused {
                true => SELECTED,
                false if shown => Style::new(),
                false => DIM,
            };
            let name = fit(&profile.threads[thread].name, left as usize - 1);
            buffer.set_stringn(names.x, line, name, left as usize - 1, style);
            for (x, share) in usage.threads[top + y].iter().enumerate() {
                let bars = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
                // Any use is more than none.
                let bar = bars[(share * 7.0).ceil() as usize];
                // Most of it can be lost in one column.
                let paused = usage.pauses[x] >= 0.25;
                let mut style = Style::new().fg(if paused { Color::Magenta } else { Color::Green });
                if !shown {
                    style = style.patch(DIM);
                }
                if selected.contains(&x) {
                    style = style.bg(Color::DarkGray);
                }
                if (top + y, x) == at && (focused || spot) {
                    style = Style::new().fg(Color::Black).bg(Color::Yellow);
                }
                buffer.set_string(plot.x + x as u16, line, bar, style);
            }
        }
        let text = self.timeline_text();
        let style = if focused { BAR } else { BOLD };
        frame.render_widget(Paragraph::new(text).style(style), info);
    }

    /// What the timeline has at the cursor, and what is selected.
    fn timeline_text(&self) -> String {
        let (state, timeline) = (&self.state, &self.timeline);
        let profile = &state.profile;
        let thread = &profile.threads[timeline.thread()];
        let mut text = " Timeline".to_owned();
        if let Some(selection) = &timeline.selection {
            let usage = activity(profile, thread, selection, 1)[0];
            text.push_str(&format!(
                " · selected {} to {} ({}), {} used {:.0}% of a CPU",
                time_text(selection.start),
                time_text(selection.end),
                time_text(selection.end - selection.start),
                thread.name,
                100.0 * usage,
            ));
        }
        if timeline.spot {
            let time = timeline.time(profile);
            let running = match (timeline.node(state), thread.sample_at(time)) {
                (Some(node), _) => state.label(state.view.func(node)),
                (None, Some(i)) if thread.stacks[i].is_some() => "(not shown)",
                _ => "(idle)",
            };
            text.push_str(&format!(" · at {}: {running}", time_text(time)));
        }
        text
    }

    /// The rows of the view to draw, as indices.
    fn visible(&mut self) -> std::ops::Range<usize> {
        let height = self.body.height as usize;
        let (cursor, count) = self.cursor();
        cursor.top..count.min(cursor.top + height)
    }

    fn name_style(&self, func: FuncId) -> Style {
        if self.matching.get(func as usize) == Some(&true) {
            return Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
        }
        match self.state.profile.funcs[func as usize].kind {
            Kind::Code => Style::new(),
            Kind::Foreign => Style::new().fg(Color::Blue),
            Kind::Assembly => Style::new().fg(Color::Cyan),
            Kind::Gc => Style::new().fg(Color::Magenta),
            Kind::Unknown => DIM,
            Kind::Group => Style::new().fg(Color::Green),
        }
    }

    /// A row with `numbers` before `name`.
    fn row(
        &self,
        selected: bool,
        numbers: String,
        indent: &str,
        name: Span<'static>,
    ) -> Line<'static> {
        let line = Line::from(vec![numbers.into(), Span::raw(indent.to_owned()), name]);
        if selected { line.style(SELECTED) } else { line }
    }

    fn tree_rows(&mut self) -> (String, Vec<Line<'static>>) {
        let visible = self.visible();
        let selected = self.tree.cursor.selected;
        let width = (self.body.width as usize).saturating_sub(TREE_COLUMNS);
        // Shift a deep tree to show the selected function.
        let shift = self.tree.selected().map_or(0, |row| {
            let name = self.state.label(row.func).chars().count();
            (2 * row.depth + 2 + name).saturating_sub(width).min(2 * row.depth)
        });
        let rows = visible.map(|i| {
            let row = &self.tree.rows[i];
            let own = if row.own == 0.0 { "-".into() } else { self.state.weight_text(row.own) };
            let numbers = format!(
                "{:>10} {:>5.1}% {own:>10} ",
                self.state.weight_text(row.total),
                self.state.percent(row.total),
            );
            let mark = match (row.expandable, row.expanded) {
                (false, _) => "  ",
                (_, true) => "▾ ",
                (_, false) => "▸ ",
            };
            let label = self.state.label(row.func);
            let mut indent = format!("{}{mark}", "  ".repeat(row.depth));
            let mut name = label.to_owned();
            if shift > 0 {
                // It takes the place of what is cut.
                let cut = indent.chars().count().min(shift + 1);
                let rest = shift + 1 - cut;
                indent = format!("‹{}", indent.chars().skip(cut).collect::<String>());
                name = label.chars().skip(rest).collect();
            }
            self.row(i == selected, numbers, &indent, Span::styled(name, self.name_style(row.func)))
        });
        let rows = rows.collect();
        (format!("{:>10} {:>6} {:>10}   Function", "Total", "%", "Self"), rows)
    }

    /// The boxes of the flame graph, below what is selected.
    fn flame_rows(&mut self) -> (String, Vec<Line<'static>>) {
        let height = self.body.height as usize;
        let state = &self.state;
        let Some(selected) = self.flame.selected else { return (String::new(), Vec::new()) };
        let (own, total) = (state.tree.own[selected as usize], state.tree.total[selected as usize]);
        let details = format!(
            " {} {:.1}%, self {} {:.1}%  {}",
            state.weight_text(total),
            state.percent(total),
            state.weight_text(own),
            state.percent(own),
            state.label(state.view.func(selected)),
        );
        let lines = (0..height).map(|line| {
            let depth = self.flame.depth_of_line(line, height);
            let cells = self.flame.rows.get(depth).into_iter().flatten();
            self.boxes(
                0,
                cells.map(|cell| {
                    let selected = Some(cell.node) == self.flame.selected;
                    (cell.start..cell.end, state.view.func(cell.node), cell.several, selected)
                }),
            )
        });
        (details, lines.collect())
    }

    /// A row of boxes after `margin`, from the columns and function of each,
    /// whether it stands for several, and whether it is selected.
    fn boxes(
        &self,
        margin: usize,
        cells: impl Iterator<Item = (Range<usize>, FuncId, bool, bool)>,
    ) -> Line<'static> {
        let mut spans = vec![Span::raw(" ".repeat(margin))];
        let mut column = 0;
        let mut last_color = None;
        for (columns, func, several, selected) in cells {
            let mut color = self.box_color(func, several);
            if columns.start > column {
                spans.push(Span::raw(" ".repeat(columns.start - column)));
            } else if last_color == Some(color.0) {
                // Set it apart from the one next to it.
                color.0 = color.1;
            }
            last_color = Some(color.0);
            column = columns.end;
            let text = fit(self.state.label(func), columns.len());
            spans.push(Span::styled(text, box_style(color.0, selected)));
        }
        spans.into()
    }

    /// The boxes of the stack chart, below markers and what is selected.
    fn stack_rows(&mut self, width: usize) -> (String, Vec<Line<'static>>) {
        let Some((node, span)) = self.stack.node().zip(self.stack.span()) else {
            return (String::new(), Vec::new());
        };
        let details = format!(
            " {} at {}  {}",
            time_text(span.end - span.start),
            time_text(span.start),
            self.state.label(self.state.view.func(node)),
        );
        let above = self.lanes_above();
        let lanes = markers::lanes_of_thread(&self.state, self.chart_thread());
        let lanes = lanes.iter().take(above);
        let mut lines: Vec<_> =
            lanes.map(|lane| self.marker_boxes(String::new(), lane, width, None)).collect();
        let depths = self.stack.top..self.stack.depths();
        lines.extend(depths.take(self.body.height as usize - above).map(|depth| {
            let cells = self.stack.cells(depth).into_iter();
            self.boxes(
                self.margin,
                cells.map(|cell| {
                    let selected = self.stack.is_selected(depth, &cell);
                    (cell.start..cell.end, self.state.view.func(cell.node), false, selected)
                }),
            )
        }));
        (details, lines)
    }

    /// The boxes of a lane of markers, after its title.
    fn marker_boxes(
        &self,
        title: String,
        lane: &Lane,
        width: usize,
        selected: Option<usize>,
    ) -> Line<'static> {
        let title = match self.margin {
            0 => String::new(),
            margin => fit(&title, margin - 1) + " ",
        };
        let mut spans = vec![Span::raw(title)];
        let mut column = 0;
        let mut shaded = false;
        let profile = &self.state.profile;
        if width == 0 {
            return spans.into();
        }
        for (columns, i) in markers::cells(profile, lane, &self.chart_range(), width, selected) {
            let marker = &profile.markers[i];
            let gap = columns.start > column;
            if gap {
                spans.push(Span::raw(" ".repeat(columns.start - column)));
            }
            // Set those next to each other apart.
            shaded = !gap && !shaded;
            column = columns.end;
            let color = marker_color(marker.kind) - if shaded { 36 } else { 0 };
            let text =
                markers::text(marker, lane.title.is_empty() && self.place == Place::StackChart);
            let style = box_style(color, selected == Some(i));
            spans.push(Span::styled(fit(&text, columns.len()), style));
        }
        spans.into()
    }

    /// The marker chart, below what is selected.
    fn marker_lanes(&mut self, width: usize) -> (String, Vec<Line<'static>>) {
        let selected = self.markers.selected();
        let Some(i) = selected else { return (String::new(), Vec::new()) };
        let profile = &self.state.profile;
        let marker = &profile.markers[i];
        let thread = marker.thread.map_or("every thread", |t| &profile.threads[t].name);
        let details = format!(
            " {} at {}, {thread}  {}",
            marker_length(profile, marker),
            time_text(marker.start),
            markers::text(marker, true),
        );
        let lanes = self.markers.lanes.iter().skip(self.markers.top);
        let lines = lanes
            .take(self.body.height as usize)
            .map(|lane| self.marker_boxes(lane.title.clone(), lane, width, selected));
        (details, lines.collect())
    }

    fn marker_rows(&mut self) -> (String, Vec<Line<'static>>) {
        let visible = self.visible();
        let profile = &self.state.profile;
        let rows = visible.map(|i| {
            let marker = &profile.markers[self.markers.rows[i]];
            let numbers =
                format!("{:>12} {:>12}  ", time_text(marker.start), marker_length(profile, marker));
            let thread = marker.thread.map(|t| format!("  [{}]", profile.threads[t].name));
            let mut line = self.row(
                i == self.markers.cursor.selected,
                numbers,
                "",
                Span::raw(markers::text(marker, true)),
            );
            line.spans.push(Span::styled(thread.unwrap_or_default(), DIM));
            line
        });
        let rows = rows.collect();
        let mark = |sort, name| {
            if self.markers.sort == sort { format!("▾{name}") } else { String::from(name) }
        };
        let (start, length, name) = (
            mark(markers::Sort::Start, "Start"),
            mark(markers::Sort::Duration, "Duration"),
            mark(markers::Sort::Name, "Marker"),
        );
        (format!("{start:>12} {length:>12}  {name}"), rows)
    }

    /// The color of a box, of the 256 that terminals have, and another to use
    /// next to one of the same color.
    fn box_color(&self, func: FuncId, several: bool) -> (u8, u8) {
        const GREY: &[u8] = &[250, 247];
        let searched = self.matching.get(func as usize);
        let profile = &self.state.profile;
        // By the profiler's categories, if it has them.
        let category = (!profile.categories.is_empty())
            .then(|| profile.category(self.state.view.func_category(profile, func)).color);
        let colors: &[u8] = match profile.funcs[func as usize].kind {
            _ if several || searched == Some(&false) => GREY,
            _ if category.is_some() => match category.unwrap() {
                model::Color::Yellow => &[220, 226, 228, 222],
                model::Color::Orange => &[208, 209, 215, 214],
                model::Color::Purple => &[141, 135, 177, 183],
                model::Color::Blue | model::Color::LightBlue => &[111, 117, 153, 110],
                model::Color::Green => &[114, 150, 157, 120],
                model::Color::Red | model::Color::LightRed => &[203, 210, 167, 174],
                model::Color::Brown => &[137, 173, 180],
                model::Color::Magenta => &[176, 182, 213],
                model::Color::Grey | model::Color::DarkGray | model::Color::Transparent => GREY,
            },
            Kind::Code => &[214, 220, 209, 222, 215, 179],
            Kind::Foreign => &[111, 117, 153, 110],
            Kind::Assembly => &[116, 80, 152],
            Kind::Gc => &[176, 182, 213],
            Kind::Unknown => GREY,
            Kind::Group => &[114, 150, 157],
        };
        let i = func as usize % colors.len();
        (colors[i], colors[(i + 1) % colors.len()])
    }

    fn function_rows(&mut self) -> (String, Vec<Line<'static>>) {
        let visible = self.visible();
        let selected = self.functions.cursor.selected;
        let state = &self.state;
        let rows = visible.map(|i| {
            let row = &self.functions.rows[i];
            let numbers = format!(
                "{:>10} {:>5.1}% {:>10} {:>5.1}%  ",
                state.weight_text(row.own),
                state.percent(row.own),
                state.weight_text(row.total),
                state.percent(row.total),
            );
            let name = Span::styled(state.label(row.func).to_owned(), self.name_style(row.func));
            self.row(i == selected, numbers, "", name)
        });
        let rows = rows.collect();
        let mark = |sort, name| {
            if self.functions.sort == sort { format!("▾{name}") } else { String::from(name) }
        };
        let (own, total) = (mark(Sort::Own, "Self"), mark(Sort::Total, "Total"));
        let name = mark(Sort::Name, "Function");
        (format!("{own:>10} {:>6} {total:>10} {:>6}  {name}", "%", "%"), rows)
    }

    /// The flame graphs of callers and callees, below what is selected.
    fn side_rows(&self, callers: &Callers, graphs: &Sandwich) -> (String, Vec<Line<'static>>) {
        let side = graphs.side();
        let tree = &side.merged.tree;
        let node = side.flame.selected.unwrap_or(0);
        let total = tree.total[node as usize];
        let details = format!(
            " {} {:.1}% of {}  {}",
            self.state.weight_text(total),
            100.0 * total / callers.total,
            self.state.label(callers.func),
            self.state.label(side.func(node)),
        );
        let lines = (0..self.body.height as usize).map(|line| {
            let (side, cells) = graphs.row(line);
            let cells = cells.iter().map(|cell| {
                let selected = graphs.is_selected(side, cell.node);
                (cell.start..cell.end, side.func(cell.node), cell.several, selected)
            });
            self.boxes(0, cells)
        });
        (details, lines.collect())
    }

    fn caller_rows(&mut self) -> (String, Vec<Line<'static>>) {
        if let Some(callers) = &self.callers
            && let Some(graphs) = &callers.graphs
        {
            return self.side_rows(callers, graphs);
        }
        let visible = self.visible();
        let callers = self.callers.as_ref().expect("the view has a function");
        let rows = visible.map(|i| {
            let (relation, func, weight) = callers.rows[i];
            let percent = 100.0 * weight / callers.total;
            let relation = match relation {
                Relation::Caller => "caller",
                Relation::This => "",
                Relation::Callee => "callee",
            };
            let numbers =
                format!("{:>10} {percent:>5.1}%  {relation:<8}", self.state.weight_text(weight));
            let name = match func {
                Some(func) if func == callers.func && relation.is_empty() => {
                    let style = self.name_style(func).patch(BOLD);
                    Span::styled(self.state.label(func).to_owned(), style)
                }
                Some(func) => {
                    Span::styled(self.state.label(func).to_owned(), self.name_style(func))
                }
                None => Span::styled("(nothing)", DIM),
            };
            let indent = if relation.is_empty() { "" } else { "  " };
            self.row(i == callers.cursor.selected, numbers, indent, name)
        });
        let rows = rows.collect();
        (format!("{:>10} {:>6}  {:<8}Function", "Samples", "%", ""), rows)
    }

    fn source_rows(&mut self) -> (String, Vec<Line<'static>>) {
        let visible = self.visible();
        let source = self.source.as_ref().expect("the view has a function");
        let weight = |weight: f64| {
            if weight == 0.0 { String::new() } else { self.state.weight_text(weight) }
        };
        if let Some((code, cursor)) = source.assembly.as_ref().filter(|_| source.showing_assembly) {
            let width = code
                .rows
                .iter()
                .filter_map(|r| r.address)
                .max()
                .map_or(1, |a| format!("{a:x}").len())
                + 2;
            let rows = visible.map(|i| {
                let row = &code.rows[i];
                let selected = i == cursor.selected;
                let Some(address) = row.address else {
                    let numbers = format!(
                        "{:>10} {:>10} ",
                        weight(row.weights.own),
                        weight(row.weights.total)
                    );
                    return self.row(selected, numbers, "", Span::styled(row.text.clone(), BOLD));
                };
                let line = row.source.as_deref().unwrap_or("");
                let numbers = format!(
                    "{:>10} {:>10} {:>width$} {line:>6}  ",
                    weight(row.weights.own),
                    weight(row.weights.total),
                    format!("{address:#x}"),
                );
                let style = if row.weights.total == 0.0 { DIM } else { Style::new() };
                self.row(selected, numbers, "", Span::styled(row.text.clone(), style))
            });
            let rows = rows.collect();
            let columns = format!(
                "{:>10} {:>10} {:>width$} {:>6}  Instruction",
                "Self", "Total", "Address", "Line"
            );
            return (columns, rows);
        }
        let rows = visible.map(|i| {
            let row = &source.listing.rows[i];
            let line = row.line.map_or("?".into(), |line| line.to_string());
            let numbers = format!(
                "{:>10} {:>10} {line:>6}  ",
                weight(row.weights.own),
                weight(row.weights.total)
            );
            let style = if row.weights.total == 0.0 { DIM } else { Style::new() };
            let text = Span::styled(row.text.replace('\t', "    "), style);
            self.row(i == source.cursor.selected, numbers, "", text)
        });
        let rows = rows.collect();
        (format!("{:>10} {:>10} {:>6}  Source", "Self", "Total", "Line"), rows)
    }

    /// The transforms, filter and search, if any.
    fn trail(&self) -> Option<Line<'static>> {
        let state = &self.state;
        let mut spans: Vec<Span> = Vec::new();
        for transform in state.transforms() {
            spans.push(Span::styled(" › ", DIM));
            spans.push(state.transform_text(transform).into());
        }
        let search = self.search.as_deref();
        for (name, value) in [("filter", state.filter()), ("search", search)] {
            if let Some(value) = value {
                spans.push(Span::styled(format!("  {name}: "), DIM));
                spans.push(Span::styled(value.to_owned(), Style::new().fg(Color::Yellow)));
            }
        }
        // If it doesn't fit, the last ones matter more.
        let width = self.body.width as usize;
        while width > 0 && spans.len() > 2 && Line::from(spans.clone()).width() > width {
            spans.drain(..2);
            spans[0] = Span::styled(" … › ", DIM);
        }
        (!spans.is_empty()).then(|| spans.into())
    }

    /// The lines of the panel at the bottom, if it has more than one.
    fn panel_lines(&self, area: Rect) -> Vec<Line<'static>> {
        let most = (area.height as usize).saturating_sub(4).max(1);
        let mut lines = match &self.panel {
            Some(Panel::Menu { title, groups }) => {
                let is_on = |command| match command {
                    Command::Invert => Some(self.tree.is_inverted()),
                    Command::Flip => Some(self.flame.flipped),
                    Command::ChartMarkers => Some(self.stack.markers),
                    Command::Timeline => Some(self.timeline.open),
                    Command::SideGraphs => Some(self.side_graphs),
                    _ => None,
                };
                let mut lines = vec![Line::styled(format!(" {title}"), BAR)];
                lines.extend(menu_lines(groups, self.focus(), area.width as usize, &is_on));
                if !self.message.is_empty() {
                    lines.truncate(most - 1);
                    lines.push(Line::raw(format!(" {}", self.message)));
                }
                lines
            }
            Some(Panel::Picker(picker)) => picker_lines(picker, most.min(12)),
            Some(Panel::Description(func)) => self.description(*func),
            _ => Vec::new(),
        };
        lines.truncate(most);
        lines
    }

    /// Where a function is, and what it costs.
    fn description(&self, func: FuncId) -> Vec<Line<'static>> {
        let state = &self.state;
        let found = neighbors(&state.view, &state.tree, func);
        let function = &state.profile.funcs[func as usize];
        let field = |name: &str, value: String| {
            Line::from(vec![Span::styled(format!(" {:<9}", format!("{name}:")), DIM), value.into()])
        };
        let kind = match function.kind {
            Kind::Code => "the program's code",
            Kind::Foreign => "foreign code",
            Kind::Assembly => "assembly",
            Kind::Gc => "garbage collector",
            Kind::Unknown => "unknown",
            Kind::Group => "collapsed functions",
        };
        let label = &state.profile.group_label;
        let label = label[..label.len().min(1)].to_uppercase() + label.get(1..).unwrap_or("");
        let mut lines = vec![Line::styled(format!(" {}", function.name), BAR)];
        lines.push(field("Kind", kind.into()));
        if !state.profile.categories.is_empty() {
            let category = state.view.func_category(&state.profile, func);
            lines.push(field("Category", state.profile.category(category).name.clone()));
        }
        if let Some(group) = &function.group {
            lines.push(field(&label, group.clone()));
        }
        if let Some(file) = &function.file {
            let line = function.line.map_or(String::new(), |line| format!(":{line}"));
            lines.push(field("Source", format!("{file}{line}")));
        }
        let cost = |weight| {
            let unit = unit_name(state.profile.unit);
            format!("{} {unit}, {:.1}%", state.weight_text(weight), state.percent(weight))
        };
        lines.push(field("Total", cost(found.total)));
        lines.push(field("Self", cost(found.own)));
        // The main ones, as parts of its total.
        let list = |name: &str, items: Vec<(Option<FuncId>, f64)>| {
            let mut lines = Vec::new();
            for (i, (func, weight)) in items.iter().take(4).enumerate() {
                let percent = 100.0 * weight / found.total;
                let func = func.map_or("(nothing)", |func| state.label(func));
                let name = if i == 0 { format!("{name}:") } else { String::new() };
                let text = format!("{percent:>5.1}%  {func}");
                lines.push(Line::from(vec![Span::styled(format!(" {name:<9}"), DIM), text.into()]));
            }
            lines
        };
        lines.extend(list("Callers", found.callers));
        let callees = found.callees.into_iter().map(|(func, weight)| (Some(func), weight));
        lines.extend(list("Callees", callees.collect()));
        lines
    }

    fn draw_bottom(&self, frame: &mut Frame, area: Rect, panel: Vec<Line<'static>>) {
        frame.render_widget(Clear, area);
        let (label, text) = match &self.panel {
            Some(Panel::Prompt { ask: Ask::Filter, text }) => {
                (" Show only samples with (a,b,...): ", text)
            }
            Some(Panel::Prompt { ask: Ask::Search, text }) => (" Search (a,b,...): ", text),
            Some(Panel::Prompt { ask: Ask::Export, text }) => {
                (" Export to (.json: whole profile, .folded: stacks shown): ", text)
            }
            Some(Panel::Prompt { ask: Ask::Overwrite, text }) => {
                (" That file exists. Replace it? (yes or no): ", text)
            }
            Some(Panel::Picker(picker)) => {
                let column = picker.title.len() + 3 + Line::raw(&picker.typed).width();
                frame.render_widget(Paragraph::new(panel), area);
                frame.set_cursor_position((area.x + (column as u16).min(area.width - 1), area.y));
                return;
            }
            Some(_) => return frame.render_widget(Paragraph::new(panel), area),
            None => {
                let message = format!(" {}", self.message);
                return frame.render_widget(Paragraph::new(message), area);
            }
        };
        // If it doesn't fit, show the end, where one types.
        let room = (area.width as usize).saturating_sub(label.len() + 1);
        let cut = text.chars().count().saturating_sub(room);
        let shown: String = text.chars().skip(cut).collect();
        let column = label.len() + Line::raw(&shown).width();
        let line = Line::from(vec![Span::styled(label, BOLD), shown.into()]);
        frame.render_widget(Paragraph::new(line), area);
        frame.set_cursor_position((area.x + (column as u16).min(area.width - 1), area.y));
    }
}

fn box_style(color: u8, selected: bool) -> Style {
    if selected {
        // Reversed, narrow ones would look like gaps.
        BOLD.fg(Color::Indexed(231)).bg(Color::Indexed(27))
    } else {
        Style::new().fg(Color::Indexed(16)).bg(Color::Indexed(color))
    }
}

fn marker_length(profile: &Profile, marker: &Marker) -> String {
    let times = markers::times(profile, marker);
    let unfinished = if marker.end.is_none() { "+" } else { "" };
    format!("{}{unfinished}", time_text(times.end - times.start))
}

/// `name` in exactly `width` columns. Very narrow ones are left blank.
fn fit(name: &str, width: usize) -> String {
    let mut text = String::new();
    if width >= 3 {
        let whole = Span::raw(name).width() <= width;
        let room = if whole { width } else { width - 1 };
        let mut used = 0;
        for c in name.chars() {
            used += Span::raw(c.to_string()).width();
            if used > room {
                break;
            }
            text.push(c);
        }
        if !whole {
            text.push('…');
        }
    }
    let used = Span::raw(text.as_str()).width();
    text + &" ".repeat(width - used)
}

/// A menu's groups for `place`, side by side in as many columns as fit.
fn menu_lines(
    groups: &[Group],
    place: Place,
    width: usize,
    is_on: &dyn Fn(Command) -> Option<bool>,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    // Where the groups side by side begin, and the column after them.
    let (mut top, mut column) = (0, 0);
    for group in groups.iter().filter(|g| g.place == Place::Anywhere || g.place == place) {
        let key = group.items.iter().map(|item| item.keys[0].len()).max().unwrap_or(0);
        let mut block = vec![Line::styled(format!(" {}", group.title), BOLD)];
        for item in group.items {
            let mut spans = vec![
                Span::styled(format!("  {:<key$}", item.keys[0]), KEY),
                Span::raw(format!(" {}", item.text)),
            ];
            if let Some(on) = is_on(item.command) {
                spans.push(Span::styled(if on { " [on]" } else { " [off]" }, DIM));
            }
            block.push(spans.into());
        }
        let needed = block.iter().map(Line::width).max().unwrap_or(0) + 2;
        if column > 0 && column + needed > width {
            (top, column) = (lines.len(), 0);
        }
        for (i, cells) in block.into_iter().enumerate() {
            if lines.len() == top + i {
                lines.push(Line::default());
            }
            let line = &mut lines[top + i];
            let padding = column.saturating_sub(line.width());
            line.spans.push(" ".repeat(padding).into());
            let style = cells.style;
            line.spans.extend(cells.spans.into_iter().map(|span| span.patch_style(style)));
        }
        column += needed;
    }
    lines
}

fn picker_lines(picker: &Picker, height: usize) -> Vec<Line<'static>> {
    let shown = picker.shown();
    let room = height.saturating_sub(1);
    let mut cursor = picker.cursor;
    cursor.top = cursor.selected.saturating_sub(room / 2);
    cursor.scroll(shown.len(), room);
    let mut lines = vec![Line::from(vec![
        Span::styled(format!(" {}: ", picker.title), BOLD),
        picker.typed.clone().into(),
    ])];
    for (i, (_, item)) in shown.iter().enumerate().skip(cursor.top).take(room) {
        let line = Line::raw(format!("   {item}"));
        lines.push(if i == cursor.selected { line.style(SELECTED) } else { line });
    }
    if shown.is_empty() {
        lines.push(Line::styled("   Nothing matches", DIM));
    }
    lines
}

/// The color of a marker's box, of the 256 that terminals have.
fn marker_color(kind: model::MarkerKind) -> u8 {
    match kind {
        model::MarkerKind::Gc => 176,
        model::MarkerKind::Trace => 111,
        model::MarkerKind::Network => 75,
        model::MarkerKind::Ipc => 180,
        model::MarkerKind::User => 114,
    }
}
