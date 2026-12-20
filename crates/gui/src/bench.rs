//! Measures how fast the window of a profile is, by using it.
//!
//! Usage: gui-bench FILE

use gpui::{
    App, Entity, InputEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Window, WindowOptions, point, prelude::*, px,
};
use gui::viewer::Viewer;
use model::state::{Selection, State};
use model::view::ViewOptions;
use std::path::Path;
use std::time::{Duration, Instant};

const FRAMES: usize = 200;

#[derive(Debug, Clone, Copy)]
enum Step {
    Hover,
    SelectTime,
    /// To tell apart the samples of other functions.
    MoveInTree,
}

const STEPS: [Step; 3] = [Step::Hover, Step::SelectTime, Step::MoveInTree];

struct Bench {
    viewer: Entity<Viewer>,
    step: usize,
    frame: usize,
    last: Instant,
    intervals: Vec<Duration>,
    /// What each event took, without drawing.
    events: Vec<Duration>,
}

/// Where `share` of the time shown is, in the first track.
fn position(viewer: &Viewer, share: f64) -> Point<Pixels> {
    let bounds = viewer.timeline.bounds;
    let x = px(160.0) + (bounds.size.width - px(190.0)) * share as f32;
    bounds.origin + point(x, px(40.0))
}

fn percentiles(name: &str, times: &mut [Duration]) {
    times.sort_unstable();
    let at = |p: usize| times[(times.len() - 1) * p / 100].as_secs_f64() * 1000.0;
    let (middle, high, most) = (at(50), at(95), at(100));
    println!("  {name}: median {middle:.1} ms, 95% {high:.1} ms, most {most:.1} ms");
}

impl Bench {
    fn next(mut self, window: &mut Window, cx: &mut App) {
        let now = Instant::now();
        // The first frames of a step still draw the one before.
        if self.frame > 1 {
            self.intervals.push(now - self.last);
        }
        self.last = now;
        let step = STEPS[self.step];
        let phase = self.frame as f64 / FRAMES as f64 * std::f64::consts::TAU;
        let at = position(self.viewer.read(cx), 0.5 - 0.45 * (phase * 2.0).cos());
        let modifiers = Modifiers::default();
        let button = MouseButton::Left;
        if self.frame == 0 && matches!(step, Step::SelectTime) {
            let down = MouseDownEvent {
                position: at,
                button,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(down.to_platform_input(), cx);
        }
        let started = Instant::now();
        match step {
            Step::Hover | Step::SelectTime => {
                let pressed_button = matches!(step, Step::SelectTime).then_some(button);
                let moved = MouseMoveEvent { position: at, pressed_button, modifiers };
                window.dispatch_event(moved.to_platform_input(), cx);
            }
            Step::MoveInTree => {
                let key = if self.frame < FRAMES / 2 { "right" } else { "up" };
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
        }
        self.events.push(started.elapsed());
        self.frame += 1;
        if self.frame == FRAMES {
            if matches!(step, Step::SelectTime) {
                let up = MouseUpEvent { position: at, button, modifiers, click_count: 1 };
                window.dispatch_event(up.to_platform_input(), cx);
            }
            let state = &self.viewer.read(cx).state;
            println!("{step:?}, with {}", state.summary());
            let long = |(i, t): (usize, &Duration)| {
                (t.as_millis() > 40).then(|| format!("{} ms at {}", t.as_millis(), i + 2))
            };
            let long: Vec<_> = self.intervals.iter().enumerate().filter_map(long).collect();
            println!("  long frames: {}", long.join(", "));
            percentiles("time between frames", &mut self.intervals);
            percentiles("handling events", &mut self.events);
            (self.frame, self.step) = (0, self.step + 1);
            self.intervals.clear();
            self.events.clear();
            if self.step == STEPS.len() {
                return cx.quit();
            }
        }
        window.refresh();
        window.on_next_frame(move |window, cx| self.next(window, cx));
    }
}

fn main() {
    let Some(file) = std::env::args_os().nth(1) else {
        eprintln!("Usage: gui-bench FILE");
        std::process::exit(2);
    };
    let started = Instant::now();
    let profile = match formats::read_file(Path::new(&file), &formats::Options::default()) {
        Ok(profile) => profile,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::exit(1);
        }
    };
    println!("read the file in {:.0?}", started.elapsed());
    let selection = Selection::all(&profile);
    let state = State::new(profile, selection, ViewOptions::default());
    gpui_platform::application().run(move |cx: &mut App| {
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            let viewer = cx.new(|cx| Viewer::new(state, "bench".into(), window, cx));
            let bench = Bench {
                viewer: viewer.clone(),
                step: 0,
                frame: 0,
                last: Instant::now(),
                intervals: Vec::new(),
                events: Vec::new(),
            };
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| bench.next(window, cx));
            });
            viewer
        });
        cx.spawn(async move |_| {
            if let Err(error) = window.await {
                eprintln!("error: could not open a window: {error:#}");
                std::process::exit(1);
            }
        })
        .detach();
    });
}
