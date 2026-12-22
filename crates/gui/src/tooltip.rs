//! What appears next to the mouse when it is on a box.

use crate::graphs::Hovered;
use crate::theme::Theme;
use crate::timeline::Spot;
use crate::tree::percent_text;
use crate::viewer::{Tab, Viewer};
use gpui::{
    AnyElement, Bounds, Div, Hsla, Pixels, Point, Window, anchored, deferred, div, point,
    prelude::*, px, size,
};
use model::CategoryId;
use model::text::{brief_length, bytes_text, unit_name, weight_text};
use model::{CounterKind, CounterUnit};
use model::{NodeId, Unit};

/// How far from the mouse it is.
const OFFSET: f32 = 11.0;
const METER: f32 = 150.0;
/// The most that a screenshot takes either way.
const SHOT: f32 = 350.0;

/// What the samples of a call node were running.
#[derive(Debug, Clone, PartialEq)]
pub struct Breakdown {
    node: NodeId,
    pub total: f64,
    pub own: f64,
    /// The total of each category that has some.
    pub categories: Vec<(CategoryId, f64)>,
}

impl Viewer {
    /// The samples of `node`, by category.
    pub fn breakdown(&mut self, node: NodeId) -> &Breakdown {
        if self.breakdown.as_ref().is_none_or(|breakdown| breakdown.node != node) {
            let (view, tree) = (&self.state.view, &self.state.tree);
            let below = self.state.nodes_below(&view.nodes.items(node), false);
            let mut totals = vec![0.0; self.state.profile.category_count()];
            for (id, _) in below.iter().enumerate().filter(|(_, below)| **below) {
                totals[view.category(id as NodeId) as usize] += tree.own[id];
            }
            let categories = totals.into_iter().enumerate().map(|(c, w)| (c as CategoryId, w));
            self.breakdown = Some(Breakdown {
                node,
                total: tree.total[node as usize],
                own: tree.own[node as usize],
                categories: categories.filter(|(_, total)| *total > 0.0).collect(),
            });
        }
        self.breakdown.as_ref().unwrap()
    }

    /// The tooltip of what the mouse is on.
    pub fn render_tooltip(&mut self, theme: &Theme, window: &Window) -> Option<AnyElement> {
        if self.drag.is_some() || self.menu.is_some() {
            return None;
        }
        if let Some(tooltip) = self.screenshot_tooltip(theme, window) {
            return Some(tooltip);
        }
        if let Some(tooltip) = self.sample_tooltip(theme, window) {
            return Some(tooltip);
        }
        if let Some(tooltip) = self.counter_tooltip(theme, window) {
            return Some(tooltip);
        }
        let full = &self.state.profile.range;
        let request = self.timeline.mouse.and_then(|mouse| self.timeline.request_at(full, mouse));
        if let (Some(request), Some(mouse)) =
            (request.filter(|_| self.drag.is_none()), self.timeline.mouse)
        {
            let (amount, name, details) = self.marker_details(request);
            let header = header(amount, None, name, theme);
            return Some(frame(mouse, header, None, details, theme, window));
        }
        if let Some((mouse, amount, name, details)) = self.marker_tooltip() {
            let header = header(amount, None, name, theme);
            return Some(frame(mouse, header, None, details, theme, window));
        }
        let (mouse, func, category, amount, meters) = match self.tab {
            Tab::FunctionList => {
                let sandwich = self.sandwich.as_ref()?;
                let mouse = sandwich.mouse?;
                let (callers, node) = sandwich.at(mouse)?;
                let total = sandwich.total(callers, node);
                let func = sandwich.func(callers, node);
                let category = sandwich.category(callers, node);
                (mouse, func, category, percent_text(self.state.percent(total)), None)
            }
            Tab::FlameGraph | Tab::StackChart => {
                let mouse = self.graphs.mouse?;
                let Hovered { node, span } = self.hovered(mouse)?;
                let total = self.state.tree.total[node as usize];
                let amount = match &span {
                    Some(span) => brief_length(span.end - span.start),
                    None => percent_text(self.state.percent(total)),
                };
                // The stack chart is about one call, and not about all of its node.
                let meters = span.is_none().then(|| {
                    let breakdown = self.breakdown(node).clone();
                    self.render_meters(&breakdown, theme)
                });
                let category = self.state.view.category(node);
                (mouse, self.state.view.func(node), category, amount, meters)
            }
            _ => return None,
        };
        let profile = &self.state.profile;
        let function = &profile.funcs[func as usize];
        let file = function.file.as_ref().map(|file| match function.line {
            Some(line) => format!("{file}:{line}"),
            None => file.clone(),
        });
        let mut group_label = profile.group_label.clone();
        if let Some(first) = group_label.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let category = profile.category(category);
        let mut details = vec![("Category".to_owned(), category.name.clone())];
        details.extend(file.map(|file| ("File".to_owned(), file)));
        details.extend(function.group.clone().map(|group| (group_label, group)));
        let swatch = theme.box_colors(category.color, true).0;
        let header = header(amount, Some(swatch), function.name.clone(), theme);
        Some(frame(mouse, header, meters, details, theme, window))
    }

