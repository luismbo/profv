use gpui::{App, Context, Window, WindowOptions, div, prelude::*, rgb};
use gpui_platform::application;

struct Root;

impl Render for Root {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x0c0c0d))
            .child("Profile viewer prototype")
    }
}

fn main() {
    let started = std::time::Instant::now();
    application().run(move |cx: &mut App| {
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |_, _| {
                    eprintln!("second frame {:.0?} after starting", started.elapsed());
                });
            });
            cx.new(|_| Root)
        });
        cx.spawn(async move |_| {
            if let Err(error) = window.await {
                eprintln!("could not open a window: {error:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
}
