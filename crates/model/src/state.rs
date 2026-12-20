//! What an interface shows of a profile: which samples, and how their stacks
//! are transformed.

use crate::text::{time_text, unit_name, weight_text};
use crate::tree::CallTree;
use crate::view::{Transform, View, ViewOptions};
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
            let Some(next) = next.filter(|&id| self.tree.total[id as usize] > 0.0) else { break };
            node = Some(next);
        }
        node
    }

    /// The call node of `func` with the most samples.
    pub fn main_node(&self, func: FuncId) -> Option<NodeId> {
        let nodes = (0..self.view.nodes.len() as NodeId).filter(|&id| self.view.func(id) == func);
        // Among equals, the first.
        let total = |id: NodeId| self.tree.total[id as usize];
        nodes.filter(|&id| total(id) > 0.0).rev().max_by(|&a, &b| total(a).total_cmp(&total(b)))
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
        if self.tree.weight != total {
            text.push_str(&format!(" of {}", self.weight_text(total)));
        }
        text.push_str(&format!(" {}", unit_name(profile.unit)));
        if let Some((event, _)) = profile.events.first() {
            text.push_str(&format!(" of {event}"));
        }
        text.push_str(&format!(", {}", self.selection.text(profile)));
        text
    }

    /// A few words for `transform`, for a list of those applied.
    pub fn transform_text(&self, transform: &Transform) -> String {
        let last = |path: &[FuncId]| path.last().map_or("", |&f| self.label(f)).to_owned();
        let (what, name) = match transform {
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
        };
        format!("{what} {name}")
    }
}
