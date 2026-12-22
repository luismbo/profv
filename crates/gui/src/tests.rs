//! Tests that use the window as a person does, without a screen.
//!
//! With PICTURES set to a directory, `pictures` draws some there, of the
//! profile that PROFILE names.

use crate::menu::MenuKind;
use crate::timeline::{RULER, Spot};
use crate::viewer::{Tab, Viewer};
use gpui::{
    AnyWindowHandle, Entity, HeadlessAppContext, InputEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, Window,
    point, prelude::*, px, size,
};
use gpui_renderer_wgpu::CosmicTextSystem;
use model::state::{Selection, State};
use model::view::ViewOptions;
use model::{Frame, Func, Kind, Marker, MarkerKind, NodeId, Profile, Thread};
use std::path::Path;
use std::sync::Arc;

struct Screen {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    viewer: Entity<Viewer>,
}

impl Screen {
    fn new(profile: Profile, width: f32, height: f32, draw: bool) -> Self {
        let fonts = Arc::new(CosmicTextSystem::new("DejaVu Sans"));
        let mut cx = HeadlessAppContext::with_platform(fonts, Arc::new(()), move || {
            if draw { gpui_platform::current_headless_renderer() } else { Ok(None) }
        });
        let selection = Selection::first(&profile);
        let state = State::new(profile, selection, ViewOptions::default());
        let window = cx
            .open_window(size(px(width), px(height)), |window, cx| {
                cx.new(|cx| Viewer::new(state, "test".into(), window, cx))
            })
            .unwrap();
        let viewer = window.root(&mut cx).unwrap();
        let mut screen = Screen { cx, window: window.into(), viewer };
        screen.update(|window, cx| window.draw(cx).clear(cx));
        screen
    }

    /// Change something, and draw again.
    fn update<R>(&mut self, f: impl FnOnce(&mut Window, &mut gpui::App) -> R) -> R {
        let result = self.cx.update_window(self.window, |_, window, cx| f(window, cx)).unwrap();
        self.cx.run_until_parked();
        self.cx.update_window(self.window, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        result
    }

    fn read<R>(&self, f: impl FnOnce(&Viewer) -> R) -> R {
        let app = self.cx.app.borrow();
        f(self.viewer.read(&app))
    }

    fn keys(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let key = Keystroke::parse(Box::leak(key.to_owned().into_boxed_str())).unwrap();
            self.update(|window, cx| window.dispatch_keystroke(key, cx));
        }
    }

    fn event(&mut self, event: impl InputEvent) {
        let event = event.to_platform_input();
        self.update(|window, cx| window.dispatch_event(event, cx));
    }

    fn go(&mut self, position: Point<Pixels>, pressed: bool) {
        let pressed_button = pressed.then_some(MouseButton::Left);
        self.event(MouseMoveEvent { position, pressed_button, modifiers: Modifiers::default() });
    }

    fn press(&mut self, position: Point<Pixels>, button: MouseButton, modifiers: Modifiers) {
        self.go(position, false);
        self.event(MouseDownEvent {
            position,
            button,
            modifiers,
            click_count: 1,
            first_mouse: false,
        });
    }

    fn release(&mut self, position: Point<Pixels>, button: MouseButton, modifiers: Modifiers) {
        self.event(MouseUpEvent { position, button, modifiers, click_count: 1 });
    }

    fn click_with(&mut self, position: Point<Pixels>, modifiers: Modifiers) {
        self.press(position, MouseButton::Left, modifiers);
        self.release(position, MouseButton::Left, modifiers);
    }

    fn click(&mut self, position: Point<Pixels>) {
        self.click_with(position, Modifiers::default());
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.press(from, MouseButton::Left, Modifiers::default());
        let middle = point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        self.go(middle, true);
        self.go(to, true);
        self.release(to, MouseButton::Left, Modifiers::default());
    }

    /// Where `share` of the time shown is in `track`.
    fn in_track(&self, track: usize, share: f32) -> Point<Pixels> {
        self.read(|v| {
            let (b, full) = (v.timeline.bounds, &v.state.profile.range);
            let x = b.left() + px(150.0) + (b.size.width - px(165.0)) * share;
            let y = (0..b.size.height.as_f32() as i32).map(|y| b.top() + px(y as f32 + 5.0));
            let mut points = y.map(|y| point(x, y));
            points.find(|&at| v.timeline.spot(full, at) == Spot::Graph(track)).unwrap()
        })
    }

    fn in_ruler(&self, share: f32) -> Point<Pixels> {
        point(self.in_track(0, share).x, self.read(|v| v.timeline.bounds.top()) + px(8.0))
    }

    /// Where the name in row `index` of the tree is.
    fn in_row(&self, index: usize) -> Point<Pixels> {
        let bounds = self.read(|v| v.list.0.borrow().base_handle.bounds());
        point(bounds.left() + px(400.0), bounds.top() + px(index as f32 * 16.0 + 8.0))
    }

    /// The rows of the tree, indented, with the selected one marked.
    fn rows(&self) -> Vec<String> {
        self.read(|v| {
            let rows = v.tree.rows.iter().enumerate();
            rows.map(|(i, row)| {
                let mark = if i == v.tree.cursor.selected { "*" } else { "" };
                let name = v.state.label(row.func);
                format!("{}{name}{mark} {}", " ".repeat(row.depth), row.total)
            })
            .collect()
        })
    }

    /// The functions of a call node of the graph shown.
    fn path(&self, v: &Viewer, node: NodeId) -> String {
        let path = v.state.view.nodes.items(node);
        path.iter().map(|&func| v.state.label(func)).collect()
    }

    /// The middle of the first box of the functions in `path`.
    fn in_box(&self, path: &str) -> Point<Pixels> {
        self.read(|v| {
            let b = v.graphs.bounds;
            for y in (0..b.size.height.as_f32() as i32).step_by(4) {
                let at = |x: i32| b.origin + point(px(x as f32 + 0.5), px(y as f32 + 0.5));
                let is_box = |x: &i32| {
                    v.hovered(at(*x)).is_some_and(|hovered| self.path(v, hovered.node) == path)
                };
                let width = b.size.width.as_f32() as i32;
                if let Some(start) = (0..width).find(is_box) {
                    let end = (start..width).find(|x| !is_box(x)).unwrap_or(width);
                    return at((start + end) / 2);
                }
            }
            panic!("there is no box of {path}");
        })
    }

    /// The functions of the call node selected in graphs.
    fn selected(&self) -> String {
        self.read(|v| v.path.iter().map(|&func| v.state.label(func)).collect())
    }

    fn message(&self) -> String {
        self.read(|v| v.message.clone().unwrap_or_default())
    }

    fn shown(&self) -> Option<(f64, f64)> {
        self.read(|v| v.timeline.shown().map(|r| (r.start.round(), r.end.round())))
    }

    fn picture(&mut self, path: &Path) {
        let image = self.cx.capture_screenshot(self.window).unwrap();
        image.save(path).unwrap();
    }
}

