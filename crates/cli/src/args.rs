//! The command line.

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    about = "Reports of statistical profiles",
    long_about = "Reports of statistical profiles.\n\n\
        Reads profiles of the Firefox Profiler and samply, speedscope, Chrome and Node \
        (.cpuprofile files and traces), pprof, .eprof files, perf.data and the output of \
        `perf script`, and folded stacks, compressed with gzip or not.",
    after_help = "Functions are named as reports show them, such as \"main (libfoo.so)\" if there \
        are many of that name. Percentages are of the samples shown, after all options."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Say what is in a profile: its threads, times, events and markers
    Info(Info),
    /// List functions, by the samples where each was running
    Report(Report),
    /// Show the call tree
    Tree(Tree),
    /// Show who called a function, and what it called
    Callers(Callers),
    /// Show where in its source a function spent its samples
    Source(Source),
    /// Show where in its machine code a function spent its samples
    #[command(visible_alias = "disassemble")]
    Asm(Asm),
    /// Show what markers recorded, such as garbage collections
    Markers(Markers),
    /// Compare two profiles, such as before and after a change
    Diff(Diff),
    /// Write a profile for other programs, such as the Firefox Profiler
    Export(Export),
    /// Explore a profile in the terminal
    Tui(Tui),
    /// Explore a profile in a window
    Gui(Gui),
    /// Open a profile in the Firefox Profiler, in the browser
    Web(Web),
}

#[derive(Args, Clone)]
pub struct Input {
    /// The profile, or - for the standard input
    pub file: PathBuf,
    /// Which event to show, if perf recorded several [default: the most common]
    #[arg(long, value_name = "NAME")]
    pub event: Option<String>,
    /// Write JSON, with numbers that are not rounded
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct Info {
    #[command(flatten)]
    pub input: Input,
}

/// Which samples to show.
#[derive(Args)]
pub struct Samples {
    /// Show only threads with this name or id, or else with it in their name
    #[arg(short, long, value_name = "THREAD", help_heading = "Samples")]
    pub thread: Vec<String>,
    /// Show only this time, as 1.5s,2s or 300ms, (seconds without a unit)
    #[arg(
        short,
        long,
        value_name = "START,END",
        help_heading = "Samples",
        allow_hyphen_values = true
    )]
    pub range: Option<String>,
    /// Count samples of threads that were waiting, where the profiler tells
    /// them apart, as Firefox's does
    #[arg(long, help_heading = "Samples")]
    pub idle: bool,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum OnlyArg {
    #[value(alias = "js", alias = "javascript")]
    Code,
    Native,
}

/// Options that rewrite stacks, applied in the order given.
#[derive(Args)]
pub struct Stacks {
    /// Show only samples with a function whose name has any of these strings,
    /// after the transforms
    #[arg(short, long, value_name = "TEXT,...", help_heading = "Samples")]
    pub filter: Option<String>,
    /// Show only the program's own code (such as JavaScript in Firefox's
    /// profiles), or only the native code that runs it
    #[arg(long, value_name = "CODE", help_heading = "Samples")]
    pub only: Option<OnlyArg>,
    /// Show only what the function calls
    #[arg(long, value_name = "FUNCTION", help_heading = "Transforms, applied in order")]
    pub focus: Vec<String>,
    /// Remove the function, charging what it did to its callers
    #[arg(long, value_name = "FUNCTION", help_heading = "Transforms, applied in order")]
    pub merge: Vec<String>,
    /// Drop the samples with the function
    #[arg(long, value_name = "FUNCTION", help_heading = "Transforms, applied in order")]
    pub drop: Vec<String>,
    /// Charge whatever the function calls to itself
    #[arg(long, value_name = "FUNCTION", help_heading = "Transforms, applied in order")]
    pub collapse: Vec<String>,
    /// Join recursive calls of the function
    #[arg(long, value_name = "FUNCTION", help_heading = "Transforms, applied in order")]
    pub collapse_recursion: Vec<String>,
    /// Show consecutive functions of a library, package or file as one
    #[arg(long, value_name = "GROUP", help_heading = "Transforms, applied in order")]
    pub collapse_group: Vec<String>,
}

#[derive(Args)]
pub struct Report {
    #[command(flatten)]
    pub input: Input,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
    /// Sort by the samples with the function on the stack, running or not
    #[arg(long)]
    pub by_total: bool,
    /// Show only functions whose name has any of these strings. Percentages
    /// stay the same, unlike with --filter
    #[arg(short, long, value_name = "TEXT,...")]
    pub search: Option<String>,
    /// Show this many functions, or 0 for all
    #[arg(short = 'n', long, value_name = "N", default_value_t = 40)]
    pub limit: usize,
}

#[derive(Args)]
#[command(after_help = "Functions are the same in both if they have the same name and library, \
    package or file. Percentages are of what each profile shows, after all options, which apply \
    to both. Changes are the new percentage, or amount, minus the old one.")]
pub struct Diff {
    /// The profile before
    pub old: PathBuf,
    /// The profile after
    pub new: PathBuf,
    /// Which event to show, if perf recorded several [default: the most common]
    #[arg(long, value_name = "NAME")]
    pub event: Option<String>,
    /// Write JSON, with numbers that are not rounded
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
    /// Sort by the change of the samples with the function on the stack
    #[arg(long)]
    pub by_total: bool,
    /// Compare amounts, such as milliseconds, instead of percentages, if both
    /// profiles count the same
    #[arg(short, long)]
    pub absolute: bool,
    /// Show only functions whose name has any of these strings
    #[arg(short, long, value_name = "TEXT,...", conflicts_with = "tree")]
    pub search: Option<String>,
    /// Compare call trees, with the calls that changed most first
    #[arg(long)]
    pub tree: bool,
    /// Leave out calls with less than this percentage of the samples in both
    #[arg(short, long, value_name = "PERCENT", default_value_t = 1.0, requires = "tree")]
    pub min_percent: f64,
    /// Show this many levels of the tree, or 0 for all
    #[arg(short, long, value_name = "N", default_value_t = 0, requires = "tree")]
    pub depth: usize,
    /// Show this many functions, or lines of the tree, or 0 for all [default: 40 functions, or
    /// 200 lines]
    #[arg(short = 'n', long, value_name = "N")]
    pub limit: Option<usize>,
}

