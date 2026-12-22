use crate::inverted::{InvertedId, InvertedTree};
use crate::layout::{Chart, Span, activity, activity_layers, pauses};
use crate::state::{Selection, State};
use crate::text::{brief_length, brief_time, round_times};
use crate::tree::CallTree;
use crate::view::{Only, Transform, View, ViewOptions, match_ranges};
use crate::{
    Frame, Func, FuncId, Kind, Marker, MarkerKind, Mode, Profile, Thread, stats, synthetic,
};
use std::collections::HashMap;
use std::ops::Range;

/// A profile with a thread for each list of stacks, whose functions are
/// letters, outermost first. A stack of "" is idle. Samples are 1 ms apart.
fn letters(threads: &[&[&str]]) -> Profile {
    let mut p = Profile::default();
    for (i, letter) in ('a'..='h').enumerate() {
        let group = if i < 3 { "abc" } else { "rest" };
        p.funcs.push(Func {
            name: letter.to_string(),
            group: Some(group.into()),
            ..Func::default()
        });
        p.frames.push(Frame { func: i as FuncId, ..Frame::default() });
    }
    for stacks in threads {
        let mut thread = Thread::default();
        for (i, stack) in stacks.iter().enumerate() {
            let items = stack.bytes().map(|b| (b - b'a') as u32);
            thread.stacks.push(p.stacks.intern_path(items));
            thread.times.push(i as f64 + 1.0);
        }
        p.range.end = p.range.end.max(stacks.len() as f64);
        p.threads.push(thread);
    }
    p
}

fn f(letter: char) -> FuncId {
    letter as u32 - 'a' as u32
}

fn plain(p: &Profile) -> View {
    View::new(p, &ViewOptions::default())
}

fn tree(p: &Profile, range: Option<&Range<f64>>) -> CallTree {
    CallTree::new(p, &plain(p), &[0], range)
}

/// The stacks of the first thread after `transforms`, with "-" if dropped.
fn transformed(p: &Profile, transforms: &[Transform]) -> Vec<String> {
    let options = ViewOptions { transforms: transforms.to_vec(), ..ViewOptions::default() };
    let view = View::new(p, &options);
    let name = |f: u32| p.funcs[f as usize].name.clone();
    let stacks = p.threads[0].stacks.iter().map(|&s| view.node(s));
    stacks
        .map(|n| n.map_or("-".into(), |n| view.nodes.items(n).into_iter().map(name).collect()))
        .collect()
}

#[test]
fn transforms_rewrite_stacks() {
    use Transform::*;
    let p = letters(&[&["abcd", "abab", "ad", "b", "abbc"]]);
    let path = |s: &str| s.chars().map(f).collect::<Vec<_>>();
    let check = |transform, expected: [&str; 5]| {
        assert_eq!(transformed(&p, std::slice::from_ref(&transform)), expected, "{transform:?}");
    };
    check(FocusFunction(f('b')), ["bcd", "bab", "-", "b", "bbc"]);
    check(FocusNode { path: path("ab"), inverted: false }, ["bcd", "bab", "-", "-", "bbc"]);
    check(FocusNode { path: path("cb"), inverted: true }, ["-", "-", "-", "-", "abb"]);
    check(FocusNode { path: path("ba"), inverted: true }, ["-", "aba", "-", "-", "-"]);
    check(MergeFunction(f('b')), ["acd", "aa", "ad", "-", "ac"]);
    check(MergeNode(path("ab")), ["acd", "aab", "ad", "b", "abc"]);
    check(DropFunction(f('c')), ["-", "abab", "ad", "b", "-"]);
    check(CollapseSubtree(f('b')), ["ab", "ab", "ad", "b", "ab"]);
    check(CollapseRecursion(f('b')), ["abcd", "ab", "ad", "b", "abc"]);
    check(CollapseDirectRecursion(f('b')), ["abcd", "abab", "ad", "b", "abc"]);
    assert_eq!(
        transformed(&p, &[MergeFunction(f('a')), FocusFunction(f('c'))]),
        ["cd", "-", "-", "-", "c"]
    );
}