    /// The thread and sample that the mouse is on in the timeline.
    pub fn hovered_sample(&self) -> Option<(usize, usize)> {
        let mouse = self.timeline.mouse.filter(|_| self.drag.is_none())?;
        let full = &self.state.profile.range;
        let Spot::Graph(track) = self.timeline.spot(full, mouse) else { return None };
        if !self.timeline.in_graph(track, mouse.y) {
            return None;
        }
        if !self.timeline.tracks[track].of_samples() {
            return None;
        }
        let thread = self.timeline.tracks[track].thread;
        let samples = &self.state.profile.threads[thread];
        let i = samples.sample_at(self.timeline.time_at(full, mouse.x))?;
        samples.stacks[i].is_some().then_some((thread, i))
    }

    /// The tooltip of the sample under the mouse in the timeline: when it was,
    /// and its stack.
    /// The screenshot that the mouse is on, larger.
    fn screenshot_tooltip(&self, theme: &Theme, window: &Window) -> Option<AnyElement> {
        let mouse = self.timeline.mouse?;
        let full = &self.state.profile.range;
        let shot = self.timeline.screenshot_at(full, mouse)?;
        let image = self.timeline.image(shot)?;
        let pixels = image.size(0);
        let (width, height) = (pixels.width.0 as f32, pixels.height.0.max(1) as f32);
        let scale = (SHOT / width).min(SHOT / height);
        let time = brief_length(self.timeline.shot_time(shot) - full.start);
        let header = header(time, None, "Screenshot".into(), theme);
        let picture =
            div().pt(px(7.0)).child(gpui::img(image).w(px(width * scale)).h(px(height * scale)));
        Some(frame(mouse, header, Some(picture), Vec::new(), theme, window))
    }

    /// The value of the counter that the mouse is on, as the Firefox
    /// Profiler shows it: memory from the least in the graph, and CPU as a
    /// share of the most.
    fn counter_tooltip(&self, theme: &Theme, window: &Window) -> Option<AnyElement> {
        let mouse = self.timeline.mouse.filter(|_| self.drag.is_none())?;
        let profile = &self.state.profile;
        let (counter, i) = self.timeline.counter_sample(&profile.range, mouse)?;
        let c = &profile.counters[counter];
        let interval = profile.interval.unwrap_or(1.0);
        let values = c.values(interval);
        let (least, most) = c.scale(&values, &self.timeline.range(&profile.range));
        let amount = |value: f64| match c.unit {
            CounterUnit::Bytes => bytes_text(value),
            CounterUnit::Percent => format!("{:.0}%", value * 100.0),
            CounterUnit::Number => format!("{value:.0}"),
        };
        let mut details = Vec::new();
        let value = match c.kind {
            CounterKind::Accumulated => {
                details.push(("Range in graph".to_owned(), amount(most - least)));
                amount(values[i] - least)
            }
            CounterKind::Rate if c.unit == CounterUnit::Percent => {
                amount(if most > 0.0 { values[i] / most } else { 0.0 })
            }
            CounterKind::Rate => format!("{}/ms", amount(values[i])),
        };
        if let Some(number) = c.numbers.as_ref().and_then(|numbers| numbers.get(i)) {
            details.push(("Operations".to_owned(), format!("{number:.0} since the last sample")));
        }
        details.push(("Time".to_owned(), brief_length(c.times[i] - profile.range.start)));
        details.push(("Thread".to_owned(), profile.threads[c.thread].name.clone()));
        details.extend(c.description.clone().map(|d| ("Description".to_owned(), d)));
        let swatch = theme.category(c.color, true);
        let header = header(value, Some(swatch), c.name.clone(), theme);
        Some(frame(mouse, header, None, details, theme, window))
    }

