//! The reports.

use crate::args::{Asm, Callers, Command, Diff, Gui, Info, Input, Markers, Report, Source, Tree};
use crate::output::*;
use crate::selection::{find_function, open, parse_time, select, shown, shown_or_compared};
use anyhow::{Context, Result, bail};
use clap::ArgMatches;
use model::inverted::InvertedTree;
use model::state::{Selection, State};
use model::stats;
use model::view::matches as matches_text;
use model::{FuncId, Marker, Profile};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write;

pub fn run(command: &Command, matches: &ArgMatches) -> Result<String> {
    match command {
        Command::Info(options) => info(options),
        Command::Report(options) => report(options, matches),
        Command::Tree(options) => tree(options, matches),
        Command::Callers(options) => callers(options, matches),
        Command::Source(options) => source(options, matches),
        Command::Asm(options) => asm(options, matches),
        Command::Markers(options) => markers(options),
        Command::Diff(options) => diff(options, matches),
        Command::Export(options) => {
            let input =
                Input { file: options.file.clone(), event: options.event.clone(), json: false };
            let format = formats::format_of(&options.output)?;
            let shown = shown(&input, &options.samples, &options.stacks, matches)?;
            let all = shown.transforms().is_empty()
                && shown.filter().is_none()
                && *shown.selection() == Selection::all(&shown.profile);
            if format == formats::Format::Firefox && !all {
                bail!("a .json file has the whole profile: only .folded can have part of it");
            }
            Ok(formats::write_file(&options.output, &shown, options.force)? + "\n")
        }
        Command::Tui(options) => {
            let input =
                Input { file: options.file.clone(), event: options.event.clone(), json: false };
            let compared =
                options.new.as_ref().map(|new| Input { file: new.clone(), ..input.clone() });
            let shown = shown_or_compared(
                &input,
                compared.as_ref(),
                &options.samples,
                &options.stacks,
                matches,
            )?;
            tui::run(shown, source_roots(&input.file, &[]))?;
            Ok(String::new())
        }
        Command::Gui(options) => {
            start_gui(options)?;
            Ok(String::new())
        }
        Command::Web(options) => {
            let input =
                Input { file: options.file.clone(), event: options.event.clone(), json: false };
            let profile = open(&input)?;
            let server = crate::web::Server::new(formats::firefox_json(&profile)?)?;
            let page = server.page()?;
            println!("Serving the profile to the Firefox Profiler at {page}");
            println!("Chrome asks if the page may reach this computer: allow it.");
            println!("Press Ctrl-C to stop.");
            if !options.no_browser {
                crate::web::open_browser(&page)?;
            }
            server.serve(None)?;
            Ok(String::new())
        }
    }
}

/// Start the GUI, which is another program so that this one needs no graphics
/// libraries. It should be next to this one, or else in the PATH.
fn start_gui(options: &Gui) -> Result<()> {
    let name = format!("profv-gui{}", std::env::consts::EXE_SUFFIX);
    let here = std::env::current_exe().ok().map(|path| path.with_file_name(&name));
    let program = here.filter(|path| path.exists()).unwrap_or(name.into());
    let mut command = std::process::Command::new(&program);
    if let Some(event) = &options.event {
        command.arg("--event").arg(event);
    }
    command.arg(&options.file);
    if let Some(new) = &options.new {
        command.arg(new);
    }
    let status = command.status();
    let status = status.with_context(|| format!("can't start {}", program.display()))?;
    // It said what went wrong.
    std::process::exit(status.code().unwrap_or(1))
}

fn warnings(profile: &Profile) -> String {
    profile.warnings.iter().map(|warning| format!("Warning: {warning}\n")).collect()
}

/// How many of `count` to show, where a `limit` of 0 shows all.
fn limited(count: usize, limit: usize) -> usize {
    if limit == 0 { count } else { count.min(limit) }
}