/// Two threads of a process and one of another, with samples 10 ms apart whose
/// functions are letters.
fn profile() -> Profile {
    let mut p = Profile::default();
    for letter in 'a'..='e' {
        let group = Some("letters".into());
        p.funcs.push(Func { name: letter.into(), group, ..Func::default() });
        p.frames.push(Frame { func: p.frames.len() as u32, ..Frame::default() });
    }
    let threads = [
        ("main", "1", ["ab", "ab", "ab", "abc", "ad", "ad", "", "", "ae", "ae"]),
        ("worker", "1", ["b", "b", "b", "b", "b", "", "", "", "", ""]),
        ("other", "2", ["e", "ee", "e", "e", "e", "e", "e", "e", "e", "e"]),
    ];
    for (name, pid, stacks) in threads {
        let mut thread = Thread { name: name.into(), pid: Some(pid.into()), ..Thread::default() };
        for (i, stack) in stacks.iter().enumerate() {
            let items = stack.bytes().map(|b| (b - b'a') as u32);
            thread.stacks.push(p.stacks.intern_path(items));
            thread.times.push((i + 1) as f64 * 10.0);
        }
        p.threads.push(thread);
    }
    p.range = 0.0..100.0;
    p.group_label = "group".into();
    p.markers.push(Marker {
        kind: MarkerKind::Gc,
        thread: None,
        name: "GC".into(),
        start: 60.0,
        end: Some(80.0),
        details: None,
        phases: Vec::new(),
    });
    p
}

fn screen() -> Screen {
    Screen::new(profile(), 1000.0, 600.0, false)
}

#[test]
fn starts_with_the_first_thread() {
    let mut s = screen();
    assert_eq!(s.rows(), ["a* 8", " b 4", "  c 1", " d 2", " e 2"]);
    assert_eq!(s.shown(), None);
    s.keys("down left");
    assert_eq!(s.rows(), ["a 8", " b* 4", " d 2", " e 2"]);
    s.keys("left left");
    assert_eq!(s.rows(), ["a* 8"]);
    s.keys("*");
    assert_eq!(s.rows().len(), 5);
    // Not a main thread that mostly waits for others.
    let mut p = profile();
    for stack in &mut p.threads[0].stacks[1..] {
        *stack = None;
    }
    let s = Screen::new(p, 1000.0, 600.0, false);
    assert_eq!(s.read(|v| v.state.selection().threads.clone()), [1]);
}

#[test]
fn choosing_threads() {
    let mut s = screen();
    s.click(point(px(60.0), s.in_track(1, 0.5).y));
    assert_eq!(s.rows(), ["b* 5"]);
    // With Control, add another, or take it out.
    let control = Modifiers { control: true, ..Modifiers::default() };
    let other = point(px(60.0), s.in_track(2, 0.5).y);
    s.click_with(other, control);
    assert_eq!(s.read(|v| v.state.selection().threads.clone()), [1, 2]);
    assert_eq!(s.rows(), ["e 10", "b* 5"]);
    s.click_with(other, control);
    assert_eq!(s.rows(), ["b* 5"]);
    // There is always one.
    s.click_with(point(px(60.0), s.in_track(1, 0.5).y), control);
    assert_eq!(s.rows(), ["b* 5"]);
}

#[test]
fn clicking_a_graph_selects_what_was_running() {
    let mut s = screen();
    s.click(s.in_track(0, 0.95));
    assert_eq!(s.rows(), ["a 8", " b 4", "  c 1", " d 2", " e* 2"]);
    s.click(s.in_track(0, 0.35));
    assert_eq!(s.rows(), ["a 8", " b 4", "  c* 1", " d 2", " e 2"]);
    s.click(s.in_track(1, 0.1));
    assert_eq!(s.rows(), ["b* 5"]);
    s.click(s.in_track(0, 0.35));
    s.keys("i");
    assert!(s.rows().iter().any(|row| row == "c* 1"), "{:?}", s.rows());
}

#[test]
fn selecting_time_and_zooming() {
    let mut s = screen();
    s.drag(s.in_track(0, 0.0), s.in_track(0, 0.397));
    assert_eq!(s.shown(), Some((0.0, 40.0)));
    assert_eq!(s.rows(), ["a* 4", " b 4", "  c 1"]);
    // Its end moves, but not past what there is.
    s.drag(s.in_ruler(0.397), s.in_ruler(0.597) + point(px(0.0), px(300.0)));
    assert_eq!(s.shown(), Some((0.0, 60.0)));
    assert_eq!(s.rows(), ["a* 6", " b 4", "  c 1", " d 2"]);
    s.drag(s.in_ruler(0.3), s.in_ruler(0.9));
    assert_eq!(s.shown(), Some((40.0, 100.0)));
    assert_eq!(s.rows(), ["a* 4", " d 2", " e 2"]);
    // Zoom with the button in the middle.
    let middle = s.read(|v| {
        let b = v.timeline.bounds;
        point(b.left(), b.top() + px(20.0) + (b.size.height - px(20.0)) / 2.0)
    });
    s.click(point(s.in_ruler(0.7).x, middle.y));
    assert_eq!(s.read(|v| (v.timeline.zooms.len(), v.timeline.selection.clone())), (1, None));
    assert_eq!(s.shown(), Some((40.0, 100.0)));
    s.drag(s.in_track(0, 0.5), s.in_track(0, 0.999));
    assert_eq!(s.shown(), Some((70.0, 100.0)));
    // A click outside undoes the selection, and only that.
    let before = s.rows();
    s.click(s.in_track(1, 0.1));
    assert_eq!(s.shown(), Some((40.0, 100.0)));
    assert_ne!(s.rows(), before);
    assert_eq!(s.rows(), ["a* 4", " d 2", " e 2"]);
    // The first breadcrumb shows everything again.
    s.click(point(px(120.0), px(12.0)));
    assert_eq!(s.shown(), None);
    // What was expanded at first is so again.
    assert_eq!(s.rows(), ["a* 8", " b 4", "  c 1", " d 2", " e 2"]);
}

#[test]
fn dragging_the_start_past_the_end() {
    let mut s = screen();
    s.drag(s.in_track(0, 0.2), s.in_track(0, 0.4));
    s.drag(s.in_ruler(0.2), s.in_ruler(0.8));
    assert_eq!(s.shown(), Some((40.0, 80.0)));
    s.keys("escape");
    assert_eq!(s.shown(), None);
}

#[test]
fn transforms_and_their_breadcrumbs() {
    let mut s = screen();
    s.keys("down f");
    assert_eq!(s.rows(), ["b* 4", " c 1"]);
    s.keys("down m");
    assert_eq!(s.rows(), ["b* 4"]);
    assert_eq!(s.read(|v| v.state.transforms().len()), 2);
    s.keys("backspace");
    assert_eq!(s.rows(), ["b 4", " c* 1"]);
    // The first breadcrumb, above the tree.
    let top = s.read(|v| v.list.0.borrow().base_handle.bounds().top());
    s.click(point(px(30.0), top - px(35.0)));
    assert_eq!(s.rows(), ["a 8", " b* 4", "  c 1", " d 2", " e 2"]);
    s.keys("backspace");
    assert_eq!(s.message(), "There are no transforms to undo");
    s.keys("i shift-m");
    assert_eq!(s.message(), "Call nodes can't be merged in an inverted tree");
}

#[test]
fn filtering() {
    let mut s = screen();
    s.keys("/ c");
    assert_eq!(s.rows(), ["a* 1", " b 1", "  c 1"]);
    // What is typed isn't a command.
    s.keys("m , d");
    assert_eq!(s.read(|v| v.state.filter().map(str::to_owned)).as_deref(), Some("cm,d"));
    s.keys("left left backspace");
    assert_eq!(s.rows(), ["a* 3", " d 2", " b 1", "  c 1"]);
    s.keys("enter down");
    assert_eq!(s.rows(), ["a 3", " d* 2", " b 1", "  c 1"]);
    s.keys("ctrl-f z");
    assert_eq!(s.rows().len(), 0);
    s.keys("down escape");
    assert_eq!(s.rows(), ["a 8", " b 4", "  c 1", " d* 2", " e 2"]);
}