    fn sample_tooltip(&self, theme: &Theme, window: &Window) -> Option<AnyElement> {
        let mouse = self.timeline.mouse?;
        let (thread, i) = self.hovered_sample()?;
        let profile = &self.state.profile;
        let full = &profile.range;
        let thread = &profile.threads[thread];
        let node = self.state.view.node(thread.stacks[i])?;
        let view = &self.state.view;
        let nodes = view.nodes.paths(node);
        let funcs = view.nodes.items(node);
        let leaf = &profile.funcs[*funcs.last()? as usize];
        let category = |node: NodeId| profile.category(view.category(node));
        let swatch = theme.box_colors(category(node).color, true).0;
        let amount = brief_length(thread.times[i] - full.start);
        let header = header(amount, Some(swatch), leaf.name.clone(), theme);
        const MOST: usize = 30;
        let lines = funcs.iter().zip(&nodes).rev().take(MOST).map(|(&func, &node)| {
            let color = theme.box_colors(category(node).color, true).0;
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().flex_none().size(px(8.0)).bg(color))
                .child(div().min_w_0().truncate().child(self.state.label(func).to_owned()))
        });
        let more = funcs.len().saturating_sub(MOST);
        let stack = div()
            .py(px(5.0))
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_color(theme.dim_text).child("Stack:"))
            .children(lines)
            .when(more > 0, |this| {
                this.child(div().text_color(theme.dim_text).child(format!("and {more} more")))
            });
        let details = vec![
            ("Thread".to_owned(), thread.name.clone()),
            ("Category".to_owned(), category(node).name.clone()),
        ];
        Some(frame(mouse, header, Some(stack), details, theme, window))
    }

    fn render_meters(&self, breakdown: &Breakdown, theme: &Theme) -> Div {
        let unit = self.state.profile.unit;
        let weight = |weight: f64| match (weight, unit) {
            (0.0, _) => "—".to_owned(),
            (_, Unit::Milliseconds) => format!("{}ms", weight_text(weight, unit)),
            _ => format!("{} {}", weight_text(weight, unit), unit_name(unit)),
        };
        // The samples where the function itself was running are all of its kind.
        let own_category = self.state.view.category(breakdown.node);
        let own = |category| if category == own_category { breakdown.own } else { 0.0 };
        let profile = &self.state.profile;
        let mut rows = vec![("Overall".to_owned(), theme.sample, breakdown.total, breakdown.own)];
        rows.extend(breakdown.categories.iter().map(|&(category, total)| {
            let color = theme.box_colors(profile.category(category).color, true).0;
            (profile.category(category).name.clone(), color, total, own(category))
        }));
        let meter =
            |value: f64, color: Hsla| {
                let share = (value / breakdown.total).clamp(0.0, 1.0) as f32;
                let bar = div().h_full().w(px(METER * share)).bg(color);
                div().w_full().h(px(4.0)).bg(theme.hover).child(
                    bar.when(value > 0.0, |this| this.border_r_1().border_color(theme.dim_text)),
                )
            };
        let row = || div().h(px(19.0)).flex().items_center().whitespace_nowrap();
        // By column, for each to be as wide as it needs.
        let column = |title: &'static str, cells: Vec<AnyElement>| {
            div()
                .flex_none()
                .child(row().justify_end().text_color(theme.dim_text).child(title))
                .children(cells.into_iter().map(|cell| row().justify_end().child(cell)))
        };
        let text = |text: String| div().child(text).into_any_element();
        let names = rows
            .iter()
            .map(|row| div().text_color(theme.dim_text).child(row.0.clone()).into_any_element());
        let meters = rows.iter().map(|&(_, color, total, own)| {
            div()
                .w(px(METER))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(meter(total, color))
                .child(meter(own, color))
                .into_any_element()
        });
        div()
            .flex()
            .gap(px(8.0))
            .pb(px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(column("", names.collect()))
            .child(column("", meters.collect()))
            .child(column("Running", rows.iter().map(|row| text(weight(row.2))).collect()))
            .child(column("Self", rows.iter().map(|row| text(weight(row.3))).collect()))
    }
}

/// The first line of a tooltip: an amount, a color and a name.
fn header(amount: String, swatch: Option<Hsla>, name: String, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .pb(px(7.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(12.0))
        .child(
            div()
                .flex_none()
                .text_color(theme.dim_text)
                .font_weight(gpui::FontWeight::BOLD)
                .child(amount),
        )
        .children(swatch.map(|swatch| {
            div().flex_none().size(px(10.0)).border_1().border_color(theme.arrow).bg(swatch)
        }))
        .child(div().min_w_0().truncate().child(name))
}

/// A tooltip next to `mouse`, with `details` below the rest.
fn frame(
    mouse: Point<Pixels>,
    header: Div,
    middle: Option<Div>,
    details: Vec<(String, String)>,
    theme: &Theme,
    window: &Window,
) -> AnyElement {
    let labels = details.iter().map(|(label, _)| format!("{label}:"));
    let labels: Vec<_> = labels.collect();
    let details = div()
        .flex()
        .gap(px(5.0))
        .pt(px(5.0))
        .child(
            div()
                .flex_none()
                .text_right()
                .text_color(theme.dim_text)
                .children(labels.into_iter().map(|label| div().child(label))),
        )
        .child(
            div()
                .min_w_0()
                .children(details.into_iter().map(|(_, text)| div().truncate().child(text))),
        );
    let content = div()
        .max_w(px((window.viewport_size().width.as_f32() - 16.0).min(600.0)))
        .p(px(8.0))
        .border_1()
        .border_color(theme.menu_border)
        .bg(theme.menu)
        .shadow_md()
        .child(header)
        .children(middle)
        .child(details);
    let around = Bounds::new(
        mouse - point(px(OFFSET), px(OFFSET)),
        size(px(OFFSET * 2.0), px(OFFSET * 2.0)),
    );
    let place = anchored()
        .attach(around, gpui::Anchor::BottomRight)
        .snap_to_window_with_margin(px(8.0))
        .child(content);
    deferred(place).with_priority(1).into_any_element()
}
