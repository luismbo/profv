//! What an interface shows of a profile: which samples, and how their stacks
//! are transformed.

use crate::commands::Command;
use crate::text::{time_text, unit_name, weight_text};
use crate::tree::CallTree;
use crate::view::{Only, Transform, View, ViewOptions};
use crate::{FuncId, NodeId, Profile};
use std::ops::Range;

/// Which samples to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    /// In order, without repeating any.
    pub threads: Vec<usize>,
    /// In milliseconds, or `None` for all the time.
    pub range: Option<Range<f64>>,
}

impl Selection {
    pub fn all(profile: &Profile) -> Self {
        Selection { threads: (0..profile.threads.len()).collect(), range: None }
    }

    /// What to show first: the thread that compares two profiles, if there
    /// is one, or else all.
    pub fn first(profile: &Profile) -> Self {
        match profile.comparison {
            Some(thread) => Selection { threads: vec![thread], range: None },
            None => Selection::all(profile),
        }
    }

    pub fn text(&self, profile: &Profile) -> String {
        let mut text = match self.threads[..] {
            [thread] => format!("thread {:?}", profile.threads[thread].name),
            _ if self.threads.len() == profile.threads.len() => {
                format!("all {} threads", profile.threads.len())
            }
            _ => format!("{} of {} threads", self.threads.len(), profile.threads.len()),
        };
        if let Some(range) = &self.range {
            text.push_str(&format!(", {} to {}", time_text(range.start), time_text(range.end)));
        }
        text
    }
}

/// A profile, what was chosen of it, and the resulting call tree.
#[derive(Debug)]
pub struct State {
    pub profile: Profile,
    /// A name for each function, all different.
    pub labels: Vec<String>,
    selection: Selection,
    options: ViewOptions,
    /// Changes with `view`.
    version: u64,
    pub view: View,
    pub tree: CallTree,
}

impl State {
    pub fn new(profile: Profile, selection: Selection, options: ViewOptions) -> Self {
        let labels = profile.labels();
        let view = View::new(&profile, &options);
        let tree = CallTree::new(&profile, &view, &selection.threads, selection.range.as_ref());
        State { profile, labels, selection, options, version: 0, view, tree }
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn select(&mut self, selection: Selection) {
        self.selection = selection;
        self.count();
    }

    pub fn transforms(&self) -> &[Transform] {
        &self.options.transforms
    }

    pub fn filter(&self) -> Option<&str> {
        self.options.filter.as_deref()
    }

    pub fn set_filter(&mut self, filter: Option<String>) {
        self.options.filter = filter;
        self.rewrite();
    }

    /// Which frames are shown: see `Only`.
    pub fn only(&self) -> Only {
        self.options.only
    }

    /// Show what `CycleOnly` shows next, and say what it is.
    pub fn cycle_only(&mut self) -> String {
        if !self.profile.mixes_code() {
            return "The profile doesn't tell its own code from native code".into();
        }
        let next = Only::ALL.iter().position(|&only| only == self.options.only).unwrap() + 1;
        self.set_only(Only::ALL[next % Only::ALL.len()]);
        match self.options.only {
            Only::All => "Showing all frames".into(),
            only => format!("Showing only {}", only.name(&self.profile)),
        }
    }

    pub fn set_only(&mut self, only: Only) {
        if only != self.options.only {
            self.options.only = only;
            self.rewrite();
        }
    }

    pub fn push_transform(&mut self, transform: Transform) {
        self.options.transforms.push(transform);
        self.rewrite();
    }

    /// Undo all transforms but the first `count`.
    pub fn truncate_transforms(&mut self, count: usize) {
        self.options.transforms.truncate(count);
        self.rewrite();
    }

    /// The transform that collapses the group of `func`, if it has one.
    pub fn collapse_group(&mut self, func: FuncId) -> Option<Transform> {
        let group = self.profile.funcs[func as usize].group.clone()?;
        let func = self.profile.group_func(&group);
        if func as usize == self.labels.len() {
            self.labels = self.profile.labels();
        }
        Some(Transform::CollapseGroup { group, func })
    }

    /// A number that changes whenever `view` does.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn rewrite(&mut self) {
        self.version += 1;
        self.view = View::new(&self.profile, &self.options);
        self.count();
    }

    fn count(&mut self) {
        let Selection { threads, range } = &self.selection;
        self.tree = CallTree::new(&self.profile, &self.view, threads, range.as_ref());
    }

    /// The call node of `path`, or of its nearest caller with samples.
    pub fn nearest_node(&self, path: &[FuncId]) -> Option<NodeId> {
        let mut node = None;
        for &func in path {
            let next = self.view.nodes.find(node, func);
            let Some(next) = next.filter(|&id| self.tree.has_samples(id)) else { break };
            node = Some(next);
        }
        node
    }

