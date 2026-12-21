//! Views of profiles in a terminal, after those of eprof.

mod app;
mod draw;
mod keys;
mod sandwich;
mod system;
mod tables;
#[cfg(test)]
mod tests;
mod timeline;

use anyhow::{Context, Result, bail};
use app::App;
use model::state::State;
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
use ratatui::crossterm::execute;
use std::io::{IsTerminal, stdout};
use system::Request;

/// Show `state` until the user quits, with source files found where the
/// profile says or in `roots`.
pub fn run(state: State, roots: Vec<std::path::PathBuf>) -> Result<()> {
    if !stdout().is_terminal() {
        bail!("the output is not a terminal");
    }
    let mut app = App::new(state);
    app.roots = roots;
    let mut terminal = ratatui::try_init().context("can't use this terminal")?;
    let result = (|| {
        execute!(stdout(), EnableMouseCapture)?;
        while !app.quit {
            terminal.draw(|frame| app.draw(frame))?;
            // Draw once for all that is waiting, such as a key held down.
            loop {
                match event::read()? {
                    Event::Key(key) if key.is_press() || key.is_repeat() => {
                        if let Some(key) = keys::name(key) {
                            app.key(&key);
                        }
                    }
                    Event::Mouse(mouse) => app.mouse(mouse),
                    _ => {}
                }
                match app.request.take() {
                    Some(Request::Copy(text)) => {
                        app.message =
                            system::copy(&text).unwrap_or_else(|e| format!("Not copied: {e:#}"));
                    }
                    Some(Request::Edit { file, line }) => {
                        // It may use the terminal too.
                        execute!(stdout(), DisableMouseCapture)?;
                        ratatui::restore();
                        let result = system::edit(&file, line);
                        terminal = ratatui::try_init().context("can't use this terminal")?;
                        execute!(stdout(), EnableMouseCapture)?;
                        if let Err(error) = result {
                            app.message = format!("{error:#}");
                        }
                        break;
                    }
                    None => {}
                }
                if app.quit || !event::poll(std::time::Duration::ZERO)? {
                    break;
                }
            }
        }
        Ok(())
    })();
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}
