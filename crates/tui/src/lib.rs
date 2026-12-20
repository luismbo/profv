//! Views of profiles in a terminal, after those of eprof.

mod app;
mod draw;
mod flame;
mod keys;
mod markers;
mod stack;
mod tables;
#[cfg(test)]
mod tests;
mod timeline;
mod tree;

use anyhow::{Context, Result, bail};
use app::App;
use model::state::State;
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
use ratatui::crossterm::execute;
use std::io::{IsTerminal, stdout};

/// Show `state` until the user quits.
pub fn run(state: State) -> Result<()> {
    if !stdout().is_terminal() {
        bail!("the output is not a terminal");
    }
    let mut app = App::new(state);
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
