use crate::layout::{Chart, activity};
use crate::tree::{CallTree, Callees};
use crate::{Func, Profile, Stack, Thread, synthetic};
use std::ops::Range;
use std::sync::Arc;

fn call_tree(p: &Profile, threads: &[usize], range: &Range<f64>) -> CallTree {
    CallTree::new(p, &Arc::new(Callees::new(&p.stacks)), threads, range)
}

/// Samples at 1 to 5 ms: main;a, main;a, main;b, idle, main;a.
fn small() -> Profile {
    let mut p = Profile { range: 0.0..5.0, ..Profile::default() };
    for name in ["main", "a", "b"] {
        p.funcs.push(Func { name: name.into(), category: 0 });
    }
    let main = p.stacks.intern(Stack { prefix: None, func: 0 });
    let a = p.stacks.intern(Stack { prefix: Some(main), func: 1 });
    let b = p.stacks.intern(Stack { prefix: Some(main), func: 2 });
    p.threads.push(Thread {
        name: "t".into(),
        times: vec![1.0, 2.0, 3.0, 4.0, 5.0],
        stacks: vec![Some(a), Some(a), Some(b), None, Some(a)],
    });
    p
}

#[test]
fn tree_counts_and_order() {
    let p = small();
    let tree = call_tree(&p, &[0], &p.range);
    assert_eq!(tree.samples, 4);
    assert_eq!(tree.total, [4, 3, 1]);
    assert_eq!(tree.own, [0, 3, 1]);
    assert_eq!(tree.children(None), [0]);
    assert_eq!(tree.children(Some(0)), [1, 2]);
    assert!(tree.children(Some(1)).is_empty());
    assert!(tree.has_children(0) && !tree.has_children(1));
}

#[test]
fn range_between_samples_shows_what_was_running() {
    let p = small();
    let tree = call_tree(&p, &[0], &(2.2..2.8));
    assert_eq!((tree.samples, tree.total[2]), (1, 1));
    assert_eq!(call_tree(&p, &[0], &(1.0..3.0)).samples, 2);
}

#[test]
fn stack_chart_joins_calls_and_breaks_at_idle() {
    let p = small();
    let chart = Chart::stack_chart(&p, &p.threads[0]);
    let spans = |row: usize| -> Vec<_> {
        chart.rows[row].iter().map(|s| (s.start, s.end, s.stack)).collect()
    };
    assert_eq!(spans(0), [(0.0, 3.0, 0), (4.0, 5.0, 0)]);
    assert_eq!(spans(1), [(0.0, 2.0, 1), (2.0, 3.0, 2), (4.0, 5.0, 1)]);
    assert_eq!(chart.at(1, 2.5).unwrap().stack, 2);
    assert!(chart.at(1, 3.5).is_none());
}

#[test]
fn activity_is_the_busy_part() {
    let p = small();
    assert_eq!(activity(&p, &p.threads[0], &p.range, 5), [1.0, 1.0, 1.0, 0.0, 1.0]);
    assert_eq!(activity(&p, &p.threads[0], &(2.0..4.0), 1), [0.5]);
}

#[test]
fn visible_covers_every_box_once_with_bounded_work() {
    let p = synthetic::profile(2, 100_000);
    let chart = Chart::stack_chart(&p, &p.threads[0]);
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
    let tree = call_tree(&p, &[0], &p.range);
    let chart = Chart::flame_graph(&tree, 0.0);
    let width: f64 = chart.rows[0].iter().map(|s| s.end - s.start).sum();
    assert_eq!(width, tree.samples as f64);
    assert_eq!(chart.len(), tree.total.iter().filter(|&&t| t > 0).count());
    for row in &chart.rows {
        assert!(row.windows(2).all(|w| w[0].end <= w[1].start));
    }
}

#[test]
fn flame_graph_leaves_out_only_small_calls() {
    let p = synthetic::profile(1, 5_000);
    let tree = call_tree(&p, &[0], &p.range);
    let chart = Chart::flame_graph(&tree, 10.0);
    assert_eq!(chart.len(), tree.total.iter().filter(|&&t| t >= 10).count());
}

#[test]
fn narrow_boxes_join_but_wide_ones_stay_apart() {
    let spans = [(0.0, 10.0), (10.0, 10.1), (10.1, 10.2), (10.2, 12.4), (50.0, 50.1), (50.1, 60.0)];
    let row = spans.map(|(start, end)| crate::layout::Span { start, end, stack: 0 }).to_vec();
    let chart = Chart { rows: vec![row] };
    let visible = chart.visible(0, &(0.0..100.0), 100.0, 1.0);
    let runs: Vec<_> = visible.iter().map(|v| (v.first, v.count)).collect();
    assert_eq!(runs, [(0, 1), (1, 2), (3, 1), (4, 1), (5, 1)]);
}