#[test]
fn groups_collapse_into_one_function() {
    let mut p = letters(&[&["abcd", "dab", "dada"]]);
    let func = p.group_func("abc");
    assert_eq!(p.group_func("abc"), func);
    let collapse = Transform::CollapseGroup { group: "abc".into(), func };
    assert_eq!(transformed(&p, &[collapse]), ["abcd", "dabc", "dabcdabc"]);
}

#[test]
fn filters_keep_whole_stacks() {
    let p = letters(&[&["abc", "ad", "b"]]);
    let options = ViewOptions { filter: Some("C, d".into()), ..ViewOptions::default() };
    let view = View::new(&p, &options);
    let shown: Vec<_> = p.threads[0].stacks.iter().map(|&s| view.node(s).is_some()).collect();
    assert_eq!(shown, [true, true, false]);
}

#[test]
fn tree_counts_and_order() {
    let p = letters(&[&["ab", "ab", "ac", "", "ab"]]);
    let view = plain(&p);
    let tree = tree(&p, None);
    assert_eq!(tree.weight, 4.0);
    let root = tree.children(None);
    assert_eq!(root.len(), 1);
    let names: Vec<_> = tree.children(Some(root[0])).iter().map(|&n| view.func(n)).collect();
    assert_eq!(names, [f('b'), f('c')]);
    assert_eq!((tree.own[root[0] as usize], tree.total[root[0] as usize]), (0.0, 4.0));
    assert!(tree.has_children(root[0]));
}

#[test]
fn inverted_trees_start_at_the_innermost_function() {
    let p = letters(&[&["ab", "cb", "a"]]);
    let view = plain(&p);
    let mut tree = InvertedTree::new(&view, &tree(&p, None));
    let roots = tree.children(&view, None);
    let row = |tree: &InvertedTree, n| (tree.func(n), tree.total(n));
    let rows: Vec<_> = roots.clone().map(|n| row(&tree, n)).collect();
    assert_eq!(rows, [(f('b'), 2.0), (f('a'), 1.0)]);
    let callers = tree.children(&view, Some(roots.start));
    let rows: Vec<_> = callers.clone().map(|n| row(&tree, n)).collect();
    assert_eq!(rows, [(f('a'), 1.0), (f('c'), 1.0)]);
    assert_eq!(tree.children(&view, Some(roots.start)), callers);
    assert!(tree.children(&view, Some(callers.start)).is_empty());
}

/// Every path of an inverted tree, against counting the reversed stacks.
#[test]
fn inverted_trees_agree_with_counting() {
    let profile = crate::synthetic::profile(1, 500);
    let view = plain(&profile);
    let mut counts: HashMap<Vec<FuncId>, f64> = HashMap::new();
    for stack in &profile.threads[0].stacks {
        let Some(node) = view.node(*stack) else { continue };
        let mut path = view.nodes.items(node);
        path.reverse();
        for end in 1..=path.len() {
            *counts.entry(path[..end].to_vec()).or_default() += 1.0;
        }
    }
    let mut tree = InvertedTree::new(&view, &tree(&profile, None));
    let mut found = HashMap::new();
    let mut pending: Vec<(InvertedId, Vec<FuncId>)> =
        tree.children(&view, None).map(|n| (n, Vec::new())).collect();
    while let Some((node, mut path)) = pending.pop() {
        path.push(tree.func(node));
        assert!(found.insert(path.clone(), tree.total(node)).is_none());
        pending.extend(tree.children(&view, Some(node)).map(|n| (n, path.clone())));
    }
    assert_eq!(found, counts);
}

#[test]
fn weights_and_threads_add_up() {
    let mut p = letters(&[&["ab", "a"], &["b", "ab"]]);
    p.threads[0].weights = vec![10.0, 0.5];
    let tree = CallTree::new(&p, &plain(&p), &[0, 1], None);
    assert_eq!(tree.weight, 12.5);
    assert_eq!(p.threads[0].total(), 10.5);
}

#[test]
fn functions_count_each_sample_once() {
    let p = letters(&[&["aba", "ab", "b"]]);
    let stats = stats::functions(&p, &plain(&p), &tree(&p, None));
    let rows: Vec<_> = stats.iter().map(|s| (s.func, s.own, s.total)).collect();
    assert_eq!(rows, [(f('b'), 2.0, 3.0), (f('a'), 1.0, 2.0)]);
}

