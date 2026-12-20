//! Which samples and stacks the options choose.

use crate::args::{Input, Samples, Stacks};
use anyhow::{Context, Result, bail};
use clap::ArgMatches;
use model::tree::CallTree;
use model::view::{Transform, View, ViewOptions};
use model::{FuncId, Profile};
use std::ops::Range;

pub fn open(input: &Input) -> Result<Profile> {
    formats::read_file(&input.file, &formats::Options { event: input.event.clone() })
}

/// Milliseconds in `text`, such as 1.5s, 300ms, or 2 for seconds.
pub fn parse_time(text: &str) -> Result<f64> {
    let text = text.trim();
    let units = [("ms", 1.0), ("us", 1e-3), ("µs", 1e-3), ("ns", 1e-6), ("s", 1e3), ("", 1e3)];
    let (number, scale) =
        units.iter().find_map(|(unit, scale)| Some((text.strip_suffix(unit)?, scale))).unwrap();
    let number: f64 =
        number.trim().parse().with_context(|| format!("{text:?} is not a time, such as 1.5s"))?;
    if !number.is_finite() {
        bail!("{text:?} is not a time, such as 1.5s");
    }
    Ok(number * scale)
}

fn parse_range(text: &str, full: &Range<f64>) -> Result<Range<f64>> {
    let (start, end) = text
        .split_once(',')
        .with_context(|| format!("{text:?} is not a range, such as 1s,2.5s"))?;
    let time = |text: &str, default| {
        if text.trim().is_empty() { Ok(default) } else { parse_time(text) }
    };
    let range = time(start, full.start)?..time(end, full.end)?;
    if range.is_empty() {
        bail!("the range {text:?} is empty");
    }
    Ok(range)
}

/// The threads and time that the options choose.
pub struct Selection {
    pub threads: Vec<usize>,
    pub range: Option<Range<f64>>,
}

impl Selection {
    pub fn new(profile: &Profile, options: &Samples) -> Result<Self> {
        let mut threads = Vec::new();
        for wanted in &options.thread {
            threads.extend(find_threads(profile, wanted)?);
        }
        if options.thread.is_empty() {
            threads.extend(0..profile.threads.len());
        }
        threads.sort_unstable();
        threads.dedup();
        let range = options.range.as_deref().map(|text| {
            if !profile.is_timed() {
                bail!("this profile doesn't say when samples were taken, so it has no ranges");
            }
            parse_range(text, &profile.range)
        });
        Ok(Selection { threads, range: range.transpose()? })
    }
}

fn find_threads(profile: &Profile, wanted: &str) -> Result<Vec<usize>> {
    let find = |test: &dyn Fn(&model::Thread) -> bool| -> Vec<usize> {
        (0..profile.threads.len()).filter(|&i| test(&profile.threads[i])).collect()
    };
    let lower = wanted.to_lowercase();
    let found = [
        find(&|t| t.name == wanted),
        find(&|t| t.tid.as_deref() == Some(wanted)),
        find(&|t| t.name.to_lowercase().contains(&lower)),
    ];
    found.into_iter().find(|threads| !threads.is_empty()).with_context(|| {
        let names = profile.threads.iter().map(|t| t.name.as_str());
        format!("there is no thread {wanted:?}, only {}", some_of(names, 20))
    })
}

/// The first `limit` of `names`, with how many more there are.
fn some_of<'a>(names: impl Iterator<Item = &'a str>, limit: usize) -> String {
    let names: Vec<_> = names.collect();
    let mut text =
        names.iter().take(limit).map(|name| format!("{name:?}")).collect::<Vec<_>>().join(", ");
    if names.len() > limit {
        text.push_str(&format!(" and {} more", names.len() - limit));
    }
    text
}

