//! The function list, and next to it the callers and the callees of the
//! function selected, as flame graphs.

use crate::graphs::{Boxes, paint_boxes};
use crate::paint::{SCROLL_BAR, scroll_bar};
use crate::theme::{ROW, Theme};
use crate::tree::{percent_text, titles};
use crate::viewer::{Viewer, scroll_delta};
use gpui::{
    AnyElement, Bounds, ContentMask, Context, HighlightStyle, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, StyledText, Window, canvas, div, prelude::*, px,
    uniform_list,
};
use model::CategoryId;
use model::commands::Command;
use model::flame::FlameGraph;
use model::functions::Sort;
use model::state::Selection;
use model::stats::{self, Merged};
use model::text::weight_text;
use model::view::match_ranges;
use model::{FuncId, NodeId};
use std::ops::Range;

const PERCENT: f32 = 55.0;
const TOTAL: f32 = 70.0;
const OWN: f32 = 80.0;
const ICON: f32 = 20.0;

/// The callers, or the callees, of a function.
pub struct Side {
    merged: Merged,
    pub flame: FlameGraph,
    bounds: Bounds<Pixels>,
    /// How many pixels there are between the function and what is shown.
    scrolled: f32,
}

impl Side {
    fn new(merged: Merged) -> Self {
        Side { merged, flame: FlameGraph::new(), bounds: Bounds::default(), scrolled: 0.0 }
    }

    /// The top of the row at `depth`. Callers are above the function.
    fn top(&self, callers: bool, depth: usize) -> Pixels {
        let start = ROW * depth as f32;
        match callers {
            true => self.bounds.bottom() + px(self.scrolled) - start - ROW,
            false => self.bounds.top() - px(self.scrolled) + start,
        }
    }

    fn depth_at(&self, callers: bool, y: Pixels) -> Option<usize> {
        let from_first = y - self.top(callers, 0);
        let depth = match callers {
            true => ((ROW - from_first) / ROW).ceil() - 1.0,
            false => (from_first / ROW).floor(),
        };
        (depth >= 0.0).then_some(depth as usize)
    }

    fn scroll(&mut self, pixels: f32) {
        let most = self.flame.rows.len() as f32 * ROW.as_f32() - self.bounds.size.height.as_f32();
        self.scrolled = (self.scrolled + pixels).min(most).max(0.0);
    }
}

/// The callers and the callees of a function.
pub struct Sandwich {
    pub func: FuncId,
    /// What the graphs are of: the version of the view and the samples.
    of: (u64, Selection),
    pub callers: Side,
    pub callees: Side,
    /// Whether the selected box is a caller.
    in_callers: bool,
    pub mouse: Option<Point<Pixels>>,
    scale: f32,
}

impl Sandwich {
    fn side(&self, callers: bool) -> &Side {
        if callers { &self.callers } else { &self.callees }
    }

    fn side_mut(&mut self, callers: bool) -> &mut Side {
        if callers { &mut self.callers } else { &mut self.callees }
    }

    /// The side and node at `position`.
    pub fn at(&self, position: Point<Pixels>) -> Option<(bool, NodeId)> {
        let callers = self.callers.bounds.contains(&position);
        let side = self.side(callers);
        if !side.bounds.contains(&position) {
            return None;
        }
        let depth = side.depth_at(callers, position.y)?;
        let column = ((position.x - side.bounds.left()).as_f32() * self.scale) as usize;
        Some((callers, side.flame.at(depth, column / 2)?))
    }

    /// The function of `node`, of the callers or the callees.
    pub fn func(&self, callers: bool, node: NodeId) -> FuncId {
        self.side(callers).merged.view.func(node)
    }

    /// The category of `node`, of the callers or the callees.
    pub fn category(&self, callers: bool, node: NodeId) -> CategoryId {
        self.side(callers).merged.view.category(node)
    }

    /// The weight of the samples where each callee, or the function, was
    /// running itself, with its category.
    pub fn callee_categories(&self) -> impl Iterator<Item = (f64, CategoryId)> + '_ {
        let merged = &self.callees.merged;
        let nodes = 0..merged.tree.own.len() as NodeId;
        nodes.map(move |node| (merged.tree.own[node as usize], merged.view.category(node)))
    }

    /// The weight of the samples of `node`.
    pub fn total(&self, callers: bool, node: NodeId) -> f64 {
        self.side(callers).merged.tree.total[node as usize]
    }
}

impl Viewer {
    /// List the functions of the samples shown, if they changed.
    pub fn update_functions(&mut self) {
        let of = (self.state.version(), self.state.selection().clone());
        if self.functions_of.as_ref() != Some(&of) {
            self.functions.update(&self.state, None);
            self.functions_of = Some(of);
        }
        let Some(func) = self.functions.selected() else {
            self.sandwich = None;
            return;
        };
        let of = (self.state.version(), self.state.selection().clone());
        if self.sandwich.as_ref().is_none_or(|s| s.func != func || s.of != of) {
            let (view, tree) = (&self.state.view, &self.state.tree);
            let mouse = self.sandwich.as_ref().and_then(|s| s.mouse);
            self.sandwich = Some(Sandwich {
                func,
                of,
                callers: Side::new(stats::merged_callers(view, tree, func)),
                callees: Side::new(stats::merged_callees(view, tree, func)),
                in_callers: false,
                mouse,
                scale: 1.0,
            });
        }
    }

