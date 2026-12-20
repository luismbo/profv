//! Tests that use the window as a person does, without a screen.
//!
//! With PICTURES set to a directory, `pictures` draws some there, of the
//! profile that PROFILE names.

use crate::timeline::Spot;
use crate::viewer::Viewer;
use gpui::{
    AnyWindowHandle, Entity, HeadlessAppContext, InputEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, Window,
    point, prelude::*, px, size,
};
use gpui_renderer_wgpu::CosmicTextSystem;
use model::state::{Selection, State};
use model::view::ViewOptions;
use model::{Frame, Func, Marker, MarkerKind, Profile, Thread};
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
        let selection = Selection::all(&profile);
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
    let s = Screen::new(p, 800.0, 500.0, false);
    assert!(s.read(|v| v.timeline.tracks.is_empty()));
    assert!(!s.rows().is_empty());
}

#[test]
fn an_empty_profile() {
    let mut s = Screen::new(Profile::default(), 800.0, 500.0, false);
    s.keys("down enter f i * ctrl-c end pagedown backspace");
    assert!(s.rows().is_empty());
}

#[test]
fn pictures() {
    let (Some(directory), Some(file)) = (std::env::var_os("PICTURES"), std::env::var_os("PROFILE"))
    else {
        return;
    };
    let directory = Path::new(&directory);
    let read = || formats::read_file(Path::new(&file), &formats::Options::default()).unwrap();
    let mut s = Screen::new(read(), 1280.0, 800.0, true);
    s.picture(&directory.join("start.png"));
    s.drag(s.in_track(0, 0.35), s.in_track(0, 0.6));
    s.go(s.in_track(1, 0.7), false);
    s.picture(&directory.join("selection.png"));
    s.keys("escape / s o r t enter");
    s.picture(&directory.join("filter.png"));
    s.keys("/ escape enter down f");
    let at = s.in_row(1);
    s.press(at, MouseButton::Right, Modifiers::default());
    s.picture(&directory.join("menu.png"));
}