#[test]
fn the_menu_of_a_row() {
    let mut s = screen();
    let at = s.in_row(1);
    s.press(at, MouseButton::Right, Modifiers::default());
    s.release(at, MouseButton::Right, Modifiers::default());
    assert!(s.read(|v| v.menu.is_some()));
    assert_eq!(s.rows()[1], " b* 4");
    // Its first item merges the function.
    s.click(at + point(px(30.0), px(15.0)));
    assert!(s.read(|v| v.menu.is_none()));
    assert_eq!(s.rows()[0], "a* 8");
    assert!(!s.rows().iter().any(|row| row.trim().starts_with('b')), "{:?}", s.rows());
    s.press(at, MouseButton::Right, Modifiers::default());
    s.keys("escape");
    assert!(s.read(|v| v.menu.is_none()));
    s.press(at, MouseButton::Right, Modifiers::default());
    s.click(point(px(900.0), px(590.0)));
    assert!(s.read(|v| v.menu.is_none()));
}

#[test]
fn the_flame_graph() {
    let mut s = screen();
    s.keys("2");
    assert_eq!(s.read(|v| v.tab), Tab::FlameGraph);
    // The outermost functions are at the bottom, and callees side by side.
    let (a, ab, abc, ae) = (s.in_box("a"), s.in_box("ab"), s.in_box("abc"), s.in_box("ae"));
    let bottom = s.read(|v| v.graphs.bounds.bottom());
    assert!(a.y > bottom - px(16.0) && a.y - ab.y == px(16.0) && ab.y - abc.y == px(16.0));
    assert!(ab.x < ae.x);
    // It is the same selection as in the tree.
    s.click(abc);
    assert_eq!(s.selected(), "abc");
    assert_eq!(s.rows(), ["a 8", " b 4", "  c* 1", " d 2", " e 2"]);
    s.keys("down");
    assert_eq!(s.selected(), "ab");
    s.keys("right");
    assert_eq!(s.selected(), "ad");
    s.keys("end");
    assert_eq!(s.selected(), "a");
    s.keys("home");
    assert_eq!(s.selected(), "abc");
    s.keys("1 up 2");
    assert_eq!(s.selected(), "ab");
    s.keys("i");
    assert!(s.in_box("abc").y > s.in_box("a").y);
}

#[test]
fn zooming_into_boxes() {
    let mut s = screen();
    s.keys("2");
    let width = |s: &Screen, path: &str| {
        s.read(|v| {
            let cells = v.graphs.flame.rows.iter().flatten();
            let mut cells = cells.filter(|cell| s.path(v, cell.node) == path);
            cells.next().map_or(0, |cell| cell.end - cell.start)
        })
    };
    assert_eq!((width(&s, "a"), width(&s, "ab"), width(&s, "ad")), (1000, 500, 250));
    let at = s.in_box("ab");
    s.click(at);
    let double = |s: &mut Screen| {
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let down =
            MouseDownEvent { position: at, button, modifiers, click_count: 2, first_mouse: false };
        s.event(down);
        s.event(MouseUpEvent { position: at, button, modifiers, click_count: 2 });
    };
    double(&mut s);
    assert_eq!((width(&s, "a"), width(&s, "ab"), width(&s, "ad")), (1000, 1000, 0));
    // It stays after a transform, and comes back with it.
    s.keys("up c");
    assert_eq!(width(&s, "ab"), 1000);
    s.keys("backspace u");
    assert_eq!(width(&s, "ab"), 500);
    s.keys("u");
    assert_eq!(s.message(), "This is the whole graph");
    // What is selected elsewhere can be seen.
    s.keys("end up enter");
    assert_eq!(width(&s, "ab"), 1000);
    s.click(s.in_track(0, 0.95));
    assert_eq!((s.selected().as_str(), width(&s, "ae")), ("ae", 250));
}

#[test]
fn transforms_in_graphs() {
    let mut s = Screen::new(profile(), 1000.0, 900.0, false);
    // With the graph from the top, there is room for the menu below.
    s.keys("2 i");
    let at = s.in_box("ab");
    s.press(at, MouseButton::Right, Modifiers::default());
    s.release(at, MouseButton::Right, Modifiers::default());
    assert!(s.read(|v| v.menu.is_some()));
    s.click(at + point(px(30.0), px(15.0)));
    assert_eq!(s.read(|v| v.state.transforms().len()), 1);
    s.in_box("ac");
    s.keys("backspace");
    assert_eq!(s.selected(), "ab");
    s.keys("ctrl-c");
    assert_eq!(s.message(), "Copied b");
    s.keys("/ z enter 4");
    assert_eq!(s.read(|v| (v.state.tree.weight, v.tab)), (0.0, Tab::StackChart));
    s.keys("down enter f /");
    s.keys("backspace");
    s.in_box("abc");
}

#[test]
fn graphs_of_an_inverted_tree() {
    let mut s = screen();
    s.keys("down i 2");
    // The tree has only the function, so this is its main call.
    assert_eq!(s.selected(), "ab");
    s.click(s.in_box("abc"));
    assert_eq!(s.selected(), "abc");
    s.keys("down");
    assert_eq!(s.selected(), "ab");
    s.keys("1");
    assert!(s.rows().contains(&" a* 4".to_string()) || s.rows().contains(&" a* 3".to_string()));
}

#[test]
fn the_stack_chart() {
    let mut s = screen();
    s.keys("4");
    // It is below the tracks, at the same place.
    let (ab, ad) = (s.in_box("ab"), s.in_box("ad"));
    assert!((ab.x - s.in_track(0, 0.2).x).abs() < px(2.0), "{ab:?}");
    assert!((ad.x - s.in_track(0, 0.5).x).abs() < px(2.0), "{ad:?}");
    let top = s.read(|v| v.graphs.bounds.top());
    assert!(ab.y - top < px(32.0) && ab.y - top > px(16.0));
    s.click(ad);
    assert_eq!(s.selected(), "ad");
    assert_eq!(s.rows()[3], " d* 2");
    s.keys("left");
    assert_eq!(s.selected(), "ab");
    s.keys("up right");
    // That is the call after the thread was idle.
    assert_eq!(s.selected(), "a");
    s.keys("down");
    assert_eq!(s.selected(), "ae");
    s.keys("enter");
    assert_eq!(s.shown(), Some((80.0, 100.0)));
    assert_eq!(s.rows(), ["a 2", " e* 2"]);
    s.keys("enter");
    assert_eq!(s.message(), "This takes all the time shown");
    s.keys("u");
    assert_eq!(s.shown(), None);
    s.keys("u");
    assert_eq!(s.message(), "This is all the time there is");
}

#[test]
fn moving_and_zooming_the_stack_chart() {
    let mut s = screen();
    s.keys("4");
    let at = s.in_box("ab");
    // Moving does nothing while all the time is shown.
    s.drag(at, at + point(px(100.0), px(0.0)));
    assert_eq!((s.shown(), s.selected().as_str()), (None, "a"));
    let wheel = |s: &mut Screen, y: f32| {
        let delta = ScrollDelta::Pixels(point(px(0.0), px(y)));
        let modifiers = Modifiers { control: true, ..Modifiers::default() };
        s.event(ScrollEvent { position: at, delta, modifiers, ..ScrollEvent::default() });
    };
    // Half as long, and 20 is still where it was.
    wheel(&mut s, 2f32.ln() / 0.006);
    assert_eq!(s.shown(), Some((10.0, 60.0)));
    s.in_box("ad");
    // Before the start there is room for a bit more.
    assert!(s.in_box("a").x > s.read(|v| v.graphs.bounds.left()));
    let tenth = s.in_track(0, 0.2).x - s.in_track(0, 0.1).x;
    s.drag(at, at - point(tenth * 2.0, px(0.0)));
    assert_eq!(s.shown(), Some((20.0, 70.0)));
    assert_eq!(s.rows()[0], "a* 4");
    wheel(&mut s, -1e3);
    assert_eq!(s.shown(), None);
}