pub fn find_function(profile: &Profile, labels: &[String], wanted: &str) -> Result<FuncId> {
    if let Some(i) = labels.iter().position(|label| label == wanted) {
        return Ok(i as FuncId);
    }
    let find = |test: &dyn Fn(usize) -> bool| -> Vec<usize> {
        (0..profile.funcs.len()).filter(|&i| test(i)).collect()
    };
    let lower = wanted.to_lowercase();
    let mut found = find(&|i| profile.funcs[i].name == wanted);
    if found.is_empty() {
        found = find(&|i| labels[i].to_lowercase() == lower);
    }
    if let [only] = found[..] {
        return Ok(only as FuncId);
    }
    if !found.is_empty() {
        let names = found.iter().map(|&i| labels[i].as_str());
        bail!("there are {} functions {wanted:?}: {}", found.len(), some_of(names, 20));
    }
    let close = find(&|i| labels[i].to_lowercase().contains(&lower));
    if close.is_empty() {
        bail!("there is no function {wanted:?}");
    }
    let names = close.iter().map(|&i| labels[i].as_str());
    bail!("there is no function {wanted:?}, but there is {}", some_of(names, 20));
}

/// The transforms that the options ask for, in the order they were given.
fn transforms(
    profile: &mut Profile,
    labels: &mut Vec<String>,
    options: &Stacks,
    matches: &ArgMatches,
) -> Result<Vec<Transform>> {
    let given: [(&str, &[String]); 6] = [
        ("focus", &options.focus),
        ("merge", &options.merge),
        ("drop", &options.drop),
        ("collapse", &options.collapse),
        ("collapse_recursion", &options.collapse_recursion),
        ("collapse_group", &options.collapse_group),
    ];
    let mut ordered = Vec::new();
    for (id, values) in given {
        let indices = matches.indices_of(id).into_iter().flatten();
        ordered.extend(indices.zip(values).map(|(index, value)| (index, id, value)));
    }
    ordered.sort();
    let mut transforms = Vec::new();
    for (_, id, value) in ordered {
        if id == "collapse_group" {
            if !profile.funcs.iter().any(|f| f.group.as_ref() == Some(value)) {
                let mut groups: Vec<_> =
                    profile.funcs.iter().filter_map(|f| f.group.as_deref()).collect();
                groups.sort_unstable();
                groups.dedup();
                let label = &profile.group_label;
                bail!("there is no {label} {value:?}, only {}", some_of(groups.into_iter(), 20));
            }
            let func = profile.group_func(value);
            *labels = profile.labels();
            transforms.push(Transform::CollapseGroup { group: value.clone(), func });
            continue;
        }
        let func = find_function(profile, labels, value)?;
        transforms.push(match id {
            "focus" => Transform::FocusFunction(func),
            "merge" => Transform::MergeFunction(func),
            "drop" => Transform::DropFunction(func),
            "collapse" => Transform::CollapseSubtree(func),
            _ => Transform::CollapseRecursion(func),
        });
    }
    Ok(transforms)
}

/// A profile, and what the options choose of it.
pub struct Shown {
    pub profile: Profile,
    pub labels: Vec<String>,
    pub selection: Selection,
    pub view: View,
    pub tree: CallTree,
}

impl Shown {
    pub fn new(
        input: &Input,
        samples: &Samples,
        stacks: &Stacks,
        matches: &ArgMatches,
    ) -> Result<Self> {
        let mut profile = open(input)?;
        let mut labels = profile.labels();
        let selection = Selection::new(&profile, samples)?;
        let transforms = transforms(&mut profile, &mut labels, stacks, matches)?;
        let options = ViewOptions { transforms, filter: stacks.filter.clone() };
        let view = View::new(&profile, &options);
        let tree = CallTree::new(&profile, &view, &selection.threads, selection.range.as_ref());
        Ok(Shown { profile, labels, selection, view, tree })
    }

    pub fn percent(&self, weight: f64) -> f64 {
        if self.tree.weight > 0.0 { 100.0 * weight / self.tree.weight } else { 0.0 }
    }
}