#[test]
fn neighbors_add_up_to_the_total() {
    let p = letters(&[&["abcb", "ab", "b", "dbe", "a"]]);
    let n = stats::neighbors(&plain(&p), &tree(&p, None), f('b'));
    assert_eq!((n.own, n.total), (3.0, 4.0));
    assert_eq!(n.callers, [(Some(f('a')), 2.0), (None, 1.0), (Some(f('d')), 1.0)]);
    assert_eq!(n.callees, [(f('c'), 1.0), (f('e'), 1.0)]);
}

#[test]
fn labels_are_unique() {
    let mut p = Profile::default();
    for (name, group, file) in [
        ("main", Some("app"), None),
        ("main", Some("lib"), None),
        ("x", None, None),
        ("y", None, Some("/a/y.c")),
        ("y", None, Some("/b/y.c")),
    ] {
        p.funcs.push(Func {
            name: name.into(),
            group: group.map(str::to_owned),
            file: file.map(str::to_owned),
            line: Some(3),
            ..Func::default()
        });
    }
    assert_eq!(p.labels(), ["main (app)", "main (lib)", "x", "y (y.c:3)", "y (y.c:3) <2>"]);
}

#[test]
fn range_between_samples_shows_what_was_running() {
    let p = letters(&[&["ab", "ab", "ac", "", "ab"]]);
    let weight = |range: Range<f64>| tree(&p, Some(&range)).weight;
    assert_eq!(weight(2.2..2.8), 1.0);
    assert_eq!(weight(1.0..3.0), 2.0);
    assert_eq!(weight(3.1..3.9), 0.0);
}

#[test]
fn stack_chart_joins_calls_and_breaks_at_idle() {
    let p = letters(&[&["ab", "ab", "ac", "", "ab"]]);
    let view = plain(&p);
    let chart = Chart::stack_chart(&p, &view, &p.threads[0]);
    let spans = |row: usize| -> Vec<_> {
        chart.rows[row].iter().map(|s| (s.start, s.end, view.func(s.node))).collect()
    };
    assert_eq!(spans(0), [(0.0, 3.0, f('a')), (4.0, 5.0, f('a'))]);
    assert_eq!(spans(1), [(0.0, 2.0, f('b')), (2.0, 3.0, f('c')), (4.0, 5.0, f('b'))]);
    assert_eq!(view.func(chart.at(1, 2.5).unwrap().node), f('c'));
    assert!(chart.at(1, 3.5).is_none());
}

#[test]
fn activity_is_the_busy_part() {
    let p = letters(&[&["ab", "ab", "ac", "", "ab"]]);
    assert_eq!(activity(&p, &p.threads[0], &p.range, 5), [1.0, 1.0, 1.0, 0.0, 1.0]);
    assert_eq!(activity(&p, &p.threads[0], &(2.0..4.0), 1), [0.5]);
}

#[test]
fn visible_covers_every_box_once_with_bounded_work() {
    let p = synthetic::profile(2, 100_000);
    let chart = Chart::stack_chart(&p, &plain(&p), &p.threads[0]);
    assert!(chart.len() > 100_000, "only {} boxes", chart.len());
    for row in 0..chart.rows.len() {
        let visible = chart.visible(row, &p.range, 1000.0, 1.0);
        // Of any two in a row, one takes a pixel or more.
        assert!(visible.len() <= 2002, "{} boxes", visible.len());
        let mut next = 0;
        for v in &visible {
            assert_eq!(v.first, next);
            next += v.count;
        }
        assert_eq!(next, chart.rows[row].len());
        assert!(visible.windows(2).all(|w| w[0].x + w[0].width <= w[1].x + 0.01));
    }
}

