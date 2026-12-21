//! A window to explore a profile, alike the Firefox Profiler.
//!
//! Usage: profv-gui [--event NAME] FILE [NEW]
//!
//! With two files, it compares them, as before and after a change.

use gpui::{
    App, Bounds, TitlebarOptions, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};
use gui::viewer::Viewer;
use model::state::{Selection, State};
use model::view::ViewOptions;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "Usage: profv-gui [--event NAME] FILE [NEW]";

struct Arguments {
    file: PathBuf,
    /// A profile to compare with the first.
    new: Option<PathBuf>,
    event: Option<String>,
}

fn arguments(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Arguments, String> {
    let (mut file, mut new, mut event) = (None, None, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--event") => {
                let name = args.next().and_then(|name| name.into_string().ok());
                event = Some(name.ok_or("--event needs a name")?);
            }
            Some(option) if option.starts_with('-') && option != "-" => {
                return Err(format!("unknown option {option}"));
            }
            _ if new.is_some() => return Err("only two files can be compared".into()),
            _ if file.is_some() => new = Some(PathBuf::from(arg)),
            _ => file = Some(PathBuf::from(arg)),
        }
    }
    Ok(Arguments { file: file.ok_or("which file?")?, new, event })
}

fn read(arguments: &Arguments) -> Result<State, String> {
    let options = formats::Options { event: arguments.event.clone() };
    let read = |file| formats::read_file(file, &options).map_err(|error| format!("{error:#}"));
    let mut profile = read(&arguments.file)?;
    if let Some(new) = &arguments.new {
        profile = model::diff::merge(profile, read(new)?);
    }
    let selection = Selection::first(&profile);
    Ok(State::new(profile, selection, ViewOptions::default()))
}

/// The name of the file, without where it is.
fn title(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Say how long it took to show a window, if the environment asks for it.
fn report_time(started: Instant, window: &mut Window) {
    if std::env::var_os("PROF_TIMES").is_some() {
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                eprintln!("second frame {:.0?} after starting", started.elapsed());
            });
        });
    }
}

fn main() -> ExitCode {
    let started = Instant::now();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}\n\nShow a profile in a window.");
        return ExitCode::SUCCESS;
    }
    let arguments = match arguments(args) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("error: {error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut title = title(&arguments.file);
    if let Some(new) = &arguments.new {
        title = format!("{title} → {}", self::title(new));
    }
    // Source files may be next to the profile.
    let folder = arguments.file.parent().filter(|folder| !folder.as_os_str().is_empty());
    let roots: Vec<_> = folder.map(|folder| folder.to_path_buf()).into_iter().collect();
    // Read while the window system gets ready.
    let reader = std::thread::spawn(move || read(&arguments));
    gpui_platform::application().run(move |cx: &mut App| {
        let state = match reader.join().expect("the reader doesn't panic") {
            Ok(state) => state,
            Err(error) => {
                eprintln!("error: {error}");
                std::process::exit(1);
            }
        };
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.clone().into()),
                ..TitlebarOptions::default()
            }),
            app_id: Some("profv".into()),
            ..WindowOptions::default()
        };
        let window = cx.open_window(options, move |window, cx| {
            report_time(started, window);
            cx.new(|cx| {
                let mut viewer = Viewer::new(state, title, window, cx);
                viewer.roots = roots;
                viewer
            })
        });
        cx.spawn(async move |_| {
            if let Err(error) = window.await {
                eprintln!("error: could not open a window: {error:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