fn info(options: &Info) -> Result<String> {
    let profile = open(&options.input)?;
    let mut threads: Vec<_> = (0..profile.threads.len()).collect();
    let totals: Vec<f64> = profile.threads.iter().map(|t| t.total()).collect();
    threads.sort_by(|&a, &b| totals[b].total_cmp(&totals[a]));
    let count_markers = |i: usize| profile.markers.iter().filter(|m| m.thread == Some(i)).count();
    if options.input.json {
        let mut value = json_start("info", &options.input.file, &profile);
        value["product"] = json!(profile.product);
        value["mode"] = json!(mode_name(profile.mode));
        value["intervalMs"] = json!(profile.interval);
        value["startTimeMs"] = json!(profile.start_time);
        value["durationMs"] =
            json!(profile.is_timed().then_some(profile.range.end - profile.range.start));
        value["groupLabel"] = json!(profile.group_label);
        value["functions"] = json!(profile.funcs.len());
        value["markers"] = json!(profile.markers.len());
        value["screenshots"] = json!(profile.screenshots.len());
        let counters = profile.counters.iter().map(|counter| {
            json!({
                "name": counter.name,
                "thread": profile.threads[counter.thread].name,
                "samples": counter.times.len(),
            })
        });
        value["counters"] = json!(counters.collect::<Vec<_>>());
        let event = |(name, samples)| json!({"name": name, "samples": samples});
        value["events"] = profile.events.iter().cloned().map(event).collect();
        value["threads"] = threads
            .iter()
            .map(|&i| {
                let thread = &profile.threads[i];
                json!({
                    "name": thread.name,
                    "process": thread.process,
                    "pid": thread.pid,
                    "tid": thread.tid,
                    "weight": totals[i],
                    "markers": count_markers(i),
                })
            })
            .collect();
        return Ok(json_text(&value));
    }
    let mut out = warnings(&profile);
    let unit = unit_name(profile.unit);
    let mut line = |name: &str, value: String| writeln!(out, "{name:<11}{value}").unwrap();
    line("Format:", profile.format.to_owned());
    if let Some(product) = &profile.product {
        line("Program:", product.clone());
    }
    line("Mode:", mode_name(profile.mode).to_owned());
    if profile.is_timed() {
        line("Duration:", time_text(profile.range.end - profile.range.start));
    } else {
        line("Duration:", "unknown, as samples have no times".to_owned());
    }
    if let Some(interval) = profile.interval {
        line("Interval:", time_text(interval));
    }
    line("Total:", format!("{} {unit}", weight_text(totals.iter().sum(), profile.unit)));
    line("Functions:", profile.funcs.len().to_string());
    if profile.records_markers || !profile.markers.is_empty() {
        line("Markers:", profile.markers.len().to_string());
    }
    if !profile.screenshots.is_empty() {
        line("Pictures:", format!("{} screenshots", profile.screenshots.len()));
    }
    if !profile.counters.is_empty() {
        let mut names: Vec<(&str, usize)> = Vec::new();
        for counter in &profile.counters {
            match names.iter_mut().find(|(name, _)| *name == counter.name) {
                Some((_, count)) => *count += 1,
                None => names.push((&counter.name, 1)),
            }
        }
        let texts = names.iter().map(|(name, count)| match count {
            1 => name.to_string(),
            _ => format!("{name} ({count} processes)"),
        });
        line("Counters:", texts.collect::<Vec<_>>().join(", "));
    }
    if !profile.events.is_empty() {
        let events = profile.events.iter().map(|(name, count)| format!("{name} ({count})"));
        line("Events:", events.collect::<Vec<_>>().join(", "));
    }
    write!(out, "\n{:>12}  {:>7}  Thread\n", capital(unit), "Markers")?;
    for i in threads {
        let weight = weight_text(totals[i], profile.unit);
        writeln!(out, "{weight:>12}  {:>7}  {}", count_markers(i), profile.threads[i].name)?;
    }
    Ok(out)
}