#[derive(Args)]
pub struct Tree {
    #[command(flatten)]
    pub input: Input,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
    /// Start from the functions that were running, with their callers below
    #[arg(short, long)]
    pub inverted: bool,
    /// Leave out calls with less than this percentage of the samples
    #[arg(short, long, value_name = "PERCENT", default_value_t = 1.0)]
    pub min_percent: f64,
    /// Show this many levels, or 0 for all
    #[arg(short, long, value_name = "N", default_value_t = 0)]
    pub depth: usize,
    /// Show this many lines, or 0 for all
    #[arg(short = 'n', long, value_name = "N", default_value_t = 200)]
    pub limit: usize,
}

#[derive(Args)]
#[command(after_help = "A line's own samples are those where the function was running there, \
    and its total ones those where it was there, running or calling. The source file is looked \
    for as the profile names it, then next to the profile, then in each --root.")]
pub struct Source {
    #[command(flatten)]
    pub input: Input,
    /// The function
    pub function: String,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
    /// Show this many lines around those with samples
    #[arg(short = 'C', long, value_name = "N", default_value_t = 3)]
    pub context: usize,
    /// A folder to look for source files in
    #[arg(long, value_name = "DIR")]
    pub root: Vec<PathBuf>,
    /// List samples by address of code instead
    #[arg(long)]
    pub addresses: bool,
}

#[derive(Args)]
#[command(after_help = "An instruction's own samples are those where the function was running \
    there, and its total ones those where it was there, running or calling. The binary is looked \
    for where it ran, then by its name next to the profile and in each --root, then in perf's \
    cache of binaries (~/.debug). Only x86 code is disassembled.")]
pub struct Asm {
    #[command(flatten)]
    pub input: Input,
    /// The function
    pub function: String,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
    /// Show only this many instructions around those with samples
    #[arg(short = 'C', long, value_name = "N")]
    pub context: Option<usize>,
    /// A folder to look for binaries in
    #[arg(long, value_name = "DIR")]
    pub root: Vec<PathBuf>,
}

#[derive(Args)]
pub struct Callers {
    #[command(flatten)]
    pub input: Input,
    /// The function
    pub function: String,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
    /// Show this many callers and callees, or 0 for all
    #[arg(short = 'n', long, value_name = "N", default_value_t = 20)]
    pub limit: usize,
}

#[derive(Args)]
pub struct Export {
    /// The profile, or - for the standard input
    pub file: PathBuf,
    /// The file to write. If it ends in .json, the whole profile in the
    /// Firefox Profiler's format, or if it ends in .folded, the stacks that
    /// the options choose, for flame graph tools. Both can end in .gz too
    pub output: PathBuf,
    /// Which event to show, if perf recorded several [default: the most common]
    #[arg(long, value_name = "NAME")]
    pub event: Option<String>,
    /// Replace the file if it exists
    #[arg(long)]
    pub force: bool,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
}

#[derive(Args)]
pub struct Tui {
    /// The profile, or - for the standard input
    pub file: PathBuf,
    /// Another profile, to compare with the first, as after a change
    pub new: Option<PathBuf>,
    /// Which event to show, if perf recorded several [default: the most common]
    #[arg(long, value_name = "NAME")]
    pub event: Option<String>,
    #[command(flatten)]
    pub samples: Samples,
    #[command(flatten)]
    pub stacks: Stacks,
}

#[derive(Args)]
pub struct Gui {
    /// The profile, or - for the standard input
    pub file: PathBuf,
    /// Another profile, to compare with the first, as after a change
    pub new: Option<PathBuf>,
    /// Which event to show, if perf recorded several [default: the most common]
    #[arg(long, value_name = "NAME")]
    pub event: Option<String>,
}

#[derive(Args)]
#[command(after_help = "The profile is served from this computer, only to the Firefox \
    Profiler's page, until you stop it with Ctrl-C. It is not uploaded unless you choose to \
    from the page. Chrome asks if the page may reach this computer, and it must be allowed.")]
pub struct Web {
    /// The profile, or - for the standard input
    pub file: PathBuf,
    /// Which event to show, if perf recorded several [default: the most common]
    #[arg(long, value_name = "NAME")]
    pub event: Option<String>,
    /// Only say the address of the page, without opening a browser
    #[arg(long)]
    pub no_browser: bool,
}

#[derive(Args)]
pub struct Markers {
    #[command(flatten)]
    pub input: Input,
    #[command(flatten)]
    pub samples: Samples,
    /// List each marker, instead of adding up those with the same name
    #[arg(short, long)]
    pub list: bool,
    /// Show only markers whose name or details have any of these strings
    #[arg(short, long, value_name = "TEXT,...")]
    pub search: Option<String>,
    /// Show only markers that lasted this long, as 10ms or 1.5s
    #[arg(long, value_name = "TIME")]
    pub min_duration: Option<String>,
    /// Show this many lines, or 0 for all
    #[arg(short = 'n', long, value_name = "N", default_value_t = 40)]
    pub limit: usize,
}