#[test]
fn flame_graph_matches_tree() {
    let p = synthetic::profile(1, 5_000);
    let tree = tree(&p, None);
    let chart = Chart::flame_graph(&tree, 0.0);
    let width: f64 = chart.rows[0].iter().map(|s| s.end - s.start).sum();
    assert_eq!(width, tree.weight);
    assert_eq!(chart.len(), tree.total.iter().filter(|&&t| t > 0.0).count());
    for row in &chart.rows {
        assert!(row.windows(2).all(|w| w[0].end <= w[1].start));
    }
    // Without small calls.
    let chart = Chart::flame_graph(&tree, 10.0);
    assert_eq!(chart.len(), tree.total.iter().filter(|&&t| t >= 10.0).count());
    // Only a part.
    let view = plain(&p);
    let whole = Chart::flame_graph(&tree, 0.0);
    for span in whole.rows[2].iter().take(20) {
        let range = Chart::flame_span(&view, &tree, span.node);
        assert_eq!(range, span.start..span.end);
        let part = Chart::flame_graph_in(&tree, 0.0, &range);
        for (row, spans) in part.rows.iter().enumerate() {
            let inside = |s: &&Span| s.start < range.end && s.end > range.start;
            assert!(whole.rows[row].iter().filter(inside).eq(spans));
        }
    }
}

#[test]
fn narrow_boxes_join_but_wide_ones_stay_apart() {
    let spans = [(0.0, 10.0), (10.0, 10.1), (10.1, 10.2), (10.2, 12.4), (50.0, 50.1), (50.1, 60.0)];
    let chart =
        Chart { rows: vec![spans.map(|(start, end)| Span { start, end, node: 0 }).to_vec()] };
    let visible = chart.visible(0, &(0.0..100.0), 100.0, 1.0);
    let runs: Vec<_> = visible.iter().map(|v| (v.first, v.count)).collect();
    assert_eq!(runs, [(0, 1), (1, 2), (3, 1), (4, 1), (5, 1)]);
}

/// What `stats` says, against counting the functions of each sample.
#[test]
fn stats_agree_with_counting() {
    let profile = crate::synthetic::profile(2, 3000);
    let recursive = ViewOptions {
        // Make functions recursive, which is what is hard to count.
        transforms: (0..4).map(Transform::MergeFunction).collect(),
        ..ViewOptions::default()
    };
    for options in [ViewOptions::default(), recursive] {
        let view = View::new(&profile, &options);
        let tree = CallTree::new(&profile, &view, &[0, 1], None);
        let n = profile.funcs.len();
        let (mut own, mut total) = (vec![0.0; n], vec![0.0; n]);
        let mut paths = Vec::new();
        for stack in profile.threads.iter().flat_map(|t| &t.stacks) {
            let Some(node) = view.node(*stack) else { continue };
            let path = view.nodes.items(node);
            own[*path.last().unwrap() as usize] += 1.0;
            let mut funcs = path.clone();
            funcs.sort_unstable();
            funcs.dedup();
            funcs.iter().for_each(|&f| total[f as usize] += 1.0);
            paths.push(path);
        }
        let stats = stats::functions(&profile, &view, &tree);
        assert_eq!(stats.len(), total.iter().filter(|&&t| t > 0.0).count());
        for row in &stats {
            let f = row.func as usize;
            assert_eq!((row.own, row.total), (own[f], total[f]));
            let found = stats::neighbors(&view, &tree, row.func);
            assert_eq!((found.own, found.total), (own[f], total[f]));
            let (mut callers, mut callees) = (HashMap::new(), HashMap::new());
            for path in &paths {
                let Some(i) = path.iter().position(|&g| g == row.func) else { continue };
                *callers.entry(i.checked_sub(1).map(|i| path[i])).or_insert(0.0) += 1.0;
                if let Some(&callee) = path.get(i + 1) {
                    *callees.entry(callee).or_insert(0.0) += 1.0;
                }
            }
            assert_eq!(found.callers.into_iter().collect::<HashMap<_, f64>>(), callers);
            assert_eq!(found.callees.into_iter().collect::<HashMap<_, f64>>(), callees);
        }
    }
}

/// Views without changes are made in another way, with the same result.
#[test]
fn plain_views_are_like_rewritten_ones() {
    let profile = crate::synthetic::profile(1, 3000);
    let plain = View::new(&profile, &ViewOptions::default());
    let transforms = vec![Transform::MergeFunction(FuncId::MAX)];
    let other = View::new(&profile, &ViewOptions { transforms, ..ViewOptions::default() });
    assert_eq!(plain.nodes.len(), other.nodes.len());
    for stack in &profile.threads[0].stacks {
        let items = |view: &View| view.node(*stack).map(|node| view.nodes.items(node));
        assert_eq!(items(&plain), items(&other));
    }
}