    pub fn select_function(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.menu = None;
        self.message = None;
        self.functions.cursor.selected = index.min(self.functions.rows.len().saturating_sub(1));
        cx.notify();
    }

    fn sort_functions(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.functions.set_sort(&self.state, sort);
        self.show_selected();
        cx.notify();
    }

    pub fn render_functions(
        &mut self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.update_functions();
        let focused = self.focus.is_focused(window);
        let (total, own) = titles(self.state.profile.mode, self.state.profile.unit);
        let sort = self.functions.sort;
        let title = |id: &'static str, width: Option<f32>, text: &'static str, by: Sort| {
            let mark = if sort == by { " ▼" } else { "" };
            div()
                .id(id)
                .map(|this| match width {
                    Some(width) => this.w(px(width)).flex_none().text_right(),
                    None => this.flex_1(),
                })
                .h_full()
                .flex()
                .items_center()
                .when(width.is_some(), |this| this.justify_end())
                .px(px(5.0))
                .whitespace_nowrap()
                .hover(|this| this.bg(theme.hover))
                .child(format!("{text}{mark}"))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_functions(by, cx)))
        };
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(23.0))
            .border_b_1()
            .border_color(theme.border)
            .child(title("total", Some(PERCENT + TOTAL), total, Sort::Total))
            .child(separator())
            .child(title("own", Some(PERCENT + OWN), own, Sort::Own))
            .child(separator())
            .child(div().w(px(ICON)).flex_none())
            .child(separator())
            .child(title("name", None, "Function", Sort::Name));
        let rows = self.functions.rows.len();
        let list = self.function_list.clone();
        let body = if rows == 0 {
            self.render_empty("The function list is empty", &theme)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .capture_any_mouse_down(cx.listener(Self::on_tree_down))
                .child(
                    uniform_list(
                        "functions",
                        rows,
                        cx.processor(move |this, visible: Range<usize>, _, cx| {
                            visible.map(|i| this.render_function(i, &theme, focused, cx)).collect()
                        }),
                    )
                    .track_scroll(&self.function_list)
                    .size_full(),
                )
                .child(
                    div().absolute().top_0().right_0().h_full().w(SCROLL_BAR).child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let scrolled = -list.0.borrow().base_handle.offset().y.as_f32();
                                let content = rows as f32 * ROW.as_f32();
                                scroll_bar(bounds, content, scrolled, &theme, window);
                            },
                        )
                        .size_full(),
                    ),
                )
                .into_any_element()
        };
        let list = div()
            .w_1_2()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border)
            .child(header)
            .child(body);
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .child(list)
            // Its graphs can't show comparisons.
            .when(!self.state.tree.is_comparison(), |this| {
                this.child(self.render_sandwich(theme, cx))
            })
            .into_any_element()
    }

    fn render_function(
        &self,
        index: usize,
        theme: &Theme,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.functions.rows.get(index) else {
            return div().into_any_element();
        };
        let (func, own, total) = (row.func, row.own, row.total);
        let profile = &self.state.profile;
        let selected = index == self.functions.cursor.selected;
        let background = match (selected, focused) {
            (true, true) => theme.focused_row,
            (true, false) => theme.selected_row,
            _ if index % 2 == 1 => theme.odd_row,
            _ => theme.background,
        };
        let inverse = selected && focused;
        let cell = |width: f32, text: String| {
            div().w(px(width)).flex_none().px(px(5.0)).text_right().child(text)
        };
        let separator = || div().w(px(1.0)).h_full().flex_none().bg(theme.border);
        let weight = |weight: f64| match weight {
            0.0 => "—".to_owned(),
            weight => weight_text(weight, profile.unit),
        };
        let name = profile.funcs[func as usize].name.clone();
        let matches = self.state.filter().map_or(Vec::new(), |f| match_ranges(f, &name));
        let style = HighlightStyle {
            background_color: Some(theme.highlight),
            color: Some(theme.text),
            ..HighlightStyle::default()
        };
        let name =
            StyledText::new(name).with_highlights(matches.into_iter().map(|range| (range, style)));
        let category = profile.category(self.state.view.func_category(profile, func));
        let category = theme.box_colors(category.color, true).0;
        div()
            .id(index)
            .flex()
            .items_center()
            .w_full()
            .h(ROW)
            .bg(background)
            .text_color(if inverse { theme.focused_text } else { theme.text })
            .whitespace_nowrap()
            .child(cell(PERCENT, percent_text(self.state.percent(total))))
            .child(cell(TOTAL, weight(total)))
            .child(separator())
            .child(cell(PERCENT, percent_text(self.state.percent(own))))
            .child(cell(OWN, weight(own)))
            .child(separator())
            .child(div().w(px(ICON)).flex_none())
            .child(separator())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .pl(px(5.0))
                    .child(div().size(px(9.0)).mr(px(4.0)).flex_none().bg(category))
                    .child(name)
                    .children(profile.place(func).map(|place| {
                        div().ml(px(10.0)).opacity(if inverse { 0.9 } else { 0.6 }).child(place)
                    })),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.select_function(index, window, cx);
                    if e.click_count == 2 {
                        this.run(Command::ViewSource, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.select_function(index, window, cx);
                    this.open_menu(e.position);
                }),
            )
            .into_any_element()
    }

    fn render_sandwich(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let has_samples =
            self.sandwich.as_ref().is_some_and(|s| s.callees.merged.tree.weight > 0.0);
        if !has_samples {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(20.0))
                .text_color(theme.dim_text)
                .child(
                    "Select a function with samples in the current view to see its callers and \
                     callees.",
                )
                .into_any_element();
        }
        let section = |callers: bool, title: &'static str| {
            let (viewer, painter) = (cx.entity(), cx.entity());
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .px(px(5.0))
                        .py(px(2.0))
                        .when(!callers, |this| this.border_t_1())
                        .border_b_1()
                        .border_color(theme.border)
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    div()
                        .id(title)
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseDownEvent, window, cx| {
                                window.focus(&this.focus, cx);
                                this.menu = None;
                                this.click_sandwich(e.position, e.click_count);
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                            if let Some(sandwich) = &mut this.sandwich {
                                sandwich.mouse = Some(e.position);
                                cx.notify();
                            }
                        }))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if !hovered && let Some(sandwich) = &mut this.sandwich {
                                sandwich.mouse = None;
                                cx.notify();
                            }
                        }))
                        .on_scroll(cx.listener(move |this, e: &ScrollEvent, _, cx| {
                            let (_, dy) = scroll_delta(e);
                            if let Some(sandwich) = &mut this.sandwich {
                                sandwich.side_mut(callers).scroll(if callers { dy } else { -dy });
                                cx.notify();
                            }
                        }))
                        .child(
                            canvas(
                                move |bounds, window, cx| {
                                    let scale = window.scale_factor();
                                    viewer.update(cx, |this, _| {
                                        this.layout_side(callers, bounds, scale)
                                    })
                                },
                                move |bounds, boxes, window, cx| {
                                    let Some(boxes) = boxes else { return };
                                    window.with_content_mask(
                                        Some(ContentMask { bounds }),
                                        |window| {
                                            let viewer = painter.read(cx);
                                            let (profile, scale) = (&viewer.state.profile, boxes.1);
                                            let texts = paint_boxes(
                                                boxes.0, bounds, scale, profile, &theme, window,
                                            );
                                            for text in texts {
                                                text.paint(window, cx);
                                            }
                                        },
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(section(true, "Callers"))
            .child(section(false, "Callees"))
            .into_any_element()
    }

    /// Find the boxes of the callers, or the callees, to draw in `bounds`.
    fn layout_side(
        &mut self,
        callers: bool,
        bounds: Bounds<Pixels>,
        scale: f32,
    ) -> Option<(Vec<crate::graphs::Drawn>, f32)> {
        let sandwich = self.sandwich.as_mut()?;
        sandwich.scale = scale;
        let mouse = sandwich.mouse.filter(|_| self.menu.is_none());
        let in_callers = sandwich.in_callers;
        let side = sandwich.side_mut(callers);
        side.bounds = bounds;
        let width = (bounds.size.width.as_f32() * scale).round().max(2.0) as usize;
        side.flame.set_width(width / 2);
        side.flame.update(&side.merged);
        side.scroll(0.0);
        let mouse = mouse.filter(|mouse| bounds.contains(mouse)).and_then(|mouse| {
            let column = ((mouse.x - bounds.left()).as_f32() * scale) as usize;
            Some((side.depth_at(callers, mouse.y)?, column))
        });
        let selected = side.flame.selected.filter(|_| in_callers == callers);
        let mut boxes = Boxes::new(bounds, scale, mouse, selected);
        let first = (side.scrolled / ROW.as_f32()) as usize;
        let count = (bounds.size.height / ROW) as usize + 2;
        for depth in first..(first + count).min(side.flame.rows.len()) {
            for cell in &side.flame.rows[depth] {
                let func = side.merged.view.func(cell.node);
                let top = side.top(callers, depth);
                let columns = cell.start * 2..cell.end * 2;
                let category = self.state.profile.category(side.merged.view.category(cell.node));
                boxes.add(category.color, depth, top, columns, cell.node, func);
            }
        }
        Some((boxes.drawn, scale))
    }

    /// Select the box at `position`, and on a double click, its function.
    fn click_sandwich(&mut self, position: Point<Pixels>, count: usize) {
        let Some(sandwich) = &mut self.sandwich else { return };
        let Some((callers, node)) = sandwich.at(position) else { return };
        sandwich.in_callers = callers;
        sandwich.side_mut(callers).flame.selected = Some(node);
        if count == 2 {
            let func = sandwich.func(callers, node);
            self.functions.select(Some(func));
            self.show_selected();
        }
    }
}