#[test]
fn tooltips_have_what_was_running() {
    let mut s = screen();
    s.keys("2");
    s.go(s.in_box("ab"), false);
    let viewer = s.viewer.clone();
    let hovered = s.read(|v| v.hovered(v.graphs.mouse.unwrap()).unwrap());
    s.update(|_, cx| {
        viewer.update(cx, |v, _| {
            let breakdown = v.breakdown(hovered.node);
            assert_eq!((breakdown.total, breakdown.own), (4.0, 3.0));
            assert_eq!(breakdown.categories.len(), 1);
        })
    });
    // It is not from before a change.
    s.keys("down");
    s.drag(s.in_track(0, 0.0), s.in_track(0, 0.197));
    s.go(s.in_box("ab"), false);
    s.update(|_, cx| {
        viewer.update(cx, |v, _| {
            let node = v.hovered(v.graphs.mouse.unwrap()).unwrap().node;
            assert_eq!(v.breakdown(node).total, 2.0);
        })
    });
}

#[test]
fn copying() {
    let mut s = screen();
    s.keys("down down ctrl-c");
    let copied = s.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("c"));
    let viewer = s.viewer.clone();
    s.update(|_, cx| viewer.update(cx, |v, cx| v.copy_stack(cx)));
    let copied = s.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("c\nb\na"));
}

#[test]
fn many_rows_scroll() {
    let mut s = Screen::new(model::synthetic::profile(12, 5000), 800.0, 500.0, false);
    s.keys("shift-tab shift-tab");
    let rows = s.read(|v| v.tree.rows.len());
    assert!(rows > 50, "{rows}");
    s.keys("end");
    let top = |s: &Screen| s.read(|v| -v.list.0.borrow().base_handle.offset().y.as_f32());
    let end = top(&s);
    assert!(end > 100.0);
    s.keys("home");
    assert_eq!(top(&s), 0.0);
    // With the scroll bar.
    let bounds = s.read(|v| v.list.0.borrow().base_handle.bounds());
    let bar = point(bounds.right() - px(5.0), bounds.top() + px(3.0));
    s.drag(bar, point(bar.x, bounds.bottom() + px(50.0)));
    assert!((top(&s) - end).abs() < 1.0, "{} {end}", top(&s));
    // The tracks don't fit either.
    let track = s.in_track(0, 0.5);
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-1e4)));
    s.event(ScrollEvent { position: track, delta, ..ScrollEvent::default() });
    let (scrolled, most) = s.read(|v| (v.timeline.scrolled, v.timeline.max_scroll()));
    assert!(scrolled > 0.0 && scrolled == most, "{scrolled} {most}");
}

#[test]
fn without_times_there_is_no_timeline() {
    let mut p = profile();
    for thread in &mut p.threads {
        thread.times.clear();
    }
    p.range = 0.0..0.0;
    p.markers.clear();
    let mut s = Screen::new(p, 800.0, 500.0, false);
    assert!(s.read(|v| v.timeline.tracks.is_empty()));
    assert!(!s.rows().is_empty());
    s.keys("2");
    s.in_box("ab");
    s.keys("4 down enter u 1");
}

#[test]
fn an_empty_profile() {
    let mut s = Screen::new(Profile::default(), 800.0, 500.0, false);
    for tab in ["1", "2", "4"] {
        s.keys(tab);
        s.keys("down enter f i * ctrl-c end pagedown right u backspace");
    }
    assert!(s.rows().is_empty());
}

#[test]
fn the_function_list() {
    let mut s = screen();
    s.keys("3");
    let names = |s: &Screen| {
        s.read(|v| v.functions.rows.iter().map(|row| v.state.label(row.func)).collect::<String>())
    };
    assert_eq!(names(&s), "abdec");
    s.keys("down");
    let sandwich = |s: &Screen| {
        s.read(|v| {
            let sandwich = v.sandwich.as_ref().unwrap();
            (v.state.label(sandwich.func).to_owned(), sandwich.callers.flame.rows.len())
        })
    };
    assert_eq!(sandwich(&s), ("b".into(), 2));
    s.keys("O");
    assert_eq!(names(&s), "abcde");
    // Transforms are of the function selected.
    s.keys("f");
    assert_eq!(s.read(|v| v.state.transforms().len()), 1);
    assert_eq!(names(&s), "bc");
    assert_eq!(sandwich(&s), ("b".into(), 1));
}