fn capital(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

fn report(options: &Report, matches: &ArgMatches) -> Result<String> {
    let shown = shown(&options.input, &options.samples, &options.stacks, matches)?;
    let mut rows = stats::functions(&shown.profile, &shown.view, &shown.tree);
    if options.by_total {
        rows.sort_by(|a, b| b.total.total_cmp(&a.total).then(b.own.total_cmp(&a.own)));
    }
    if let Some(search) = &options.search {
        rows.retain(|row| matches_text(search, &shown.labels[row.func as usize]));
    }
    let count = limited(rows.len(), options.limit);
    let left = rows.len() - count;
    if options.input.json {
        let mut value = json_start("report", &options.input.file, &shown.profile);
        value["shown"] = json_shown(&shown);
        value["functions"] = rows[..count]
            .iter()
            .map(|row| {
                let mut value = json_function(&shown, row.func);
                value["self"] = json!(row.own);
                value["selfPercent"] = json!(shown.percent(row.own));
                value["total"] = json!(row.total);
                value["totalPercent"] = json!(shown.percent(row.total));
                value
            })
            .collect();
        value["omitted"] = json!(left);
        return Ok(json_text(&value));
    }
    let mut out = warnings(&shown.profile);
    writeln!(out, "{}\n", shown.summary())?;
    writeln!(out, "{:>10} {:>6}  {:>10} {:>6}  Function", "Self", "%", "Total", "%")?;
    for row in &rows[..count] {
        let weight = |weight| weight_text(weight, shown.profile.unit);
        writeln!(
            out,
            "{:>10} {:>5.1}%  {:>10} {:>5.1}%  {}",
            weight(row.own),
            shown.percent(row.own),
            weight(row.total),
            shown.percent(row.total),
            shown.labels[row.func as usize]
        )?;
    }
    if left > 0 {
        writeln!(out, "\n{} more: use --limit 0 to show all", count_text(left, "function"))?;
    }
    Ok(out)
}

fn diff(options: &Diff, matches: &ArgMatches) -> Result<String> {
    let input = |file: &std::path::PathBuf| Input {
        file: file.clone(),
        event: options.event.clone(),
        json: options.json,
    };
    let old = shown(&input(&options.old), &options.samples, &options.stacks, matches)?;
    let new = shown(&input(&options.new), &options.samples, &options.stacks, matches)?;
    let absolute = options.absolute;
    if absolute && old.profile.unit != new.profile.unit {
        bail!(
            "the profiles count {} and {}: compare percentages instead",
            unit_name(old.profile.unit),
            unit_name(new.profile.unit)
        );
    }
    if options.tree {
        return diff_tree(options, &old, &new);
    }
    let mut changes = model::diff::compare(&old, &new, absolute);
    if options.by_total {
        changes.sort_by(|a, b| {
            let total = b.total().abs().total_cmp(&a.total().abs());
            total.then(b.own().abs().total_cmp(&a.own().abs()))
        });
    }
    let label = |change: &model::diff::Change| match change.new {
        Some(id) => new.labels[id as usize].clone(),
        None => old.labels[change.old.unwrap_or_default() as usize].clone(),
    };
    if let Some(search) = &options.search {
        changes.retain(|change| matches_text(search, &label(change)));
    }
    let count = limited(changes.len(), options.limit.unwrap_or(40));
    let left = changes.len() - count;
    if options.json {
        let mut value = json_start("diff", &options.new, &new.profile);
        value["old"] = json_start("diff", &options.old, &old.profile);
        value["old"]["shown"] = json_shown(&old);
        value["shown"] = json_shown(&new);
        value["functions"] = changes[..count]
            .iter()
            .map(|change| {
                let mut value = match (change.new, change.old) {
                    (Some(id), _) => json_function(&new, id),
                    (None, id) => json_function(&old, id.unwrap_or_default()),
                };
                let suffix = if absolute { "" } else { "Percent" };
                value[format!("oldSelf{suffix}")] = json!(change.old_own);
                value[format!("newSelf{suffix}")] = json!(change.new_own);
                value[format!("oldTotal{suffix}")] = json!(change.old_total);
                value[format!("newTotal{suffix}")] = json!(change.new_total);
                value["selfChange"] = json!(change.own());
                value["totalChange"] = json!(change.total());
                value
            })
            .collect();
        value["omitted"] = json!(left);
        return Ok(json_text(&value));
    }
    let mut out = warnings(&old.profile) + &warnings(&new.profile);
    writeln!(out, "Old: {}", old.summary())?;
    writeln!(out, "New: {}\n", new.summary())?;
    let amounts = Amounts { unit: absolute.then_some(new.profile.unit) };
    writeln!(out, "{}  {}", amounts.title("Self"), amounts.title("Total"))?;
    writeln!(out, "{}  {}  Function", amounts.headings(), amounts.headings())?;
    for change in &changes[..count] {
        let (own, total) = (amounts.columns(change, false), amounts.columns(change, true));
        writeln!(out, "{own}  {total}  {}", label(change))?;
    }
    if left > 0 {
        writeln!(out, "\n{} more: use --limit 0 to show all", count_text(left, "function"))?;
    }
    Ok(out)
}

/// How `diff` writes numbers: percentages, or amounts in `unit`.
struct Amounts {
    unit: Option<model::Unit>,
}

impl Amounts {
    fn width(&self) -> usize {
        if self.unit.is_some() { 10 } else { 6 }
    }

    /// The value of something in one profile, or "-" if it is not there,
    /// which "0.0" would not tell.
    fn value(&self, there: bool, value: f64) -> String {
        match self.unit {
            _ if !there => "-".into(),
            Some(unit) => weight_text(value, unit),
            None => format!("{value:.1}"),
        }
    }

    fn change(&self, value: f64) -> String {
        let text = match self.unit {
            Some(unit) => weight_text(value.abs(), unit),
            None => format!("{:.1}", value.abs()),
        };
        if value < 0.0 { format!("-{text}") } else { format!("+{text}") }
    }

    /// The title of `what`, over columns of old, new and change.
    fn title(&self, what: &str) -> String {
        let all = 3 * self.width() + 4;
        let title = match self.unit {
            Some(unit) => format!("{what} ({})", unit_name(unit)),
            None => format!("{what} %"),
        };
        format!("{title:>all$}")
    }

    fn headings(&self) -> String {
        let (o, n, c, w) = ("Old", "New", "Change", self.width());
        format!("{o:>w$} {n:>w$} {c:>0$}", w + 2)
    }

    fn columns(&self, change: &model::diff::Change, total: bool) -> String {
        let w = self.width();
        let (old, new, delta) = if total {
            (change.old_total, change.new_total, change.total())
        } else {
            (change.old_own, change.new_own, change.own())
        };
        let (old, new) =
            (self.value(change.old.is_some(), old), self.value(change.new.is_some(), new));
        format!("{old:>w$} {new:>w$} {:>1$}", self.change(delta), w + 2)
    }
}

fn diff_tree(options: &Diff, old: &State, new: &State) -> Result<String> {
    use model::diff::{Change, children};
    let absolute = options.absolute;
    let amounts = Amounts { unit: absolute.then_some(new.profile.unit) };
    let limit = options.limit.unwrap_or(200);
    let big = |change: &Change| {
        let share = |state: &State, id: Option<u32>| {
            id.map_or(0.0, |id| state.percent(state.tree.total[id as usize]))
        };
        share(old, change.old).max(share(new, change.new)) >= options.min_percent
    };
    let mut lines: Vec<(usize, Change)> = Vec::new();
    // Those left out by each of the options.
    let (mut small, mut deep, mut late) = (0, 0, 0);
    let mut pending: Vec<(Change, usize)> = Vec::new();
    // The nodes of each tree to list the callees of, and their depth.
    type Next = Option<((Option<u32>, Option<u32>), usize)>;
    let mut next: Next = Some(((None, None), 0));
    while let Some((parents, depth)) = next {
        let mut below = children(old, new, parents, absolute);
        if options.depth > 0 && depth >= options.depth {
            deep += below.len();
        } else {
            let count = below.len();
            below.retain(big);
            small += count - below.len();
            pending.extend(below.into_iter().rev().map(|change| (change, depth)));
        }
        if limit > 0 && lines.len() >= limit {
            late = pending.len();
            break;
        }
        next = pending.pop().map(|(change, depth)| {
            let parents = (change.old, change.new);
            lines.push((depth, change));
            (parents, depth + 1)
        });
    }
    let name = |change: &Change| match change.new {
        Some(node) => new.labels[new.view.func(node) as usize].clone(),
        None => old.labels[old.view.func(change.old.unwrap_or_default()) as usize].clone(),
    };
    if options.json {
        let mut value = json_start("diff", &options.new, &new.profile);
        value["old"] = json_start("diff", &options.old, &old.profile);
        value["old"]["shown"] = json_shown(old);
        value["shown"] = json_shown(new);
        let suffix = if absolute { "" } else { "Percent" };
        value["nodes"] = lines
            .iter()
            .map(|(depth, change)| {
                let mut node = json!({"depth": depth, "name": name(change)});
                node[format!("oldSelf{suffix}")] = json!(change.old_own);
                node[format!("newSelf{suffix}")] = json!(change.new_own);
                node[format!("oldTotal{suffix}")] = json!(change.old_total);
                node[format!("newTotal{suffix}")] = json!(change.new_total);
                node["totalChange"] = json!(change.total());
                node
            })
            .collect();
        value["omittedSubtrees"] = json!({"byMinPercent": small, "byDepth": deep, "byLimit": late});
        return Ok(json_text(&value));
    }
    let mut out = warnings(&old.profile) + &warnings(&new.profile);
    writeln!(out, "Old: {}", old.summary())?;
    writeln!(out, "New: {}\n", new.summary())?;
    writeln!(out, "{}", amounts.title("Total"))?;
    writeln!(out, "{}  Function", amounts.headings())?;
    for (depth, change) in &lines {
        let indent = "  ".repeat(*depth);
        writeln!(out, "{}  {indent}{}", amounts.columns(change, true), name(change))?;
    }
    let mut notes = Vec::new();
    if small > 0 {
        let percent = options.min_percent;
        notes.push(format!("{small} with less than {percent}% in both (--min-percent)"));
    }
    if deep > 0 {
        notes.push(format!("{deep} deeper (--depth)"));
    }
    if late > 0 {
        notes.push(format!("{late} more (--limit)"));
    }
    if !notes.is_empty() {
        writeln!(out, "\nSubtrees left out: {}", notes.join(", "))?;
    }
    Ok(out)
}

/// A line of the call tree.
struct Line {
    depth: usize,
    func: FuncId,
    own: f64,
    total: f64,
}

fn tree(options: &Tree, matches: &ArgMatches) -> Result<String> {
    let shown = shown(&options.input, &options.samples, &options.stacks, matches)?;
    let least = options.min_percent / 100.0 * shown.tree.weight;
    let mut inverted = options.inverted.then(|| InvertedTree::new(&shown.view, &shown.tree));
    let mut lines: Vec<Line> = Vec::new();
    // Those left out by each of the options.
    let (mut small, mut deep, mut late) = (0, 0, 0);
    let mut pending: Vec<(u32, usize)> = Vec::new();
    let mut next = Some((None, 0));
    while let Some((node, depth)) = next {
        // The children of the last line, or the roots.
        let mut children: Vec<u32> = match &mut inverted {
            Some(tree) => tree.children(&shown.view, node).collect(),
            None => shown.tree.children(node),
        };
        if options.depth > 0 && depth >= options.depth {
            deep += children.len();
        } else {
            let total = |node: u32| match &inverted {
                Some(tree) => tree.total(node),
                None => shown.tree.total[node as usize],
            };
            let count = children.partition_point(|&node| total(node) >= least);
            small += children.len() - count;
            children.truncate(count);
            pending.extend(children.into_iter().rev().map(|child| (child, depth)));
        }
        if options.limit > 0 && lines.len() >= options.limit {
            late = pending.len();
            break;
        }
        next = pending.pop().map(|(node, depth)| {
            lines.push(match &inverted {
                Some(tree) => {
                    let total = tree.total(node);
                    // Only the first level was running.
                    let own = if depth == 0 { total } else { 0.0 };
                    Line { depth, func: tree.func(node), own, total }
                }
                None => Line {
                    depth,
                    func: shown.view.func(node),
                    own: shown.tree.own[node as usize],
                    total: shown.tree.total[node as usize],
                },
            });
            (Some(node), depth + 1)
        });
    }
    if options.input.json {
        let mut value = json_start("tree", &options.input.file, &shown.profile);
        value["shown"] = json_shown(&shown);
        value["inverted"] = json!(options.inverted);
        let node = |line: &Line| {
            json!({
                "depth": line.depth,
                "name": shown.labels[line.func as usize],
                "self": line.own,
                "total": line.total,
                "totalPercent": shown.percent(line.total),
            })
        };
        // In the order of the text, and flat, as call trees can be very deep.
        value["nodes"] = lines.iter().map(node).collect();
        value["omittedSubtrees"] = json!({"byMinPercent": small, "byDepth": deep, "byLimit": late});
        return Ok(json_text(&value));
    }
    let mut out = warnings(&shown.profile);
    let order = if options.inverted { ", callers below what they called" } else { "" };
    writeln!(out, "{}{order}\n", shown.summary())?;
    writeln!(out, "{:>10} {:>6}  {:>10}  Function", "Total", "%", "Self")?;
    for Line { depth, func, own, total } in lines {
        let own = if own == 0.0 { "-".into() } else { weight_text(own, shown.profile.unit) };
        writeln!(
            out,
            "{:>10} {:>5.1}%  {own:>10}  {}{}",
            weight_text(total, shown.profile.unit),
            shown.percent(total),
            "  ".repeat(depth),
            shown.labels[func as usize]
        )?;
    }
    let mut notes = Vec::new();
    if small > 0 {
        let percent = options.min_percent;
        notes.push(format!("{small} with less than {percent}% (--min-percent)"));
    }
    if deep > 0 {
        notes.push(format!("{deep} deeper than {} (--depth)", options.depth));
    }
    if late > 0 {
        notes.push(format!("{late} after {} lines (--limit)", options.limit));
    }
    if !notes.is_empty() {
        writeln!(out, "\nSubtrees left out: {}", notes.join(", "))?;
    }
    Ok(out)
}

/// Where to look for source files: next to the profile, then in `roots`.
pub fn source_roots(
    profile: &std::path::Path,
    roots: &[std::path::PathBuf],
) -> Vec<std::path::PathBuf> {
    let folder = profile.parent().filter(|folder| !folder.as_os_str().is_empty());
    folder.map(|folder| folder.to_path_buf()).into_iter().chain(roots.iter().cloned()).collect()
}

fn source(options: &Source, matches: &ArgMatches) -> Result<String> {
    let shown = shown(&options.input, &options.samples, &options.stacks, matches)?;
    let func = find_function(&shown.profile, &shown.labels, &options.function)?;
    let annotation = model::source::annotate(&shown, func);
    let name = &shown.labels[func as usize];
    if annotation.total == 0.0 {
        bail!("{name:?} is not in the samples shown");
    }
    let file = shown.profile.funcs[func as usize].file.clone();
    let roots = source_roots(&options.input.file, &options.root);
    let found = file.as_deref().and_then(|file| model::source::find_file(file, &roots));
    let text = found.as_ref().and_then(|path| std::fs::read_to_string(path).ok());
    let source: Vec<&str> = text.as_deref().map(|text| text.lines().collect()).unwrap_or_default();
    let weight = |weight: f64| {
        if weight == 0.0 { "-".to_owned() } else { weight_text(weight, shown.profile.unit) }
    };
    if options.input.json {
        let mut value = json_start("source", &options.input.file, &shown.profile);
        value["shown"] = json_shown(&shown);
        value["function"] = json_function(&shown, func);
        value["function"]["total"] = json!(annotation.total);
        value["sourceFile"] = json!(found.map(|path| path.to_string_lossy().into_owned()));
        value["lines"] = annotation
            .lines
            .iter()
            .map(|(line, w)| {
                let text = line.and_then(|line| source.get(line as usize - 1));
                json!({"line": line, "self": w.own, "total": w.total, "text": text})
            })
            .collect();
        value["addresses"] = annotation
            .addresses
            .iter()
            .map(|(address, w)| json!({"address": format!("{address:#x}"), "self": w.own, "total": w.total}))
            .collect();
        return Ok(json_text(&value));
    }
    let mut out = warnings(&shown.profile);
    let share = 100.0 * annotation.total / shown.tree.weight.max(f64::MIN_POSITIVE);
    writeln!(out, "{name}: {} of {} ({share:.1}%)", weight(annotation.total), shown.summary())?;
    if options.addresses {
        if annotation.addresses.is_empty() {
            bail!("this profile has no addresses of code");
        }
        writeln!(out, "\n{:>10} {:>10}  Address", "Self", "Total")?;
        for (address, w) in &annotation.addresses {
            writeln!(out, "{:>10} {:>10}  {address:#x}", weight(w.own), weight(w.total))?;
        }
        return Ok(out);
    }
    match (&file, &found, text.is_some()) {
        (None, ..) => writeln!(out, "Its source file is unknown.")?,
        (Some(file), None, _) => {
            writeln!(out, "Can't find {file}: use --root to say where it is.")?
        }
        (Some(_), Some(path), false) => writeln!(out, "Can't read {}.", path.display())?,
        (Some(_), Some(path), true) => writeln!(out, "{}", path.display())?,
    }
    writeln!(out, "\n{:>10} {:>10}  {:>5}", "Self", "Total", "Line")?;
    if let Some(w) = annotation.lines.get(&None) {
        writeln!(out, "{:>10} {:>10}  {:>5}  (unknown line)", weight(w.own), weight(w.total), "?")?;
    }
    let known: Vec<u32> = annotation.lines.keys().flatten().copied().collect();
    if source.is_empty() {
        for line in known {
            let w = annotation.lines[&Some(line)];
            writeln!(out, "{:>10} {:>10}  {line:>5}", weight(w.own), weight(w.total))?;
        }
        return Ok(out);
    }
    // The lines with samples, and some around them.
    let context = options.context as u32;
    let mut shown_lines: Vec<u32> = Vec::new();
    for &line in &known {
        let start = line.saturating_sub(context).max(1);
        let end = (line + context).min(source.len() as u32);
        for line in start..=end {
            if shown_lines.last().is_none_or(|&last| line > last) {
                shown_lines.push(line);
            }
        }
    }
    let mut last = None;
    for line in shown_lines {
        if last.is_some_and(|last| line > last + 1) {
            writeln!(out, "{:>10} {:>10}  {:>5}", "", "", "…")?;
        }
        last = Some(line);
        let w = annotation.lines.get(&Some(line)).copied().unwrap_or_default();
        let text = source.get(line as usize - 1).copied().unwrap_or("");
        writeln!(out, "{:>10} {:>10}  {line:>5}  {text}", weight(w.own), weight(w.total))?;
    }
    Ok(out)
}

fn asm(options: &Asm, matches: &ArgMatches) -> Result<String> {
    let shown = shown(&options.input, &options.samples, &options.stacks, matches)?;
    let func = find_function(&shown.profile, &shown.labels, &options.function)?;
    let roots = source_roots(&options.input.file, &options.root);
    let listing = formats::assembly::Listing::new(&shown, func, &roots);
    let annotation = &listing.annotation;
    let name = &shown.labels[func as usize];
    if annotation.total == 0.0 {
        bail!("{name:?} is not in the samples shown");
    }
    let weight = |weight: f64| {
        if weight == 0.0 { "-".to_owned() } else { weight_text(weight, shown.profile.unit) }
    };
    if options.input.json {
        let mut value = json_start("asm", &options.input.file, &shown.profile);
        value["shown"] = json_shown(&shown);
        value["function"] = json_function(&shown, func);
        value["function"]["total"] = json!(annotation.total);
        value["binary"] = json!(listing.path.as_ref().map(|p| p.to_string_lossy().into_owned()));
        value["problem"] = json!(listing.problem);
        let mut functions: Vec<serde_json::Value> = Vec::new();
        for row in &listing.rows {
            match row.address {
                None if row.weights == Default::default() => {
                    let name = row.text.strip_suffix(':').unwrap_or(&row.text);
                    functions.push(json!({"name": name, "instructions": []}));
                }
                address => {
                    let instruction = json!({
                        "address": address.map(|a| format!("{a:#x}")),
                        "self": row.weights.own,
                        "total": row.weights.total,
                        "source": row.source,
                        "text": address.map(|_| &row.text),
                    });
                    if address.is_none() {
                        value["outside"] = instruction;
                    } else if let Some(last) = functions.last_mut() {
                        last["instructions"].as_array_mut().unwrap().push(instruction);
                    }
                }
            }
        }
        value["functions"] = json!(functions);
        return Ok(json_text(&value));
    }
    let mut out = warnings(&shown.profile);
    let share = 100.0 * annotation.total / shown.tree.weight.max(f64::MIN_POSITIVE);
    writeln!(out, "{name}: {} of {} ({share:.1}%)", weight(annotation.total), shown.summary())?;
    if let Some(problem) = &listing.problem {
        let hint =
            if problem.starts_with("Can't find") { ": use --root to say where it is" } else { "" };
        writeln!(out, "{problem}{hint}.")?;
        return Ok(out);
    }
    if let Some(path) = &listing.path {
        writeln!(out, "{}", path.display())?;
    }
    // The instructions with samples, and some around them.
    let shown_rows: Vec<bool> = match options.context {
        None => vec![true; listing.rows.len()],
        Some(context) => {
            let mut shown = vec![false; listing.rows.len()];
            for (i, row) in listing.rows.iter().enumerate() {
                if row.address.is_none() {
                    shown[i] = true;
                } else if row.weights != Default::default() {
                    let end = (i + context + 1).min(shown.len());
                    shown[i.saturating_sub(context)..end].fill(true);
                }
            }
            shown
        }
    };
    let width =
        listing.rows.iter().filter_map(|r| r.address).max().map_or(1, |a| format!("{a:x}").len());
    writeln!(
        out,
        "\n{:>10} {:>10}  {:>w$}  {:>6}  Instruction",
        "Self",
        "Total",
        "Address",
        "Line",
        w = width + 2
    )?;
    writeln!(out)?;
    let mut skipped = false;
    for (row, &show) in listing.rows.iter().zip(&shown_rows) {
        if !show {
            skipped = true;
            continue;
        }
        if std::mem::take(&mut skipped) {
            writeln!(out, "{:>10} {:>10}  {:>w$}", "", "", "…", w = width + 2)?;
        }
        let (own, total) = (weight(row.weights.own), weight(row.weights.total));
        match row.address {
            Some(address) => {
                let address = format!("{address:#x}");
                let line = row.source.as_deref().unwrap_or("");
                writeln!(
                    out,
                    "{own:>10} {total:>10}  {address:>w$}  {line:>6}  {}",
                    row.text,
                    w = width + 2
                )?;
            }
            None if row.weights == Default::default() => {
                writeln!(out, "{:>10} {:>10}  {}", "", "", row.text)?
            }
            None => writeln!(out, "{own:>10} {total:>10}  {}", row.text)?,
        }
    }
    Ok(out)
}

fn callers(options: &Callers, matches: &ArgMatches) -> Result<String> {
    let shown = shown(&options.input, &options.samples, &options.stacks, matches)?;
    let func = find_function(&shown.profile, &shown.labels, &options.function)?;
    let found = stats::neighbors(&shown.view, &shown.tree, func);
    if found.total == 0.0 {
        bail!("{:?} is not in the samples shown", shown.labels[func as usize]);
    }
    let callers_count = limited(found.callers.len(), options.limit);
    let callees_count = limited(found.callees.len(), options.limit);
    if options.input.json {
        let mut value = json_start("callers", &options.input.file, &shown.profile);
        value["shown"] = json_shown(&shown);
        value["function"] = json_function(&shown, func);
        value["function"]["self"] = json!(found.own);
        value["function"]["total"] = json!(found.total);
        value["function"]["totalPercent"] = json!(shown.percent(found.total));
        let row = |func: Option<FuncId>, weight: f64| {
            json!({
                "name": func.map(|f| &shown.labels[f as usize]),
                "weight": weight,
                "percentOfFunction": 100.0 * weight / found.total,
            })
        };
        let callers = &found.callers[..callers_count];
        value["callers"] = callers.iter().map(|&(f, w)| row(f, w)).collect();
        let callees = &found.callees[..callees_count];
        value["callees"] = callees.iter().map(|&(f, w)| row(Some(f), w)).collect();
        value["omittedCallers"] = json!(found.callers.len() - callers_count);
        value["omittedCallees"] = json!(found.callees.len() - callees_count);
        return Ok(json_text(&value));
    }
    let mut out = warnings(&shown.profile);
    let weight = |weight| weight_text(weight, shown.profile.unit);
    writeln!(out, "{}\n", shown.summary())?;
    writeln!(out, "{:>10} {:>6}  Function", capital(unit_name(shown.profile.unit)), "%")?;
    let mut row = |part: f64, indent: &str, name: &str| {
        let percent = 100.0 * part / found.total;
        writeln!(out, "{:>10} {percent:>5.1}%  {indent}{name}", weight(part)).unwrap();
    };
    for &(caller, part) in &found.callers[..callers_count] {
        row(part, "  ", caller.map_or("(nothing)", |f| &shown.labels[f as usize]));
    }
    row(found.total, "", &shown.labels[func as usize]);
    for &(callee, part) in &found.callees[..callees_count] {
        row(part, "    ", &shown.labels[callee as usize]);
    }
    writeln!(
        out,
        "\nCallers are above the function, and what it called below. It was running in {} ({:.1}%).",
        weight(found.own),
        100.0 * found.own / found.total
    )?;
    let left = [
        (found.callers.len() - callers_count, "caller"),
        (found.callees.len() - callees_count, "callee"),
    ];
    for (count, what) in left.into_iter().filter(|(count, _)| *count > 0) {
        writeln!(out, "{} more: use --limit 0 to show all", count_text(count, what))?;
    }
    Ok(out)
}

/// How long a marker lasted, in `profile`, if it has a duration.
fn duration(profile: &Profile, marker: &Marker) -> f64 {
    marker.end.unwrap_or(profile.range.end) - marker.start
}

fn markers(options: &Markers) -> Result<String> {
    let profile = open(&options.input)?;
    let selection = select(&profile, &options.samples)?;
    if !profile.records_markers && profile.markers.is_empty() {
        bail!("this profile has no markers, as its format or profiler doesn't record them");
    }
    let least = options.min_duration.as_deref().map(parse_time).transpose()?;
    let shown: Vec<&Marker> = profile
        .markers
        .iter()
        .filter(|m| m.thread.is_none_or(|thread| selection.threads.contains(&thread)))
        .filter(|m| {
            let end = m.end.unwrap_or(profile.range.end);
            selection.range.as_ref().is_none_or(|r| m.start < r.end && end >= r.start)
        })
        .filter(|m| least.is_none_or(|least| duration(&profile, m) >= least))
        .filter(|m| {
            options.search.as_ref().is_none_or(|search| {
                let details = m.details.as_deref().unwrap_or("");
                matches_text(search, &m.name) || matches_text(search, details)
            })
        })
        .collect();
    let thread = |m: &Marker| m.thread.map(|thread| profile.threads[thread].name.as_str());
    let mut value = json_start("markers", &options.input.file, &profile);
    value["shown"] = json_selection(&profile, &selection);
    value["shown"]["markers"] = json!(shown.len());
    let mut out = warnings(&profile);
    let selected = selection.text(&profile);
    writeln!(out, "{}, {selected}\n", count_text(shown.len(), "marker"))?;
    let left;
    if options.list {
        let count = limited(shown.len(), options.limit);
        left = shown.len() - count;
        let rows = &shown[..count];
        value["markers"] = rows
            .iter()
            .map(|m| {
                json!({
                    "name": m.name,
                    "thread": thread(m),
                    "startMs": m.start,
                    "endMs": m.end,
                    "durationMs": duration(&profile, m),
                    "details": m.details,
                })
            })
            .collect::<Value>();
        writeln!(out, "{:>12} {:>12}  Marker", "Start", "Duration")?;
        for m in rows {
            let unfinished = if m.end.is_none() { "+" } else { "" };
            let length = format!("{}{unfinished}", time_text(duration(&profile, m)));
            write!(out, "{:>12} {length:>12}  {}", time_text(m.start), m.name)?;
            if let Some(details) = &m.details {
                write!(out, ": {details}")?;
            }
            let shows_thread = selection.threads.len() > 1;
            if let Some(thread) = thread(m).filter(|_| shows_thread) {
                write!(out, "  [{thread}]")?;
            }
            writeln!(out)?;
        }
    } else {
        let mut names: HashMap<&str, (usize, f64, f64)> = HashMap::new();
        for m in &shown {
            let entry = names.entry(&m.name).or_default();
            let length = duration(&profile, m);
            *entry = (entry.0 + 1, entry.1 + length, entry.2.max(length));
        }
        let mut rows: Vec<_> = names.into_iter().collect();
        rows.sort_by(|(a, x), (b, y)| y.1.total_cmp(&x.1).then(y.0.cmp(&x.0)).then(a.cmp(b)));
        let count = limited(rows.len(), options.limit);
        left = rows.len() - count;
        value["names"] = rows[..count]
            .iter()
            .map(|(name, (count, total, most))| {
                json!({"name": name, "count": count, "totalMs": total, "maxMs": most})
            })
            .collect::<Value>();
        writeln!(out, "{:>8} {:>12} {:>12}  Marker", "Count", "Total", "Longest")?;
        for (name, (count, total, most)) in &rows[..count] {
            writeln!(out, "{count:>8} {:>12} {:>12}  {name}", time_text(*total), time_text(*most))?;
        }
    }
    value["omitted"] = json!(left);
    if options.input.json {
        return Ok(json_text(&value));
    }
    if left > 0 {
        writeln!(out, "\n{} more: use --limit 0 to show all", count_text(left, "line"))?;
    }
    Ok(out)
}
