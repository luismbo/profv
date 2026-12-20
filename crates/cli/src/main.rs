//! Text reports of profiles, for people and programs, and the terminal
//! interface.

mod args;
mod output;
mod reports;
mod selection;
#[cfg(test)]
mod tests;
mod web;

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches};
use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

/// The output of the program with arguments `args`.
fn run(args: impl IntoIterator<Item = impl Into<OsString> + Clone>) -> Result<String> {
    let matches = args::Cli::command().try_get_matches_from(args)?;
    let cli = args::Cli::from_arg_matches(&matches)?;
    let (_, matches) = matches.subcommand().expect("clap wants a command");
    reports::run(&cli.command, matches)
}

fn main() -> ExitCode {
    match run(std::env::args_os()) {
        Ok(output) => {
            // Whoever reads this may stop before the end.
            let _ = std::io::stdout().lock().write_all(output.as_bytes());
            ExitCode::SUCCESS
        }
        Err(error) => {
            if let Some(error) = error.downcast_ref::<clap::Error>() {
                error.exit();
            }
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