#[test]
fn the_marker_chart() {
    let mut s = screen();
    s.keys("5");
    let (x, top) = (s.in_track(0, 0.7).x, s.read(|v| v.marker_views.bounds.top()));
    // Below the title of its kind.
    let at = point(x, top + px(24.0));
    s.go(at, false);
    let tooltip = s.read(|v| v.marker_tooltip().map(|(_, amount, name, _)| (amount, name)));
    assert_eq!(tooltip, Some(("20ms".into(), "GC".into())));
    s.go(point(x, top + px(8.0)), false);
    assert_eq!(s.read(|v| v.marker_tooltip()), None);
    s.press(at, MouseButton::Left, Modifiers::default());
    s.event(MouseUpEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    assert_eq!(s.shown(), Some((60.0, 80.0)));
    s.keys("u");
    assert_eq!(s.shown(), None);
    s.keys("enter");
    assert_eq!(s.shown(), Some((60.0, 80.0)));
}

#[test]
fn the_marker_table() {
    let mut s = screen();
    s.keys("6 / x enter");
    assert_eq!(s.read(|v| v.markers.rows.len()), 0);
    s.keys("/ backspace enter");
    assert_eq!(s.read(|v| v.markers.rows.len()), 1);
    // The filter of stacks is another.
    assert_eq!(s.read(|v| v.state.filter().map(str::to_owned)), None);
    s.keys("space");
    assert_eq!(s.shown(), Some((60.0, 80.0)));
    s.keys("u {");
    assert_eq!(s.shown(), Some((0.0, 60.0)));
}

#[test]
fn the_sidebar() {
    let mut s = screen();
    let details = |s: &mut Screen| {
        let viewer = s.viewer.clone();
        s.update(|_, cx| viewer.update(cx, |v, _| v.sidebar_details()))
    };
    assert!(s.read(|v| v.sidebar_open[Tab::CallTree as usize]));
    let a = details(&mut s).unwrap();
    assert_eq!((a.function, a.total, a.own, a.running.len()), (false, 8.0, 0.0, 1));
    assert!(a.own_categories.is_empty());
    s.keys("down");
    let b = details(&mut s).unwrap();
    assert_eq!((b.total, b.own), (4.0, 3.0));
    // Each root of an inverted tree is where samples were running.
    s.keys("i");
    let root = details(&mut s).unwrap();
    assert_eq!((root.total, root.own), (root.running[0].1, root.own_categories[0].1));
    s.keys("3");
    let function = details(&mut s).unwrap();
    assert_eq!((function.function, function.total), (true, 8.0));
    assert_eq!(function.running[0].1, 8.0);
    assert!(!s.read(|v| v.sidebar_open[Tab::FunctionList as usize]));
    s.keys("5");
    assert_eq!(details(&mut s), None);
}

#[test]
fn resizing_the_sidebar() {
    let mut s = screen();
    let y = s.in_row(0).y;
    let from = point(px(1000.0 - 300.0 + 2.0), y);
    s.drag(from, from - point(px(100.0), px(0.0)));
    assert_eq!(s.read(|v| v.sidebar_width), 400.0);
    // It leaves room for the rest.
    s.drag(from - point(px(100.0), px(0.0)), point(px(0.0), y));
    assert_eq!(s.read(|v| v.sidebar_width), 700.0);
    let list = s.read(|v| v.list.0.borrow().base_handle.bounds().size.width);
    assert!(list < px(301.0), "{list:?}");
}

#[test]
fn hiding_tracks() {
    let mut s = screen();
    let bounds = s.read(|v| v.timeline.bounds);
    s.click(point(bounds.left() + px(20.0), bounds.top() + px(8.0)));
    assert_eq!(s.read(|v| v.menu.as_ref().map(|m| m.kind)), Some(MenuKind::Tracks));
    s.keys("escape");
    let label = point(bounds.left() + px(40.0), s.in_track(0, 0.5).y);
    s.press(label, MouseButton::Right, Modifiers::default());
    assert_eq!(s.read(|v| v.menu.as_ref().map(|m| m.kind)), Some(MenuKind::Track(0)));
    let viewer = s.viewer.clone();
    let run = |s: &mut Screen, f: &dyn Fn(&mut Viewer)| {
        s.update(|_, cx| {
            viewer.update(cx, |v, cx| {
                f(v);
                cx.notify();
            })
        })
    };
    let hidden =
        |s: &Screen| s.read(|v| v.timeline.tracks.iter().map(|t| t.hidden).collect::<Vec<_>>());
    let threads = |s: &Screen| s.read(|v| v.state.selection().threads.clone());
    // The first of a process hides the others of it, and the thread shown
    // was hidden: another is shown.
    run(&mut s, &|v| v.hide_track(0, true));
    assert_eq!(hidden(&s), [true, true, false]);
    assert_eq!(threads(&s), [2]);
    assert!(s.in_track(2, 0.5).y - bounds.top() < px(40.0));
    // Showing one of the process shows its first too.
    run(&mut s, &|v| v.hide_track(1, false));
    assert_eq!(hidden(&s), [false, false, false]);
    run(&mut s, &|v| v.only_track(2));
    assert_eq!(threads(&s), [2]);
    run(&mut s, &|v| v.hide_track(2, true));
    assert_eq!(s.message(), "This is the only track shown");
    assert_eq!(hidden(&s), [true, true, false]);
    // With the first of a process, the one under it.
    run(&mut s, &|v| v.only_track(1));
    assert_eq!(hidden(&s), [false, false, true]);
    run(&mut s, &|v| v.show_all_tracks());
    assert!(s.read(|v| v.timeline.tracks.iter().all(|t| !t.hidden)));
    // The triangle by its name folds the tracks of a process away.
    let full = s.read(|v| v.state.profile.range.clone());
    let twisty = point(bounds.left() + px(8.0), s.in_track(0, 0.5).y);
    assert_eq!(s.read(|v| v.timeline.spot(&full, twisty)), Spot::Twisty(0));
    s.click(twisty);
    assert_eq!(hidden(&s), [false, true, false]);
    assert!(s.read(|v| v.timeline.tracks[0].collapsed));
    s.click(twisty);
    assert_eq!(hidden(&s), [false, false, false]);
    // Not of the others, that have none under them.
    let label = point(bounds.left() + px(8.0), s.in_track(2, 0.5).y);
    assert_eq!(s.read(|v| v.timeline.spot(&full, label)), Spot::Label(2));
}

#[test]
fn tooltips_of_samples() {
    let mut s = screen();
    let x = s.in_track(0, 0.25).x;
    let bounds = s.read(|v| v.timeline.bounds);
    let y = (0..bounds.size.height.as_f32() as i32).map(|y| bounds.top() + px(y as f32));
    let ys: Vec<_> = y.collect();
    let in_graph = ys.iter().find(|&&y| s.read(|v| v.timeline.in_graph(0, y))).copied().unwrap();
    s.go(point(x, in_graph), false);
    // That of "ab" at 30 ms, which started at 20.
    assert_eq!(s.read(|v| v.hovered_sample()), Some((0, 2)));
    // Not above the graph, where markers are.
    s.go(point(x, in_graph - px(5.0)), false);
    assert_eq!(s.read(|v| v.hovered_sample()), None);
    // Nor where nothing ran.
    s.go(point(s.in_track(0, 0.65).x, in_graph), false);
    assert_eq!(s.read(|v| v.hovered_sample()), None);
}

#[test]
fn screenshots() {
    // Of one window, red and then blue, when the first process drew it.
    let png = |rgb: [u8; 3]| {
        let image = image::RgbImage::from_pixel(16, 9, image::Rgb(rgb));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        Arc::from(bytes.into_inner())
    };
    let mut p = profile();
    for (time, thread, color) in [(0.0, 1, [255, 0, 0]), (50.0, 0, [0, 0, 255])] {
        let window = "1".into();
        p.screenshots.push(model::Screenshot { time, thread, window, image: png(color) });
    }
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    let (left, right) = (s.in_track(0, 0.2).x, s.in_track(0, 0.8).x);
    let top = s.read(|v| v.timeline.bounds.top()) + px(crate::timeline::RULER + 10.0);
    let at = |s: &mut Screen, x| {
        s.go(point(x, top), false);
        s.read(|v| v.timeline.screenshot_at(&v.state.profile.range, point(x, top)))
    };
    assert_eq!(at(&mut s, left), Some(0));
    assert_eq!(at(&mut s, right), Some(1));
    let size = s.read(|v| v.timeline.image(1).map(|image| image.size(0)));
    assert_eq!(size.map(|size| (size.width.0, size.height.0)), Some((16, 9)));
    // That is the first process's track, which is taller than the others.
    let heights = s.read(|v| v.timeline.tracks.iter().map(|t| t.height()).collect::<Vec<_>>());
    assert!(heights[0] > heights[2], "{heights:?}");
    // Not in the graph below them.
    s.go(s.in_track(1, 0.2), false);
    assert_eq!(
        s.read(|v| v.timeline.screenshot_at(&v.state.profile.range, s.in_track(1, 0.2))),
        None
    );
}

#[test]
fn counters() {
    // Memory of the first process, which grows and then shrinks.
    let mut p = profile();
    p.counters.push(model::Counter {
        name: "Memory".into(),
        thread: 0,
        kind: model::CounterKind::Accumulated,
        unit: model::CounterUnit::Bytes,
        times: vec![10.0, 40.0, 70.0],
        counts: vec![1000.0, 3000.0, -2000.0],
        ..model::Counter::default()
    });
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    // After the threads of its process.
    let titles = s.read(|v| {
        let tracks = &v.timeline.tracks;
        tracks.iter().map(|t| t.long_title(tracks)).collect::<Vec<_>>()
    });
    assert_eq!(titles, ["main", "worker", "Memory — main", "other"]);
    let at = s.in_track(2, 0.5);
    s.go(at, false);
    let full = s.read(|v| v.state.profile.range.clone());
    assert_eq!(s.read(|v| v.timeline.counter_sample(&full, at)), Some((0, 1)));
    assert_eq!(s.read(|v| v.hovered_sample()), None);
    // Not a sample of a thread.
    assert_eq!(s.read(|v| v.timeline.counter_sample(&full, s.in_track(0, 0.5))), None);
    // A click shows its thread, but chooses no call.
    s.click(s.in_track(3, 0.5));
    assert_eq!(s.read(|v| v.state.selection().threads.clone()), [2]);
    s.click(at);
    assert_eq!(s.read(|v| v.state.selection().threads.clone()), [0]);
    // The first, not "ad", which ran then.
    assert_eq!(s.selected(), "a");
}

#[test]
fn network_requests() {
    let mut p = profile();
    for (start, end) in [(10.0, 30.0), (20.0, 50.0), (60.0, 60.1)] {
        p.markers.push(Marker {
            kind: MarkerKind::Network,
            thread: Some(0),
            name: format!("Load {start}"),
            start,
            end: Some(end),
            details: Some("200, text/html".into()),
            phases: Vec::new(),
        });
    }
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    let titles = s.read(|v| {
        let tracks = &v.timeline.tracks;
        tracks.iter().map(|t| t.long_title(tracks)).collect::<Vec<_>>()
    });
    assert_eq!(titles, ["main", "Network — main", "worker", "other"]);
    // In the rows of the track, the first and the third, which don't overlap,
    // then the second.
    let (full, top) = s.read(|v| {
        let above = v.timeline.tracks[0].height();
        (v.state.profile.range.clone(), v.timeline.bounds.top() + px(RULER + above + 2.0))
    });
    let at = |s: &Screen, time: f32, row: f32| {
        let x = s.in_track(1, time / 100.0).x;
        let at = point(x, top + px(5.0 * row + 2.5));
        s.read(|v| v.timeline.request_at(&full, at))
            .map(|i| s.read(|v| v.state.profile.markers[i].name.clone()))
    };
    assert_eq!(at(&s, 15.0, 0.0).as_deref(), Some("Load 10"));
    assert_eq!(at(&s, 40.0, 1.0).as_deref(), Some("Load 20"));
    assert_eq!(at(&s, 40.0, 0.0), None);
    // One too short to see is found nearby.
    assert_eq!(at(&s, 60.4, 0.0).as_deref(), Some("Load 60"));
    assert_eq!(at(&s, 61.5, 0.0), None);
    assert_eq!(at(&s, 15.0, 2.0), None);
    // With a tooltip, but not of a sample.
    s.go(point(s.in_track(1, 0.15).x, top + px(2.5)), false);
    assert_eq!(s.read(|v| v.hovered_sample()), None);
    let viewer = s.viewer.clone();
    s.update(|window, cx| {
        let theme = crate::theme::Theme::light();
        viewer.update(cx, |v, _| assert!(v.render_tooltip(&theme, window).is_some()));
    });
}

#[test]
fn ipc_tracks() {
    let mut p = profile();
    p.markers.push(Marker {
        kind: MarkerKind::Ipc,
        thread: Some(1),
        name: "IPC sent".into(),
        start: 20.0,
        end: Some(40.0),
        details: Some("PX::Msg_A to other".into()),
        phases: vec![model::Phase { kind: model::PhaseKind::Transfer, start: 20.0, end: 40.0 }],
    });
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    let tracks = s.read(|v| {
        let tracks = &v.timeline.tracks;
        tracks.iter().map(|t| (t.long_title(tracks), t.hidden)).collect::<Vec<_>>()
    });
    let track = |name: &str, hidden| (name.to_owned(), hidden);
    let shown = [track("main", false), track("worker", false)];
    assert_eq!(
        tracks,
        [shown[0].clone(), shown[1].clone(), track("IPC — worker", true), track("other", false)]
    );
    // Once shown, the mouse on a message tells of it.
    let viewer = s.viewer.clone();
    s.update(|_, cx| viewer.update(cx, |v, _| v.hide_track(2, false)));
    let full = s.read(|v| v.state.profile.range.clone());
    let at = s.in_track(2, 0.3) + point(px(0.0), px(4.0));
    let found = s.read(|v| v.timeline.request_at(&full, at));
    assert_eq!(found, Some(1));
    s.go(at, false);
    s.update(|window, cx| {
        let theme = crate::theme::Theme::light();
        viewer.update(cx, |v, _| assert!(v.render_tooltip(&theme, window).is_some()));
    });
}

#[test]
fn network_chart() {
    let mut s = screen();
    s.keys("7");
    assert_eq!(s.read(|v| v.tab), Tab::CallTree);
    let mut p = profile();
    let request = |name: &str, start, end, phases| Marker {
        kind: MarkerKind::Network,
        thread: Some(0),
        name: name.into(),
        start,
        end: Some(end),
        details: None,
        phases,
    };
    let phase = |kind, start, end| model::Phase { kind, start, end };
    let phases = vec![
        phase(model::PhaseKind::Dns, 20.0, 25.0),
        phase(model::PhaseKind::Response, 25.0, 50.0),
    ];
    p.markers.push(request("Load 2: http://b.org/", 20.0, 50.0, phases));
    p.markers.push(request("Load 1: http://a.org/", 10.0, 30.0, Vec::new()));
    p.markers.push(Marker { kind: MarkerKind::User, ..request("Load", 70.0, 71.0, Vec::new()) });
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    s.keys("7");
    assert_eq!(s.read(|v| v.tab), Tab::NetworkChart);
    let names = s.read(|v| {
        let markers = &v.state.profile.markers;
        v.network.rows.iter().map(|&i| markers[i].name.clone()).collect::<Vec<_>>()
    });
    assert_eq!(names, ["Load 1: http://a.org/", "Load 2: http://b.org/"]);
    // The mouse on the second row tells of its parts.
    let (top, x) = s.read(|v| (v.network.bounds.top(), v.network_x()));
    s.go(point(x(40.0), top + px(24.0)), false);
    let details = s.read(|v| v.marker_tooltip()).map(|(_, _, name, details)| (name, details));
    let (name, details) = details.unwrap();
    assert_eq!(name, "Load 2: http://b.org/");
    assert!(details.contains(&("DNS request".into(), "5.0ms".into())), "{details:?}");
    // And below the rows, on the line of the page's loading.
    s.go(point(x(70.0) + px(1.0), top + px(100.0)), false);
    let name = s.read(|v| v.marker_tooltip()).map(|(_, _, name, _)| name);
    assert_eq!(name.as_deref(), Some("Load"));
    // Keys move from one to the next, and zoom into its time.
    s.click(point(x(15.0), top + px(8.0)));
    let selected = |s: &Screen| s.read(|v| v.markers.selected());
    // The fixture's GC is the first marker.
    assert_eq!(selected(&s), Some(2));
    s.keys("n");
    assert_eq!(selected(&s), Some(1));
    s.keys("enter");
    assert_eq!(s.read(|v| v.message.clone()), None);
    assert_eq!(s.shown(), Some((20.0, 50.0)));
}

#[test]
fn markers_above_the_stack_chart() {
    let mut s = screen();
    s.keys("4");
    let before = s.in_box("ab").y;
    s.keys("e");
    assert!(s.read(|v| v.graphs.stack.markers));
    // There is a lane of markers above.
    assert_eq!(s.in_box("ab").y - before, px(16.0));
    let top = s.read(|v| v.graphs.bounds.top());
    let at = point(s.in_track(0, 0.7).x, top + px(8.0));
    s.go(at, false);
    let tooltip = s.read(|v| v.marker_tooltip().map(|(_, _, name, _)| name));
    assert_eq!(tooltip, Some("GC".into()));
    assert_eq!(s.read(|v| v.hovered(at)), None);
    s.press(at, MouseButton::Left, Modifiers::default());
    s.event(MouseUpEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    assert_eq!(s.shown(), Some((60.0, 80.0)));
    s.keys("u e");
    assert_eq!(s.in_box("ab").y, before);
    // The table has a sidebar with what the marker selected is.
    s.keys("6");
    assert!(s.read(|v| v.sidebar_open[Tab::MarkerTable as usize]));
    let (_, name, details) = s.read(|v| v.marker_details(v.markers.selected().unwrap()));
    assert_eq!((name.as_str(), details.last().unwrap().1.as_str()), ("GC", "GC"));
}

#[test]
fn pictures() {
    let (Some(directory), Some(file)) = (std::env::var_os("PICTURES"), std::env::var_os("PROFILE"))
    else {
        return;
    };
    let directory = Path::new(&directory);
    let read = |file: &std::ffi::OsStr| {
        formats::read_file(Path::new(file), &formats::Options::default()).unwrap()
    };
    if let Some(new) = std::env::var_os("PROFILE_NEW") {
        // Only what comparisons show.
        let mut s = Screen::new(model::diff::merge(read(&file), read(&new)), 1280.0, 800.0, true);
        s.picture(&directory.join("compare.png"));
        s.keys("3");
        s.picture(&directory.join("compare-functions.png"));
        s.keys("2");
        s.picture(&directory.join("compare-flame.png"));
        return;
    }
    let read = || read(&file);
    // Without the folders of files, which are of this computer.
    let shown = || {
        let mut profile = read();
        for func in &mut profile.funcs {
            func.file = func.file.take().map(|f| f.rsplit('/').next().unwrap_or(&f).to_owned());
        }
        profile
    };
    if let Some(name) = std::env::var_os("SOURCE_FUNCTION") {
        let mut s = Screen::new(read(), 1280.0, 800.0, true);
        let viewer = s.viewer.clone();
        s.update(|_, cx| {
            viewer.update(cx, |v, _| {
                let labels = &v.state.labels;
                let func = labels.iter().position(|label| *label == *name.to_string_lossy());
                v.show_source(func.expect("SOURCE_FUNCTION is a function") as u32);
            })
        });
        s.picture(&directory.join("source.png"));
        s.update(|_, cx| viewer.update(cx, |v, _| v.toggle_assembly()));
        s.picture(&directory.join("assembly.png"));
        return;
    }
    tour(shown(), &directory.join("tour"));
    let mut s = Screen::new(shown(), 1280.0, 800.0, true);
    s.picture(&directory.join("start.png"));
    s.drag(s.in_track(0, 0.35), s.in_track(0, 0.6));
    let other = s.read(|v| v.state.profile.threads.len().min(2) - 1);
    s.go(s.in_track(other, 0.7), false);
    s.picture(&directory.join("selection.png"));
    s.keys("escape / s o r t enter");
    s.picture(&directory.join("filter.png"));
    s.keys("/ escape enter down f");
    let at = s.in_row(1);
    s.press(at, MouseButton::Right, Modifiers::default());
    s.picture(&directory.join("menu.png"));
    s.keys("escape backspace 2 up up up");
    let bounds = s.read(|v| v.graphs.bounds);
    s.go(point(bounds.left() + px(600.0), bounds.bottom() - px(40.0)), false);
    s.picture(&directory.join("flame.png"));
    s.keys("4");
    s.go(point(bounds.left() + px(600.0), bounds.top() + px(70.0)), false);
    s.picture(&directory.join("stack.png"));
    s.keys("3 down down");
    let callees = s.read(|v| v.sandwich.as_ref().map(|s| s.callees.flame.rows.len()));
    assert!(callees.is_some());
    s.picture(&directory.join("functions.png"));
    s.keys("5");
    s.picture(&directory.join("markers.png"));
    s.keys("6 down");
    s.picture(&directory.join("table.png"));
    s.keys("1");
    let x = s.in_track(0, 0.3).x;
    let bounds = s.read(|v| v.timeline.bounds);
    let y = (0..bounds.size.height.as_f32() as i32).map(|y| bounds.top() + px(y as f32));
    let ys: Vec<_> = y.collect();
    let in_graph = ys.iter().find(|&&y| s.read(|v| v.timeline.in_graph(0, y))).copied().unwrap();
    s.go(point(x, in_graph + px(10.0)), false);
    s.picture(&directory.join("sample.png"));
    s.click(point(bounds.left() + px(20.0), bounds.top() + px(8.0)));
    s.picture(&directory.join("tracks.png"));
    s.keys("escape 4 e");
    s.picture(&directory.join("stack-markers.png"));
    s.keys("6 down down");
    s.picture(&directory.join("marker-sidebar.png"));
    if s.read(|v| v.state.profile.mixes_code()) {
        // Only the program's own code, such as JavaScript.
        let mut s = Screen::new(shown(), 1280.0, 800.0, true);
        s.keys("J 2");
        s.picture(&directory.join("code.png"));
    }
    if !s.read(|v| v.state.profile.screenshots.is_empty()) {
        // One of the screenshots, larger.
        let mut s = Screen::new(shown(), 1280.0, 800.0, true);
        let top = s.read(|v| v.timeline.bounds.top()) + px(crate::timeline::RULER + 20.0);
        let full = s.read(|v| v.state.profile.range.clone());
        let mut x = s.in_track(0, 0.55).x;
        while s.read(|v| v.timeline.screenshot_at(&full, point(x, top))).is_none() {
            x += px(1.0);
        }
        s.go(point(x, top), false);
        s.picture(&directory.join("screenshot.png"));
    }
    let network = s.read(|v| v.timeline.tracks.iter().rposition(|t| t.title() == "Network"));
    if let Some(track) = network {
        // A request over the network, which is longer than the others.
        let mut s = Screen::new(shown(), 1280.0, 800.0, true);
        let viewer = s.viewer.clone();
        s.update(|_, cx| viewer.update(cx, |v, _| v.timeline.reveal = Some(track)));
        s.update(|_, _| ());
        let full = s.read(|v| v.state.profile.range.clone());
        let start = s.in_track(track, 0.0);
        let found = (0..1000).flat_map(|x| (0..8).map(move |row| (x, row))).find_map(|(x, row)| {
            let at = point(
                start.x + px(x as f32),
                start.y - px(start.y.as_f32() % 1.0) + px(row as f32 * 5.0 - 15.0),
            );
            s.read(|v| v.timeline.request_at(&full, at)).map(|_| at)
        });
        if let Some(at) = found {
            s.go(at, false);
            s.picture(&directory.join("network.png"));
        }
        // The network chart, in the time of the requests of the thread
        // shown, with the one that took longest under the mouse.
        let mut s = Screen::new(shown(), 1280.0, 800.0, true);
        s.keys("7");
        let viewer = s.viewer.clone();
        let longest = s.update(|_, cx| {
            viewer.update(cx, |v, _| {
                let profile = &v.state.profile;
                let requests = v.network.rows.iter().map(|&i| &profile.markers[i]);
                let start = requests.clone().map(|m| m.start).fold(f64::MAX, f64::min);
                let end = requests.clone().filter_map(|m| m.end).fold(f64::MIN, f64::max);
                let length = |m: &&Marker| m.end.unwrap_or(m.start) - m.start;
                let longest = requests.clone().max_by(|a, b| length(a).total_cmp(&length(b)));
                let longest = longest.map(|m| (m.start + m.end.unwrap_or(m.start)) / 2.0);
                let full = profile.range.clone();
                let margin = (end - start) * 0.05;
                v.timeline.select(&full, start - margin, end + margin);
                v.stale = true;
                let row = v.network.rows.iter().position(|&i| {
                    let m = &profile.markers[i];
                    Some((m.start + m.end.unwrap_or(m.start)) / 2.0) == longest
                });
                longest.zip(row)
            })
        });
        s.update(|_, _| ());
        if let Some((time, row)) = longest {
            let (top, x) = s.read(|v| (v.network.bounds.top(), v.network_x()));
            s.go(point(x(time), top + px(16.0 * row as f32 + 8.0)), false);
            s.picture(&directory.join("network-chart.png"));
        }
    }
    let ipc = s.read(|v| v.timeline.tracks.iter().rposition(|t| t.title() == "IPC"));
    if let Some(track) = ipc {
        // Messages to other threads, once their track is shown.
        let mut s = Screen::new(shown(), 1280.0, 800.0, true);
        let viewer = s.viewer.clone();
        s.update(|_, cx| {
            viewer.update(cx, |v, _| {
                v.hide_track(track, false);
                v.timeline.reveal = Some(track);
            })
        });
        s.update(|_, _| ());
        let full = s.read(|v| v.state.profile.range.clone());
        let start = s.in_track(track, 0.0);
        let found =
            (300..1000).flat_map(|x| (0..8).map(move |row| (x, row))).find_map(|(x, row)| {
                let at = point(start.x + px(x as f32), start.y + px(row as f32 * 5.0));
                s.read(|v| v.timeline.request_at(&full, at)).map(|_| at)
            });
        if let Some(at) = found {
            s.go(at, false);
            s.picture(&directory.join("ipc.png"));
        }
    }
    let memory = s.read(|v| v.timeline.tracks.iter().rposition(|t| t.counter.is_some()));
    if let Some(track) = memory {
        // The value of a counter, as memory.
        let mut s = Screen::new(shown(), 1280.0, 800.0, true);
        let viewer = s.viewer.clone();
        s.update(|_, cx| viewer.update(cx, |v, _| v.timeline.reveal = Some(track)));
        s.update(|_, _| ());
        s.go(s.in_track(track - 1, 0.6), false);
        s.picture(&directory.join("counter.png"));
    }
}

/// Pictures of a tour of `profile` in `directory`, with a list of them and
/// how long each is shown, for ffmpeg: a selection that the call tree
/// follows, and the flame graph, stack chart and function list.
fn tour(profile: Profile, directory: &Path) {
    std::fs::create_dir_all(directory).unwrap();
    let mut s = Screen::new(profile, 1280.0, 800.0, true);
    let mut list = String::new();
    let mut count = 0;
    let mut frame = |s: &mut Screen, seconds: f32| {
        let name = format!("{count:03}.png");
        s.picture(&directory.join(&name));
        list.push_str(&format!("file '{name}'\nduration {seconds}\n"));
        count += 1;
        name
    };
    frame(&mut s, 1.5);
    // Selecting a time, which the call tree follows.
    let (from, to) = (s.in_track(0, 0.22), s.in_track(0, 0.62));
    s.go(from, false);
    s.press(from, MouseButton::Left, Modifiers::default());
    for step in 1..=16 {
        let x = from.x + (to.x - from.x) * (step as f32 / 16.0);
        s.go(point(x, from.y), true);
        frame(&mut s, 0.06);
    }
    s.release(to, MouseButton::Left, Modifiers::default());
    frame(&mut s, 1.5);
    for _ in 0..3 {
        s.keys("down");
        frame(&mut s, 0.4);
    }
    s.keys("right");
    frame(&mut s, 1.2);
    // The same samples in other views.
    s.keys("2");
    frame(&mut s, 1.2);
    let bounds = s.read(|v| v.graphs.bounds);
    s.go(point(bounds.left() + px(500.0), bounds.bottom() - px(60.0)), false);
    frame(&mut s, 1.8);
    s.keys("4");
    frame(&mut s, 1.2);
    s.go(point(bounds.left() + px(600.0), bounds.top() + px(70.0)), false);
    frame(&mut s, 1.8);
    s.keys("3");
    let last = frame(&mut s, 2.5);
    // The last is listed again, or its time is lost.
    list.push_str(&format!("file '{last}'\n"));
    std::fs::write(directory.join("frames.txt"), list).unwrap();
}

#[test]
fn comparisons() {
    let mut new = profile();
    // Main runs e twice as long, and calls d no more.
    for stack in &mut new.threads[0].stacks[4..6] {
        *stack = new.stacks.intern_path([0, 4]);
    }
    let mut s = Screen::new(model::diff::merge(profile(), new), 1000.0, 600.0, false);
    let comparison = s.read(|v| v.state.profile.comparison);
    assert_eq!(s.read(|v| v.state.selection().threads.clone()), [comparison.unwrap()]);
    s.keys("right");
    // What changed most first.
    assert_eq!(s.rows(), ["a 0", " d* -2", " e 2", " b 0", "b 0", "e 0"]);
    // Graphs can't show it.
    s.keys("2");
    assert_eq!(s.read(|v| v.tab), Tab::CallTree);
    assert!(s.read(|v| v.message.clone()).unwrap().contains("graphs can't"));
    assert_eq!(crate::tree::percent_text(-12.5), "-12%");
    assert_eq!(crate::tree::percent_text(-0.5), "-0.5%");
}

#[test]
fn source() {
    let folder = std::env::temp_dir().join(format!("profv-gui-source-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.c"), "void a() {\n  b();\n}\n").unwrap();
    let mut p = profile();
    p.funcs[0].file = Some(folder.join("a.c").to_string_lossy().into_owned());
    p.frames[0].line = Some(2);
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    let source = |s: &Screen| {
        s.read(|v| {
            v.source.as_ref().map(|source| {
                let rows = source.listing.rows.iter();
                let rows = rows.map(|row| (row.line.unwrap(), row.weights.total, row.text.clone()));
                (source.selected, rows.collect::<Vec<_>>())
            })
        })
    };
    // At its busiest line.
    s.keys("v");
    let lines =
        vec![(1, 0.0, "void a() {".into()), (2, 8.0, "  b();".into()), (3, 0.0, "}".into())];
    assert_eq!(source(&s), Some((1, lines)));
    s.keys("v");
    assert_eq!(source(&s), None);
    // A double click opens it too, as in the Firefox Profiler.
    let at = s.in_row(0);
    s.click(at);
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    s.event(MouseDownEvent { position: at, button, modifiers, click_count: 2, first_mouse: false });
    s.event(MouseUpEvent { position: at, button, modifiers, click_count: 2 });
    assert_eq!(source(&s).unwrap().1[1].1, 8.0);
    // It counts the samples shown.
    s.keys("/ c enter");
    assert_eq!(source(&s).unwrap().1[1].1, 1.0);
    // Without its file, the lines that have samples.
    std::fs::remove_dir_all(&folder).unwrap();
    s.keys("v v");
    assert_eq!(source(&s), Some((0, vec![(2, 1.0, String::new())])));
    assert!(s.message().starts_with("Can't find "), "{}", s.message());
    // Its machine code, which needs its binary, and back.
    s.keys("a");
    assert_eq!(s.message(), "Its binary is unknown");
    assert!(s.read(|v| v.source.as_ref().is_some_and(|source| source.showing_assembly)));
    s.keys("a");
    assert!(s.read(|v| v.source.as_ref().is_some_and(|source| !source.showing_assembly)));
}

#[test]
fn only_code_or_native() {
    let mut p = profile();
    for (func, kind) in p.funcs.iter_mut().zip("fcfcf".chars()) {
        func.kind = if kind == 'c' { Kind::Code } else { Kind::Foreign };
    }
    let mut s = Screen::new(p, 1000.0, 600.0, false);
    s.keys("J");
    assert_eq!(s.message(), "Showing only Code");
    let names: Vec<String> = s.rows().iter().map(|row| row.replace('*', "")).collect();
    assert_eq!(names, ["b 4", "d 2"]);
    s.keys("J");
    assert_eq!(s.message(), "Showing only Native");
    s.keys("J");
    assert_eq!(s.message(), "Showing all frames");
    s.keys("*");
    assert_eq!(s.rows().len(), 5);
}