#[test]
fn samples_do_not_stand_for_time_spent_waiting() {
    let mut p = letters(&[&["ab", "ab", "ab", "ab", "ac", "ac"]]);
    p.threads[0].times = vec![1.0, 2.0, 3.0, 4.0, 20.0, 21.0];
    p.threads[0].cpu = vec![None, Some(1.0), Some(1.0), Some(0.5), Some(2.0), Some(1.0)];
    p.range = 0.0..21.0;
    p.mode = Mode::Cpu;
    p.find_starts();
    let t = &p.threads[0];
    assert_eq!(t.starts, [0.0, 1.0, 2.0, 3.0, 18.0, 20.0]);
    assert_eq!(t.samples_in(Some(&(6.0..10.0))).len(), 0);
    assert_eq!(t.samples_in(Some(&(6.0..19.0))), 4..5);
    assert_eq!((t.sample_at(10.0), t.sample_at(18.5), t.sample_at(22.0)), (None, Some(4), None));
    let busy = activity(&p, t, &p.range, 7);
    assert_eq!(busy, [1.0, 0.5 / 3.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    let view = plain(&p);
    let chart = Chart::stack_chart(&p, &view, &p.threads[0]);
    let spans: Vec<_> = chart.rows[0].iter().map(|s| (s.start, s.end)).collect();
    assert_eq!(spans, [(0.0, 4.0), (18.0, 21.0)]);
    // If all threads are sampled, it was really running, if only to wait.
    p.mode = Mode::Time;
    p.find_starts();
    assert_eq!(p.threads[0].starts[4], 4.0);
}

#[test]
fn pauses_are_garbage_collections() {
    let mut p = letters(&[&["a", "a", "a", "a"]]);
    let gc = |start, end| Marker {
        kind: MarkerKind::Gc,
        thread: None,
        name: "GC".into(),
        start,
        end: Some(end),
        details: None,
        phases: Vec::new(),
    };
    p.markers = vec![gc(0.5, 1.5), Marker { kind: MarkerKind::User, ..gc(2.0, 3.0) }];
    assert_eq!(pauses(&p, &(0.0..4.0), 4), [0.5, 0.5, 0.0, 0.0]);
}

#[test]
fn page_events() {
    use crate::markers::{PageEvent, page_events};
    let mut p = letters(&[&["a", "a"], &["a"]]);
    let marker = |kind, thread, name: &str, start, end| Marker {
        kind,
        thread: Some(thread),
        name: name.into(),
        start,
        end: Some(end),
        details: None,
        phases: Vec::new(),
    };
    let user = MarkerKind::User;
    p.markers = vec![
        marker(user, 0, "FirstContentfulPaint", 0.0, 2.5),
        marker(user, 0, "Load", 3.0, 3.5),
        marker(user, 0, "DOMContentLoaded", 2.0, 2.1),
        marker(user, 1, "Load", 1.0, 1.5),
        marker(user, 0, "Other", 1.0, 1.5),
    ];
    // Only of threads that made requests.
    assert_eq!(page_events(&p, &[0, 1]), []);
    p.markers.push(marker(MarkerKind::Network, 0, "Load 1: x.org", 0.0, 1.0));
    let events = [
        (2.0, PageEvent::DomContentLoaded),
        (2.5, PageEvent::FirstContentfulPaint),
        (3.0, PageEvent::Load),
    ];
    assert_eq!(page_events(&p, &[0]), events);
}

#[test]
fn callers_and_callees_merge() {
    let p = letters(&[&["abc", "abc", "dbe", "b", "abcb", "ad"]]);
    let view = plain(&p);
    let tree = CallTree::new(&p, &view, &[0], None);
    let b = p.funcs.iter().position(|f| f.name == "b").unwrap() as FuncId;
    let text = |merged: &stats::Merged| -> Vec<String> {
        let nodes = 0..merged.view.nodes.len();
        let name = |f: u32| p.funcs[f as usize].name.as_str();
        let mut lines: Vec<_> = nodes
            .map(|id| {
                let path: String =
                    merged.view.nodes.items(id as u32).into_iter().map(name).collect();
                format!("{path} {} {}", merged.tree.own[id], merged.tree.total[id])
            })
            .collect();
        lines.sort();
        lines
    };
    // Recursive calls are part of the outermost one.
    let callees = stats::merged_callees(&view, &tree, b);
    assert_eq!(text(&callees), ["b 1 5", "bc 2 3", "bcb 1 1", "be 1 1"]);
    let callers = stats::merged_callers(&view, &tree, b);
    assert_eq!(text(&callers), ["b 1 5", "ba 3 3", "bd 1 1"]);
    assert_eq!((callers.tree.weight, callees.tree.weight), (5.0, 5.0));
}

#[test]
fn activity_is_split_in_layers() {
    let p = letters(&[&["a", "ab", "", "b"]]);
    let view = View::new(&p, &ViewOptions::default());
    let thread = &p.threads[0];
    let running = |i: usize| view.node(thread.stacks[i]).map_or(0, |n| view.func(n) as usize);
    let layers = activity_layers(&p, thread, &(0.0..4.0), 2, 2, running);
    assert_eq!(layers, [[0.5, 0.0], [0.5, 0.5]]);
    assert_eq!(activity(&p, thread, &(0.0..4.0), 2), [1.0, 0.5]);
}

#[test]
fn nodes_below_a_path() {
    let p = letters(&[&["ab", "abc", "b", "cab"]]);
    let state = State::new(p, Selection { threads: vec![0], range: None }, ViewOptions::default());
    let below = |path: &[FuncId], inverted| -> Vec<String> {
        let below = state.nodes_below(path, inverted);
        let ids = (0..below.len()).filter(|&id| below[id]);
        let name = |id: usize| state.view.nodes.items(id as u32);
        ids.map(|id| name(id).into_iter().map(|f| state.label(f)).collect()).collect()
    };
    assert_eq!(below(&[0, 1], false), ["ab", "abc"]);
    assert_eq!(below(&[1], false), ["b"]);
    assert!(below(&[2, 1], false).is_empty());
    assert_eq!(below(&[1, 0], true), ["ab", "cab"]);
    assert_eq!(below(&[1], true), ["ab", "b", "cab"]);
}

#[test]
fn times_in_brief() {
    let brief = [0.0, 0.06, 6.71, 444.0, 999.7, 2081.0, 61_000.0, 120_000.0].map(brief_length);
    assert_eq!(brief, ["0ms", "60µs", "6.7ms", "444ms", "1.0s", "2.1s", "1min1s", "2min"]);
    assert_eq!(brief_time(800.0, 200.0), "800ms");
    assert_eq!(brief_time(1000.0, 200.0), "1.0s");
    let (times, step) = round_times(&(150.0..900.0), 130.0);
    assert_eq!((times, step), (vec![200.0, 400.0, 600.0, 800.0], 200.0));
}

#[test]
fn where_matches_are() {
    assert_eq!(match_ranges("AB, b", "cabAb"), [1..3, 3..5]);
    assert!(match_ranges(" ,", "cab").is_empty());
}

#[test]
fn columns_have_the_box_in_their_middle() {
    let span = |start, end| Span { start, end, node: 0 };
    let row = vec![span(0.0, 30.0), span(30.0, 34.0), span(34.0, 36.0), span(62.0, 80.0)];
    let chart = Chart { rows: vec![row] };
    assert_eq!(chart.columns(0, &(0.0..100.0), 10), [(0..3, 0), (3..4, 2), (6..8, 3)]);
    assert_eq!(chart.columns(0, &(20.0..40.0), 4), [(0..2, 0), (2..3, 1)]);
    assert_eq!(chart.columns(1, &(0.0..100.0), 10), []);
    // As if each column were looked up.
    let profile = synthetic::profile(1, 3000);
    let view = View::new(&profile, &ViewOptions::default());
    let chart = Chart::stack_chart(&profile, &view, &profile.threads[0]);
    let range = profile.range.start + 3.0..profile.range.end * 0.7;
    for row in 0..chart.rows.len() {
        let columns = chart.columns(row, &range, 777);
        let size = (range.end - range.start) / 777.0;
        for column in 0..777 {
            let middle = range.start + (column as f64 + 0.5) * size;
            let found = columns.iter().find(|(columns, _)| columns.contains(&column));
            assert_eq!(found.map(|&(_, i)| &chart.rows[row][i]), chart.at(row, middle));
        }
    }
}

#[test]
fn only_code_or_native() {
    // a and b are native, c and d code, and e native code shown with it. f
    // is code that a JIT compiler made.
    let mut p = letters(&[&["abc", "abcd", "abe", "ab", "acfb"]]);
    for (letter, kind) in [('a', Kind::Foreign), ('b', Kind::Foreign), ('e', Kind::Foreign)] {
        p.funcs[f(letter) as usize].kind = kind;
    }
    p.funcs[f('e') as usize].with_code = true;
    p.funcs[f('f') as usize] =
        Func { name: "0x7f00".into(), kind: Kind::Unknown, ..Func::default() };
    assert!(p.mixes_code());
    let shown = |only: Only| {
        let view = View::new(&p, &ViewOptions { only, ..ViewOptions::default() });
        let name = |f: u32| p.funcs[f as usize].name.clone();
        let stacks = p.threads[0].stacks.iter().map(|&s| view.node(s));
        stacks
            .map(|n| n.map_or("-".into(), |n| view.nodes.items(n).into_iter().map(name).collect()))
            .collect::<Vec<String>>()
    };
    assert_eq!(shown(Only::All), ["abc", "abcd", "abe", "ab", "ac0x7f00b"]);
    assert_eq!(shown(Only::Code), ["c", "cd", "e", "-", "c"]);
    assert_eq!(shown(Only::Native), ["ab", "ab", "abe", "ab", "ab"]);
    let mut state = State::new(p.clone(), Selection::all(&p), ViewOptions::default());
    assert_eq!(state.cycle_only(), "Showing only Code");
    assert!(state.summary().ends_with(", Code only"), "{}", state.summary());
    assert_eq!(state.tree.weight, 4.0);
    assert_eq!(state.cycle_only(), "Showing only Native");
    assert_eq!(state.cycle_only(), "Showing all frames");
    assert_eq!(state.only(), Only::All);
}

#[test]
fn counters() {
    // Memory allocated and freed, and CPU used, 10 ms apart from 10 ms.
    let times = vec![10.0, 20.0, 30.0, 40.0];
    let memory = crate::Counter {
        kind: crate::CounterKind::Accumulated,
        times: times.clone(),
        counts: vec![100.0, 50.0, -120.0, 20.0],
        ..crate::Counter::default()
    };
    let cpu = crate::Counter {
        kind: crate::CounterKind::Rate,
        times,
        counts: vec![5.0, 10.0, 0.0, 20.0],
        ..crate::Counter::default()
    };
    assert_eq!(memory.values(5.0), [100.0, 150.0, 30.0, 50.0]);
    assert_eq!(cpu.values(5.0), [1.0, 1.0, 0.0, 2.0]);
    // With the samples just outside the range.
    assert_eq!(memory.scale(&memory.levels(), &(0.0..100.0)), (30.0, 150.0));
    assert_eq!(memory.scale(&memory.levels(), &(21.0..29.0)), (30.0, 150.0));
    assert_eq!(memory.scale(&memory.levels(), &(0.0..15.0)), (100.0, 150.0));
    assert_eq!(cpu.scale(&cpu.values(5.0), &(0.0..25.0)), (0.0, 1.0));
    // A level stays until the next; a rate is of the time before it.
    assert_eq!(memory.sample_at(25.0, 5.0), Some(1));
    assert_eq!(memory.sample_at(5.0, 5.0), None);
    assert_eq!(memory.sample_at(44.0, 5.0), Some(3));
    assert_eq!(memory.sample_at(46.0, 5.0), None);
    assert_eq!(cpu.sample_at(25.0, 5.0), Some(2));
    assert_eq!(cpu.sample_at(6.0, 5.0), Some(0));
    assert_eq!(cpu.sample_at(41.0, 5.0), None);
}