    /// The call node of `func` with the most samples.
    pub fn main_node(&self, func: FuncId) -> Option<NodeId> {
        let nodes = (0..self.view.nodes.len() as NodeId).filter(|&id| self.view.func(id) == func);
        // Among equals, the first.
        let total = |id: NodeId| self.tree.total[id as usize];
        let nodes = nodes.filter(|&id| self.tree.has_samples(id));
        nodes.rev().max_by(|&a, &b| total(a).abs().total_cmp(&total(b).abs()))
    }

    /// Whether each call node is the one at `path`, or is below it. In inverted
    /// trees, paths start at the function that was running.
    pub fn nodes_below(&self, path: &[FuncId], inverted: bool) -> Vec<bool> {
        let nodes = &self.view.nodes;
        let mut below = vec![false; nodes.len()];
        if inverted {
            for (id, below) in below.iter_mut().enumerate() {
                let mut next = Some(id as NodeId);
                *below = path.iter().all(|&func| {
                    let node = next.map(|id| nodes.get(id));
                    next = node.and_then(|node| node.prefix);
                    node.is_some_and(|node| node.item == func)
                });
            }
            return below;
        }
        let mut top = None;
        for &func in path {
            top = nodes.find(top, func);
            if top.is_none() {
                return below;
            }
        }
        // Callers come before what they call.
        for id in 0..nodes.len() {
            let prefix = nodes.get(id as NodeId).prefix;
            below[id] = top == Some(id as NodeId) || prefix.is_some_and(|p| below[p as usize]);
        }
        below
    }

    /// The transform that `command` does to `func`, or to the call node at
    /// `path`, or else why it can't.
    pub fn transform_for(
        &mut self,
        command: Command,
        func: FuncId,
        path: &[FuncId],
        inverted: bool,
    ) -> Result<Transform, String> {
        Ok(match command {
            Command::FocusNode => Transform::FocusNode { path: path.to_vec(), inverted },
            Command::MergeNode if inverted => {
                return Err("Call nodes can't be merged in an inverted tree".into());
            }
            Command::MergeNode => Transform::MergeNode(path.to_vec()),
            Command::FocusFunction => Transform::FocusFunction(func),
            Command::MergeFunction => Transform::MergeFunction(func),
            Command::DropFunction => Transform::DropFunction(func),
            Command::CollapseSubtree => Transform::CollapseSubtree(func),
            Command::CollapseRecursion => Transform::CollapseRecursion(func),
            Command::CollapseDirectRecursion => Transform::CollapseDirectRecursion(func),
            Command::CollapseGroup => self.collapse_group(func).ok_or_else(|| {
                format!("{} has no {}", self.label(func), self.profile.group_label)
            })?,
            _ => return Err(format!("{command:?} is not a transform")),
        })
    }

    pub fn label(&self, func: FuncId) -> &str {
        &self.labels[func as usize]
    }

    pub fn percent(&self, weight: f64) -> f64 {
        if self.tree.weight > 0.0 { 100.0 * weight / self.tree.weight } else { 0.0 }
    }

    pub fn weight_text(&self, weight: f64) -> String {
        weight_text(weight, self.profile.unit)
    }

    /// What the samples shown are.
    pub fn summary(&self) -> String {
        let profile = &self.profile;
        let total: f64 = profile.threads.iter().map(|t| t.total()).sum();
        let mut text = self.weight_text(self.tree.weight);
        if self.tree.is_comparison() {
            // Percentages are of the old profile.
            text = format!("changes from {text}");
        } else if self.tree.weight != total {
            text.push_str(&format!(" of {}", self.weight_text(total)));
        }
        text.push_str(&format!(" {}", unit_name(profile.unit)));
        if let Some((event, _)) = profile.events.first() {
            text.push_str(&format!(" of {event}"));
        }
        text.push_str(&format!(", {}", self.selection.text(profile)));
        if self.tree.is_comparison() {
            text.push_str(", before to after");
        }
        if self.options.only != Only::All {
            text.push_str(&format!(", {} only", self.options.only.name(profile)));
        }
        text
    }

    /// A few words for `transform`, for a list of those applied.
    pub fn transform_text(&self, transform: &Transform) -> String {
        let (what, name) = self.transform_parts(transform);
        format!("{what} {name}")
    }

    /// What `transform` does, and to what.
    pub fn transform_parts(&self, transform: &Transform) -> (&'static str, String) {
        let last = |path: &[FuncId]| path.last().map_or("", |&f| self.label(f)).to_owned();
        match transform {
            Transform::FocusNode { path, .. } => ("focus node", last(path)),
            Transform::FocusFunction(f) => ("focus", self.label(*f).to_owned()),
            Transform::MergeNode(path) => ("merge node", last(path)),
            Transform::MergeFunction(f) => ("merge", self.label(*f).to_owned()),
            Transform::DropFunction(f) => ("drop", self.label(*f).to_owned()),
            Transform::CollapseSubtree(f) => ("collapse", self.label(*f).to_owned()),
            Transform::CollapseRecursion(f) => ("recursion", self.label(*f).to_owned()),
            Transform::CollapseDirectRecursion(f) => {
                ("direct recursion", self.label(*f).to_owned())
            }
            Transform::CollapseGroup { group, .. } => ("group", group.clone()),
        }
    }
}
