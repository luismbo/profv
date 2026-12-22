use crate::app::App;
use crate::system::Request;
use model::state::{Selection, State};
use model::view::ViewOptions;
use model::{Frame, Func, FuncId, Profile, Thread};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// Show threads of stacks, whose functions are separated by semicolons.
fn app(threads: &[(&str, &[&str])]) -> App {
    let mut p = Profile { group_label: "library".into(), ..Profile::default() };
    for (name, stacks) in threads {
        let mut thread = Thread { name: (*name).into(), ..Thread::default() };
        for stack in *stacks {
            let mut id = None;
            for name in stack.split(';') {
                let known = p.funcs.iter().position(|f| f.name == name);
                let func = known.unwrap_or_else(|| {
                    let group = name.starts_with("lib").then(|| "libx".to_owned());
                    p.funcs.push(Func { name: name.into(), group, ..Func::default() });
                    let func = (p.funcs.len() - 1) as FuncId;
                    p.frames.push(Frame { func, ..Frame::default() });
                    func as usize
                });
                id = Some(p.stacks.intern(id, func as u32));
            }
            thread.stacks.push(id);
        }
        p.threads.push(thread);
    }
    let selection = Selection::all(&p);
    App::new(State::new(p, selection, ViewOptions::default()))
}

fn example() -> App {
    app(&[
        ("main", &["main;parse;read", "main;parse;read", "main;parse;alloc", "main;alloc"]),
        ("worker", &["run;libwait", "run;libwait;libpoll"]),
    ])
}

fn press(app: &mut App, keys: &str) {
    keys.split(' ').for_each(|key| app.key(key));
}

fn screen_of(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let line = |y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>();
    (0..height).map(|y| line(y).trim_end().to_owned()).collect()
}

fn screen(app: &mut App) -> Vec<String> {
    screen_of(app, 100, 30)
}

/// The names in the rows of the view, with their indentation, and a star
/// after the selected one.
fn names(app: &mut App) -> Vec<String> {
    let lines = screen(app);
    let column = lines.iter().position(|l| l.contains("Function") && l.contains('%')).unwrap();
    let start = lines[column].chars().position(|c| c == 'F').unwrap() - 2;
    let (cursor, count) = app.cursor();
    let selected = cursor.selected;
    let rows = lines[column + 1..].iter().take(count).enumerate();
    rows.map(|(i, line)| {
        let name: String = line.chars().skip(start).collect();
        format!("{}{}", name.trim_end(), if i == selected { " *" } else { "" })
    })
    .collect()
}

#[test]
fn call_tree() {
    let mut app = example();
    let lines = screen(&mut app);
    assert_eq!(lines[0], " Call tree: 6 samples, all 2 threads");
    assert_eq!(lines[1], "     Total      %       Self   Function");
    assert_eq!(lines[2], "         4  66.7%          - ▾ main");
    assert_eq!(lines[4], "         2  33.3%          2       read");
    let hot = ["▾ main *", "  ▾ parse", "      read", "      alloc", "    alloc", "▸ run"];
    assert_eq!(names(&mut app), hot);
    press(&mut app, "TAB");
    assert_eq!(names(&mut app), ["▸ main *", "▸ run"]);
    press(&mut app, "<right> <right>");
    assert_eq!(names(&mut app)[1], "  ▾ parse *");
    press(&mut app, "<left> <left>");
    assert_eq!(names(&mut app)[..2], ["▾ main *", "  ▸ parse"]);
    press(&mut app, "> *");
    assert_eq!(names(&mut app)[3..], ["▾ run *", "  ▾ libwait", "      libpoll"]);
    // Collapsed, then hot, then all. The selected one stays.
    press(&mut app, "n n S-TAB");
    assert_eq!(names(&mut app), ["▸ main", "▸ run *"]);
    press(&mut app, "S-TAB");
    assert_eq!(names(&mut app).len(), 8);
}

#[test]
fn inverted_tree() {
    let mut app = example();
    press(&mut app, "n n n i");
    assert!(screen(&mut app)[0].starts_with(" Inverted call tree"));
    let roots = names(&mut app);
    assert_eq!(roots.len(), 4);
    assert!(roots.contains(&"▸ alloc *".to_owned()), "{roots:?}");
    press(&mut app, "*");
    let all = names(&mut app);
    assert!(all.contains(&"  ▾ parse".to_owned()) && all.contains(&"      main".to_owned()));
    // Focusing on parse's calls to alloc leaves one sample.
    let parse = all.iter().position(|name| name == "  ▾ parse").unwrap();
    app.tree.cursor.selected = parse;
    press(&mut app, "F");
    assert_eq!(app.state.tree.weight, 1.0);
    assert_eq!(names(&mut app)[0], "▾ parse *");
    press(&mut app, "M");
    assert!(app.message.contains("inverted"));
}

#[test]
fn transforms_keep_the_place() {
    let mut app = example();
    let before = names(&mut app);
    press(&mut app, "n f");
    assert_eq!(names(&mut app), ["▾ parse *", "    read", "    alloc"]);
    assert_eq!(screen(&mut app)[1], " › focus parse");
    press(&mut app, "n d");
    assert_eq!(names(&mut app), ["▾ parse *", "    alloc"]);
    assert_eq!(screen(&mut app)[1], " › focus parse › drop read");
    press(&mut app, "DEL");
    assert_eq!(names(&mut app), ["▾ parse", "    read *", "    alloc"]);
    press(&mut app, "DEL p");
    assert_eq!(names(&mut app), before);
    press(&mut app, "DEL");
    assert!(app.message.contains("no transforms"));
    // The merged one's caller is selected.
    press(&mut app, "n m");
    assert_eq!(names(&mut app)[0], "▾ main *");
    // Go back to the start, from several.
    press(&mut app, "d d");
    assert_eq!(app.state.tree.weight, 0.0);
    assert!(app.message.contains("No samples are left"));
    assert!(screen(&mut app).iter().any(|line| line.contains("Nothing to show")));
    press(&mut app, "f");
    assert!(app.message.contains("no function"));
    press(&mut app, "B");
    assert!(screen(&mut app).iter().any(|line| line.trim() == "drop main"));
    press(&mut app, "n o SPC t r a n s RET");
    assert!(app.state.transforms().is_empty());
    assert_eq!(app.state.tree.weight, 6.0);
}

#[test]
fn groups_collapse() {
    let mut app = example();
    press(&mut app, "C");
    assert!(app.message.contains("main has no library"));
    press(&mut app, "> * n C");
    assert_eq!(names(&mut app)[5..], ["▾ run", "    libx *"]);
    assert_eq!(screen(&mut app)[1], " › group libx");
}

#[test]
fn function_list_and_callers() {
    let mut app = example();
    press(&mut app, "3");
    let lines = screen(&mut app);
    assert_eq!(lines[1], "     ▾Self      %      Total      %  Function");
    assert!(names(&mut app).iter().any(|name| name.ends_with("main *")));
    press(&mut app, "O <");
    assert_eq!(names(&mut app)[0], "  main *");
    app.functions.select(app.state.labels.iter().position(|l| l == "alloc").map(|i| i as u32));
    press(&mut app, "RET");
    let lines = screen(&mut app);
    assert!(lines[0].starts_with(" Callers and callees"));
    let body: Vec<_> =
        lines[2..5].iter().map(|l| l.split_whitespace().collect::<Vec<_>>()).collect();
    assert_eq!(body[2], ["2", "100.0%", "alloc"]);
    assert!(body.contains(&vec!["1", "50.0%", "caller", "parse"]), "{body:?}");
    // Go to a caller, and back.
    press(&mut app, "p");
    let caller = app.selected();
    press(&mut app, "RET");
    assert_eq!(app.callers.as_ref().map(|c| c.func), caller);
    press(&mut app, "u");
    assert_eq!(app.state.label(app.callers.as_ref().unwrap().func), "alloc");
    // Dropping it leaves nothing to show there.
    press(&mut app, "d");
    assert!(app.callers.is_none() && app.message.contains("alloc has no samples"));
    assert!(screen(&mut app)[0].starts_with(" Function list"));
    press(&mut app, "RET q");
    assert!(!app.quit);
    press(&mut app, "q");
    assert!(app.quit);
}

#[test]
fn filter_and_search() {
    let mut app = example();
    press(&mut app, "/ p o l l RET");
    assert_eq!(names(&mut app), ["▸ run *"]);
    assert_eq!(screen(&mut app)[1], "  filter: poll");
    press(&mut app, "/ C-u RET < s P O L L , r e a d RET");
    assert_eq!(app.state.filter(), None);
    assert_eq!(app.message, "2 functions in 2 call nodes match");
    assert!(names(&mut app).contains(&"      read *".to_owned()));
    press(&mut app, "M-n");
    assert_eq!(names(&mut app).last().unwrap(), "      libpoll *");
    press(&mut app, "M-n");
    assert!(app.message.contains("No match after"));
    press(&mut app, "3");
    assert_eq!(names(&mut app).len(), 2);
    press(&mut app, "d < d");
    assert_eq!(screen(&mut app)[3], " No function matches the search: s changes it");
    // Cancelling changes nothing.
    press(&mut app, "s x ESC");
    assert_eq!(app.search.as_deref(), Some("POLL,read"));
}

#[test]
fn threads() {
    let mut app = example();
    press(&mut app, "T");
    let lines = screen(&mut app);
    assert!(lines.iter().any(|line| line.trim() == "worker  2"), "{lines:?}");
    press(&mut app, "w o r k RET");
    assert_eq!(screen(&mut app)[0], " Call tree: 2 of 6 samples, thread \"worker\"");
    press(&mut app, "T <up> <up> <up> RET");
    assert_eq!(app.state.tree.weight, 6.0);
    press(&mut app, "T z RET");
    assert_eq!(app.message, "Nothing matches");
}

#[test]
fn menus() {
    let mut app = example();
    press(&mut app, "?");
    let text = screen(&mut app).join("\n");
    for expected in ["1 call tree", "i       inverted [off]", "DEL undo transform", "q       quit"]
    {
        assert!(text.contains(expected), "{expected:?} in\n{text}");
    }
    assert!(!text.contains("sort by next column"));
    press(&mut app, "x");
    let text = screen(&mut app).join("\n");
    assert!(text.contains("Transform main") && text.contains("d drop samples with function"));
    press(&mut app, "Z");
    assert!(screen(&mut app).join("\n").contains("Z is not in this menu"));
    press(&mut app, "f");
    assert!(app.panel.is_none());
    assert_eq!(app.state.transforms().len(), 1);
}

#[test]
fn deep_trees_shift_and_small_screens_work() {
    let deep = (0..60).map(|i| format!("f{i}")).collect::<Vec<_>>().join(";");
    let mut app = app(&[("main", &[&deep])]);
    press(&mut app, ">");
    let lines = screen(&mut app);
    let last = lines.iter().rfind(|line| line.contains("f59")).unwrap();
    assert!(last.contains("  f59"), "{last:?}");
    assert!(lines.iter().any(|line| line.contains('‹')));
    for (width, height) in [(1, 1), (5, 3), (30, 5), (80, 8)] {
        for keys in ["?", "ESC T", "ESC /", "ESC x", "ESC 3", "RET", "q 1"] {
            press(&mut app, keys);
            screen_of(&mut app, width, height);
        }
    }
}

#[test]
fn mouse() {
    let mut app = example();
    screen(&mut app);
    let click = |row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 40,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.mouse(click(3));
    assert_eq!(names(&mut app)[1], "  ▾ parse *");
    app.mouse(click(3));
    assert_eq!(names(&mut app)[1], "  ▸ parse *");
    app.mouse(click(25));
    assert_eq!(names(&mut app)[1], "  ▸ parse *");
}

/// Like `names`, for the boxes of the flame graph.
fn boxes(app: &mut App) -> Vec<String> {
    let lines = screen_of(app, 60, 12);
    let details = lines.iter().position(|line| line.contains("self")).unwrap();
    lines[details + 1..11].iter().filter(|line| !line.is_empty()).cloned().collect()
}

#[test]
fn flame_graph() {
    let mut app = example();
    press(&mut app, "2");
    let lines = screen_of(&mut app, 60, 12);
    assert_eq!(lines[0], " Flame graph: 6 samples, all 2 threads");
    assert_eq!(lines[1], " 4 66.7%, self 0 0.0%  main");
    assert_eq!(lines[2], format!("{:<40}run", "main"));
    assert_eq!(lines[3], format!("{:<30}{:<10}libwait", "parse", "alloc"));
    assert_eq!(lines[4], format!("{:<20}{:<20}libpoll", "read", "alloc"));
    // Down to the main callee, aside to another caller's, and up.
    press(&mut app, "n n");
    assert_eq!(screen_of(&mut app, 60, 12)[1], " 2 33.3%, self 2 33.3%  read");
    press(&mut app, "<right> <right> p");
    assert_eq!(screen_of(&mut app, 60, 12)[1], " 2 33.3%, self 1 16.7%  libwait");
    press(&mut app, "RET");
    assert_eq!(boxes(&mut app), ["run", "libwait", "libpoll"]);
    press(&mut app, "RET");
    assert!(app.message.contains("u zooms out"));
    // The caller has the same samples, so this shows everything.
    press(&mut app, "u");
    assert_eq!(boxes(&mut app)[0], lines[2]);
    press(&mut app, "u");
    assert!(app.message.contains("whole graph"));
    press(&mut app, "[");
    assert_eq!(boxes(&mut app)[0], "run");
    press(&mut app, "] i");
    let lines = screen_of(&mut app, 60, 12);
    assert_eq!(lines[10], format!("{:<40}run", "main"));
    press(&mut app, "n");
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("run"));
}

#[test]
fn flame_graph_follows_other_views_and_transforms() {
    let mut app = example();
    let label = |app: &App| app.state.label(app.selected().unwrap()).to_owned();
    press(&mut app, "n n n 2");
    assert_eq!(label(&app), "alloc");
    // Focusing on this call leaves only it, and undoing that goes back.
    press(&mut app, "F");
    assert_eq!(boxes(&mut app), ["alloc"]);
    press(&mut app, "DEL p d");
    assert_eq!(app.state.transforms().len(), 1);
    assert_eq!(app.state.tree.weight, 3.0);
    assert_eq!(label(&app), "main");
    press(&mut app, "DEL");
    assert_eq!(label(&app), "parse");
    press(&mut app, "<right> 1");
    assert_eq!(names(&mut app)[4], "    alloc *");
    press(&mut app, "> 2 RET 3");
    assert_eq!(label(&app), "run");
    // What is outside of the zoom shows it all.
    app.functions.select(app.state.labels.iter().position(|l| l == "read").map(|i| i as u32));
    press(&mut app, "2");
    assert_eq!(label(&app), "read");
    assert!(app.flame.zoom.is_none());
    press(&mut app, "S");
    assert!(app.callers.is_some());
    press(&mut app, "q");
    assert_eq!(label(&app), "read");
    press(&mut app, "s p o l l RET");
    assert_eq!(label(&app), "libpoll");
    press(&mut app, "M-p");
    assert!(app.message.contains("No match before"));
}

#[test]
fn flame_graph_edges() {
    let deep = (0..60).map(|i| format!("f{i}")).collect::<Vec<_>>().join(";");
    let mut app = app(&[("main", &[&deep])]);
    press(&mut app, "2 >");
    assert!(screen_of(&mut app, 60, 12)[9].starts_with("f58") || app.flame.top > 0);
    assert!(screen_of(&mut app, 60, 12).iter().any(|line| line.starts_with("f59")));
    press(&mut app, "<");
    assert!(screen_of(&mut app, 60, 12)[2].starts_with("f0"));
    for (width, height) in [(1, 1), (5, 3), (30, 5), (80, 8)] {
        for keys in ["RET", "i > RET", "t", "? ESC", "d", "DEL"] {
            press(&mut app, keys);
            screen_of(&mut app, width, height);
        }
    }
    press(&mut app, "< d 2 n <right> RET u");
    assert!(screen(&mut app).iter().any(|line| line.contains("Nothing to show")));
    // Clicks select, and then zoom.
    let mut app = example();
    press(&mut app, "2");
    screen_of(&mut app, 60, 12);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 35,
        row: 3,
        modifiers: KeyModifiers::NONE,
    };
    app.mouse(click);
    assert_eq!(app.state.label(app.selected().unwrap()), "alloc");
    app.mouse(click);
    assert_eq!(boxes(&mut app), ["main", "alloc"]);
}

/// Two threads for 10 ms, with samples 1 ms apart.
fn timed() -> App {
    let app = app(&[
        ("main", &["a;b", "a;b", "a;c", "a;c", "a;c", "a;d", "a;d", "a;d", "a;b", "a;b"]),
        ("worker", &["w", "w", "w", "w", "w"]),
    ]);
    let mut p = app.state.profile;
    p.threads[0].times = (1..=10).map(f64::from).collect();
    p.threads[1].times = (6..=10).map(f64::from).collect();
    p.threads[1].starts = (5..10).map(f64::from).collect();
    p.range = 0.0..10.0;
    let selection = Selection::all(&p);
    App::new(State::new(p, selection, ViewOptions::default()))
}

/// The timeline has names in 8 columns, and 100 for the time.
fn strip(app: &mut App) -> Vec<String> {
    screen_of(app, 108, 30)[1..5].to_vec()
}

#[test]
fn timeline_shows_threads() {
    let mut app = timed();
    let lines = strip(&mut app);
    assert_eq!(lines[0], " Timeline");
    assert!(lines[1].starts_with("        ╷0 ms               ╷2 ms"), "{lines:?}");
    assert_eq!(lines[2], format!("main    {}", "▇".repeat(100)));
    assert_eq!(lines[3], format!("worker  {}{}", " ".repeat(50), "▇".repeat(50)));
    press(&mut app, "0");
    assert!(!screen(&mut app)[1].contains("Timeline"));
    // Without times, there is none.
    let mut app = example();
    press(&mut app, "0");
    assert!(app.message.contains("doesn't say when"));
    press(&mut app, "o");
    assert!(!app.timeline.open);
}

#[test]
fn timeline_moves_the_view() {
    let mut app = timed();
    press(&mut app, "o");
    strip(&mut app);
    press(&mut app, "<right>");
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("b"));
    app.timeline.column = 54;
    press(&mut app, "<right>");
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("d"));
    assert_eq!(strip(&mut app)[0], " Timeline · at 5.6 ms: d");
    press(&mut app, "n");
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("w"));
    app.timeline.column = 10;
    press(&mut app, "<right>");
    assert!(strip(&mut app)[0].ends_with("(idle)"));
    // Nothing was left out.
    assert_eq!(app.state.tree.weight, 15.0);
    press(&mut app, "ESC q");
    assert!(!app.timeline.open && !app.quit);
}

#[test]
fn timeline_selects_time() {
    let mut app = timed();
    press(&mut app, "n o");
    let before = names(&mut app);
    strip(&mut app);
    app.timeline.column = 20;
    let extend = vec!["S-<right>"; 29].join(" ");
    press(&mut app, &extend);
    let lines = strip(&mut app);
    assert!(!lines[0].contains(" at "));
    assert!(
        lines[0].contains("selected 2.0 ms to 5.0 ms (3.0 ms), main used 100% of a CPU"),
        "{lines:?}"
    );
    assert_eq!(app.state.tree.weight, 3.0);
    let title = screen_of(&mut app, 108, 30).remove(0);
    assert!(title.ends_with("3 of 15 samples, all 2 threads, 2.0 ms to 5.0 ms"));
    // What was selected before is there again without the selection.
    press(&mut app, "u");
    assert_eq!(names(&mut app), before);
    strip(&mut app);
    assert_eq!(app.state.tree.weight, 15.0);
    press(&mut app, "u");
    assert!(app.message.contains("whole profile"));
    press(&mut app, "RET");
    assert!(app.message.contains("Select a time first"));
    // Zoom twice, with a mark, and go back.
    app.timeline.column = 50;
    press(&mut app, "C-SPC");
    press(&mut app, &vec!["<right>"; 49].join(" "));
    press(&mut app, "RET");
    assert!(strip(&mut app)[1].contains("╷5 ms") && !strip(&mut app)[1].contains("╷0 ms"));
    assert_eq!(app.state.tree.weight, 10.0);
    app.timeline.column = 0;
    press(&mut app, &extend[..9]);
    press(&mut app, "RET");
    strip(&mut app);
    assert_eq!(app.state.selection().range, Some(5.0..5.1));
    press(&mut app, "u");
    strip(&mut app);
    assert_eq!(app.state.selection().range, Some(5.0..10.0));
    // Only one thread, and both again.
    press(&mut app, "n SPC");
    assert_eq!(app.state.tree.weight, 5.0);
    press(&mut app, "SPC");
    assert_eq!(app.state.tree.weight, 10.0);
    // Transforms are undone first.
    press(&mut app, "1 < d DEL");
    assert_eq!(app.state.tree.weight, 10.0);
    press(&mut app, "DEL");
    strip(&mut app);
    assert_eq!(app.state.tree.weight, 15.0);
}

#[test]
fn timeline_with_the_mouse() {
    let mut app = timed();
    strip(&mut app);
    let event = |kind, column, row| MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE };
    let (down, drag, up) = (
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    );
    app.mouse(event(down, 8 + 25, 3));
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("c"));
    app.mouse(event(drag, 8 + 49, 9));
    app.mouse(event(up, 8 + 49, 9));
    strip(&mut app);
    assert_eq!(app.state.selection().range, Some(2.5..5.0));
    // Past the end, and without pressing.
    app.mouse(event(drag, 107, 3));
    assert_eq!(app.timeline.selection, Some(2.5..5.0));
    app.mouse(event(down, 0, 4));
    assert_eq!(app.state.selection().threads, [1]);
    app.mouse(event(down, 20, 7));
    assert!(!app.timeline.focused);
    for (width, height) in [(1, 1), (5, 8), (30, 12), (80, 9), (200, 50)] {
        for keys in ["o", "<right> S-<right>", "RET", "?", "ESC n u", "o"] {
            press(&mut app, keys);
            screen_of(&mut app, width, height);
        }
    }
}

/// As `timed`, with markers.
fn marked() -> App {
    let mut p = timed().state.profile;
    let marker = |name: &str, thread, start, end, details: Option<&str>| model::Marker {
        kind: if name == "GC" { model::MarkerKind::Gc } else { model::MarkerKind::User },
        thread,
        name: name.into(),
        start,
        end,
        details: details.map(str::to_owned),
        phases: Vec::new(),
    };
    p.markers = vec![
        marker("load", Some(0), 1.0, Some(4.0), Some("x.txt")),
        marker("load", Some(1), 2.0, Some(6.0), None),
        marker("GC", None, 5.0, Some(6.0), None),
        marker("load", Some(0), 8.0, None, None),
        marker("tick", Some(0), 9.0, Some(9.0), None),
    ];
    p.records_markers = true;
    let selection = Selection::all(&p);
    App::new(State::new(p, selection, ViewOptions::default()))
}

fn wide(app: &mut App) -> Vec<String> {
    screen_of(app, 108, 30)
}

#[test]
fn stack_chart() {
    let mut app = marked();
    wide(&mut app);
    press(&mut app, "4");
    let lines = wide(&mut app);
    assert_eq!(lines[0], " Stack chart of \"main\"");
    assert_eq!(lines[5], " 10.0 ms at 0.0 ms  a");
    // Markers of the thread and of all, and then stacks, in line with the timeline.
    let blank = " ".repeat(8);
    assert_eq!(lines[6], format!("{blank}{:10}{:40}{:30}{}", "", "load: x.txt", "GC", "load"));
    assert_eq!(lines[8], format!("{blank}a"));
    assert_eq!(lines[9], format!("{blank}{:20}{:30}{:30}b", "b", "c", "d"));
    press(&mut app, "n <left>");
    assert_eq!(wide(&mut app)[5], " 3.0 ms at 2.0 ms  c");
    press(&mut app, "RET");
    assert_eq!(wide(&mut app)[0], " Stack chart of \"main\", in part");
    assert_eq!(app.state.selection().range, Some(2.0..5.0));
    assert!(wide(&mut app).iter().any(|line| *line == format!("{blank}c")));
    press(&mut app, "RET");
    assert!(app.message.contains("all the time shown"));
    press(&mut app, "u e");
    assert_eq!(wide(&mut app)[6], format!("{blank}a"));
    // The same call in the tree, and transforms.
    press(&mut app, "1");
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("c"));
    press(&mut app, "4 M");
    let lines = wide(&mut app);
    assert!(lines[8].contains("b") && !lines[8].contains("c"), "{lines:?}");
    press(&mut app, "DEL T w o r k RET");
    assert_eq!(wide(&mut app)[0], " Stack chart of \"worker\"");
    assert_eq!(wide(&mut app)[6], format!("{blank}{:50}w", ""));
    // The timeline's cursor chooses the time.
    let mut app = marked();
    press(&mut app, "4 o");
    wide(&mut app);
    app.timeline.column = 60;
    press(&mut app, "<right>");
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("d"));
}

#[test]
fn marker_chart() {
    let mut app = marked();
    press(&mut app, "5");
    let lines = wide(&mut app);
    assert!(lines[0].starts_with(" Marker chart: 5 markers, all 2 threads"));
    assert_eq!(lines[5], " 3.0 ms at 1.0 ms, main  load: x.txt");
    assert_eq!(lines[6], format!("GC      {:50}GC", ""));
    assert_eq!(lines[7], format!("load    {:10}{:70}load", "", "x.txt"));
    assert_eq!(lines[8], format!("        {:20}load", ""));
    assert!(lines[9].starts_with("tick"));
    press(&mut app, "<right>");
    assert_eq!(wide(&mut app)[5], " 2.0 ms+ at 8.0 ms, main  load");
    press(&mut app, "p");
    assert_eq!(wide(&mut app)[5], " 1.0 ms at 5.0 ms, every thread  GC");
    press(&mut app, "SPC");
    wide(&mut app);
    assert_eq!(app.state.selection().range, Some(5.0..6.0));
    assert_eq!(app.state.tree.weight, 2.0);
    press(&mut app, "u }");
    wide(&mut app);
    assert_eq!(app.state.selection().range, Some(6.0..10.0));
    // It is out of sight, but comes back.
    press(&mut app, "u");
    assert_eq!(wide(&mut app)[5], " 1.0 ms at 5.0 ms, every thread  GC");
    // An instant has no time to show.
    press(&mut app, "n n n RET");
    assert!(app.message.contains("no time"));
    press(&mut app, "f");
    assert!(app.message.contains("no function"));
}

#[test]
fn marker_table() {
    let mut app = marked();
    press(&mut app, "6");
    let lines = wide(&mut app);
    assert_eq!(lines[5], "      ▾Start     Duration  Marker");
    assert_eq!(lines[6], "      1.0 ms       3.0 ms  load: x.txt  [main]");
    assert_eq!(lines[8], "      5.0 ms       1.0 ms  GC");
    press(&mut app, "O <");
    assert_eq!(wide(&mut app)[6], "      2.0 ms       4.0 ms  load  [worker]");
    // From the start of one to the end of another.
    press(&mut app, "O O < [");
    wide(&mut app);
    assert_eq!(app.state.selection().range, Some(1.0..10.0));
    press(&mut app, "n n ]");
    wide(&mut app);
    assert_eq!(app.state.selection().range, Some(1.0..6.0));
    press(&mut app, "u s T X T RET");
    assert_eq!(app.message, "1 marker match");
    assert_eq!(app.markers.rows.len(), 1);
    press(&mut app, "s C-u n o n e RET");
    assert!(wide(&mut app).iter().any(|line| line.contains("No markers")));
    press(&mut app, "RET");
    assert!(app.message.contains("no marker here"));
    press(&mut app, "s C-u RET T m a i n RET");
    assert_eq!(app.markers.rows.len(), 4);
    let mut app = timed();
    press(&mut app, "5");
    assert!(app.message.contains("has no markers"));
}

#[test]
fn charts_fit_small_screens_and_clicks_select() {
    for view in ["4", "5", "6"] {
        let mut app = marked();
        press(&mut app, view);
        for (width, height) in [(1, 1), (3, 12), (9, 8), (30, 12), (80, 9), (200, 50)] {
            for keys in ["? ESC", "n <right>", "RET", "p <left> u", "> <", "o o", "0", "d DEL"] {
                press(&mut app, keys);
                screen_of(&mut app, width, height);
            }
        }
    }
    let click = |column, row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let mut app = marked();
    press(&mut app, "5");
    wide(&mut app);
    app.mouse(click(8 + 25, 8));
    assert_eq!(app.markers.selected(), Some(1));
    app.mouse(click(8 + 25, 8));
    wide(&mut app);
    assert_eq!(app.state.selection().range, Some(2.0..6.0));
    let mut app = marked();
    press(&mut app, "4 e");
    wide(&mut app);
    app.mouse(click(8 + 60, 7));
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("d"));
}

#[test]
fn callers_and_callees_as_graphs() {
    let mut app = app(&[(
        "main",
        &["main;parse;read;sys", "main;parse;read;sys", "main;parse;read", "main;load;read;copy"],
    )]);
    press(&mut app, "0 3");
    let read = app.functions.rows.iter().position(|r| app.state.label(r.func) == "read").unwrap();
    app.functions.cursor.selected = read;
    press(&mut app, "RET |");
    let lines = screen(&mut app);
    assert_eq!(lines[1], " 4 100.0% of read  read");
    assert_eq!(lines[2], format!("{:75}{}", "main", "main"));
    assert_eq!(lines[3], format!("{:75}{}", "parse", "load"));
    assert_eq!(lines[4], "read");
    assert_eq!(lines[5], format!("{:50}{}", "sys", "copy"));
    press(&mut app, "p");
    assert_eq!(screen(&mut app)[1], " 3 75.0% of read  parse");
    press(&mut app, "<right> p p");
    assert_eq!(screen(&mut app)[1], " 1 25.0% of read  main");
    press(&mut app, "n n n <right>");
    assert_eq!(screen(&mut app)[1], " 1 25.0% of read  copy");
    // From there to its own, and back.
    press(&mut app, "RET");
    assert_eq!(screen(&mut app)[1], " 1 100.0% of copy  copy");
    press(&mut app, "u");
    assert_eq!(screen(&mut app)[1], " 4 100.0% of read  read");
    let click = |column, row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.mouse(click(80, 3));
    assert_eq!(app.selected().map(|f| app.state.label(f)), Some("load"));
    press(&mut app, "d");
    assert_eq!(screen(&mut app).last().unwrap(), "");
    assert_eq!(app.state.tree.weight, 3.0);
    press(&mut app, "|");
    assert!(names(&mut app).iter().any(|name| name.trim() == "read *"), "{:?}", names(&mut app));
    press(&mut app, "|");
    for (width, height) in [(1, 1), (5, 4), (30, 6), (200, 50)] {
        for key in ["p", "p", "<left>", "n", ">", "<"] {
            press(&mut app, key);
            screen_of(&mut app, width, height);
        }
    }
}

#[test]
fn describe_copy_and_view_source() {
    let mut app = example();
    let func = app.selected().unwrap() as usize;
    // Its samples, by line, even without a file.
    press(&mut app, "v");
    assert_eq!(app.message, "Its source file is unknown");
    let lines = screen(&mut app);
    assert_eq!(lines[0], " Source of main in no file: 4 (66.7%) of 6 samples, all 2 threads");
    assert_eq!(lines[1], "      Self      Total   Line  Source");
    assert_eq!(lines[2].split_whitespace().collect::<Vec<_>>(), ["4", "?", "(unknown", "line)"]);
    press(&mut app, "RET");
    assert!(app.message.contains("no file for main"));
    // Its machine code, which needs its binary.
    press(&mut app, "a");
    assert_eq!(app.message, "Its binary is unknown");
    let lines = screen(&mut app);
    assert!(lines[0].starts_with(" Assembly of main in no binary: 4"), "{lines:?}");
    press(&mut app, "a");
    assert!(screen(&mut app)[0].starts_with(" Source of main"));
    press(&mut app, "q");
    assert_eq!(app.selected(), Some(func as FuncId));
    app.state.profile.funcs[func].file = Some("/nowhere/x.c".into());
    press(&mut app, "v");
    assert_eq!(app.message, "Can't find /nowhere/x.c");
    press(&mut app, "RET");
    assert_eq!(app.message, "There is no file /nowhere/x.c here");
    press(&mut app, "v");
    // At its busiest line, which the editor opens at.
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs");
    app.state.profile.funcs[func].file = Some(file.into());
    app.state.profile.frames[func].line = Some(7);
    press(&mut app, "M-.");
    let lines = screen(&mut app);
    assert!(lines[0].starts_with(&format!(" Source of main in {file}: 4")), "{lines:?}");
    assert!(
        lines.iter().any(|line| line.starts_with("                    4      7  ")),
        "{lines:?}"
    );
    press(&mut app, "RET");
    assert_eq!(app.request.take(), Some(Request::Edit { file: file.into(), line: Some(7) }));
    press(&mut app, "u");
    app.state.profile.funcs[func].line = Some(7);
    press(&mut app, "=");
    let lines = screen(&mut app);
    let has = |text: &str| lines.iter().any(|line| line == text);
    assert!(has(" main"), "{lines:?}");
    assert!(has(" Total:   4 samples, 66.7%"));
    assert!(has(" Self:    0 samples, 0.0%"));
    assert!(has(&format!(" Source:  {file}:7")));
    assert!(has(" Callers: 100.0%  (nothing)"));
    assert!(has(" Callees:  75.0%  parse"));
    // Other keys close it, and do what they do.
    press(&mut app, "w");
    assert_eq!(app.request.take(), Some(Request::Copy("main".into())));
    assert!(app.panel.is_none());
    press(&mut app, "= q");
    assert!(app.panel.is_none() && !app.quit);
    let mut app = marked();
    press(&mut app, "6 w");
    assert_eq!(app.request.take(), Some(Request::Copy("load: x.txt".into())));
}

#[test]
fn export() {
    let directory = std::env::temp_dir().join(format!("profv-tui-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("x.folded");
    let typed = |app: &mut App, text: &str| text.chars().for_each(|c| app.key(&c.to_string()));
    let mut app = example();
    press(&mut app, "E C-u");
    typed(&mut app, path.to_str().unwrap());
    press(&mut app, "RET");
    assert!(app.message.starts_with("Wrote the stacks shown"), "{}", app.message);
    let lines = || std::fs::read_to_string(&path).unwrap().lines().count();
    assert_eq!(lines(), 5);
    // The name is there again, and the file is safe.
    press(&mut app, "f E RET n o RET");
    assert_eq!((app.message.as_str(), lines()), ("Nothing was written", 5));
    press(&mut app, "E RET y e s RET");
    assert!(app.message.starts_with("Wrote"));
    assert_eq!(lines(), 3);
    press(&mut app, "E");
    typed(&mut app, "x");
    press(&mut app, "RET");
    assert!(app.message.contains("must end in"), "{}", app.message);
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn comparison() {
    let old = example().state.profile;
    let after = ["main;parse;read", "main;write", "main;write", "main;alloc"];
    let new = app(&[("main", &after)]).state.profile;
    let merged = model::diff::merge(old, new);
    let selection = Selection::first(&merged);
    let mut app = App::new(State::new(merged, selection, ViewOptions::default()));
    let lines = screen(&mut app);
    assert_eq!(
        lines[0],
        " Call tree: changes from 6 samples, thread \"Comparison\", before to after"
    );
    assert_eq!(
        &lines[2..7],
        [
            "         2  33.3%          - ▾ main",
            "         3  50.0%          3     write",
            "      -1.5 -25.0%          -   ▸ parse",
            "       0.5   8.3%        0.5     alloc",
            "        -2 -33.3%          - ▸ run",
        ]
    );
    press(&mut app, "2");
    assert!(screen(&mut app).iter().any(|line| line.contains("graphs can't")));
    assert!(screen(&mut app)[0].starts_with(" Call tree"));
    press(&mut app, "3");
    let lines = screen(&mut app);
    let names: Vec<_> = lines[2..6].iter().map(|line| line.rsplit(' ').next().unwrap()).collect();
    assert_eq!(names, ["write", "libwait", "libpoll", "alloc"]);
}

#[test]
fn timed_comparison() {
    let old = timed().state.profile;
    let mut new = timed().state.profile;
    new.threads[0].stacks.truncate(6);
    new.threads[0].times.truncate(6);
    let merged = model::diff::merge(old, new);
    let selection = Selection::first(&merged);
    let mut app = App::new(State::new(merged, selection, ViewOptions::default()));
    let lines = screen_of(&mut app, 108, 30);
    let row = |name: &str| lines.iter().find(|line| line.starts_with(name)).unwrap().clone();
    // Samples start when they did in each profile.
    assert_eq!(row("Old: main").matches('▇').count(), 95);
    assert_eq!(row("New: main").matches('▇').count(), 57);
    assert_eq!(row("Comparison").matches('▇').count(), 95);
    assert!(lines[0].contains("thread \"Comparison\", before to after"), "{}", lines[0]);
}

/// The color of `color` on a dark terminal, or `None` for its default.
fn css_color(color: ratatui::style::Color) -> Option<String> {
    use ratatui::style::Color;
    const NAMED: [&str; 16] = [
        "#1c1c1c", "#d54e53", "#8fb14b", "#e0b040", "#5f8fd7", "#b48ead", "#56b6c2", "#c8c8c8",
        "#6c6c6c", "#ff6e6e", "#a9d36b", "#ffd36b", "#82aaff", "#d7a6e8", "#7fdbe6", "#ffffff",
    ];
    let indexed = |i: u8| -> String {
        match i {
            0..=15 => NAMED[i as usize].to_owned(),
            16..=231 => {
                let level = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
                let i = i - 16;
                format!("#{:02x}{:02x}{:02x}", level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            _ => {
                let gray = 8 + (i - 232) * 10;
                format!("#{gray:02x}{gray:02x}{gray:02x}")
            }
        }
    };
    let named = |i: u8| Some(indexed(i));
    match color {
        Color::Reset => None,
        Color::Black => named(0),
        Color::Red => named(1),
        Color::Green => named(2),
        Color::Yellow => named(3),
        Color::Blue => named(4),
        Color::Magenta => named(5),
        Color::Cyan => named(6),
        Color::Gray => named(7),
        Color::DarkGray => named(8),
        Color::LightRed => named(9),
        Color::LightGreen => named(10),
        Color::LightYellow => named(11),
        Color::LightBlue => named(12),
        Color::LightMagenta => named(13),
        Color::LightCyan => named(14),
        Color::White => named(15),
        Color::Indexed(i) => named(i),
        Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
    }
}

/// The screen as HTML, in spans of the same style, for the web page.
fn screen_html(app: &mut App, width: u16, height: u16) -> String {
    use ratatui::style::Modifier;
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let (foreground, background) = ("#d0d0d0", "#1c1c1c");
    let mut html = String::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let cell = &buffer[(x, y)];
            let style = (cell.fg, cell.bg, cell.modifier);
            let mut text = String::new();
            while x < width && {
                let c = &buffer[(x, y)];
                (c.fg, c.bg, c.modifier) == style
            } {
                text.push_str(buffer[(x, y)].symbol());
                x += 1;
            }
            let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let mut fg = css_color(style.0).unwrap_or(foreground.into());
            let mut bg = css_color(style.1);
            if style.2.contains(Modifier::REVERSED) {
                let old = fg;
                fg = bg.unwrap_or(background.into());
                bg = Some(old);
            }
            let mut css = Vec::new();
            if fg != foreground {
                css.push(format!("color:{fg}"));
            }
            if let Some(bg) = bg {
                css.push(format!("background:{bg}"));
            }
            if style.2.contains(Modifier::BOLD) {
                css.push("font-weight:bold".into());
            }
            if style.2.contains(Modifier::DIM) {
                css.push("opacity:.6".into());
            }
            if css.is_empty() {
                html.push_str(&text);
            } else {
                html.push_str(&format!("<span style=\"{}\">{text}</span>", css.join(";")));
            }
        }
        html.push('\n');
    }
    html
}

/// Screens of the profile `PROFILE`, as HTML in the folder `PICTURES`.
#[test]
fn pictures() {
    let (Some(directory), Some(file)) = (std::env::var_os("PICTURES"), std::env::var_os("PROFILE"))
    else {
        return;
    };
    let directory = std::path::Path::new(&directory);
    let mut profile =
        formats::read_file(std::path::Path::new(&file), &formats::Options::default()).unwrap();
    // Without the folders of files, which are of this computer.
    for func in &mut profile.funcs {
        func.file = func.file.take().map(|f| f.rsplit('/').next().unwrap_or(&f).to_owned());
    }
    let selection = Selection::first(&profile);
    let mut app = App::new(State::new(profile, selection, ViewOptions::default()));
    let save = |app: &mut App, name: &str| {
        std::fs::write(directory.join(name), screen_html(app, 128, 30)).unwrap();
    };
    save(&mut app, "tui.html");
    press(&mut app, "?");
    save(&mut app, "tui-menu.html");
    press(&mut app, "? 2");
    save(&mut app, "tui-flame.html");
    // A tour, as frames that the page shows in turn, each for some time.
    let selection = Selection::first(&app.state.profile);
    let profile = app.state.profile.clone();
    let mut app = App::new(State::new(profile, selection, ViewOptions::default()));
    let mut frames = Vec::new();
    let mut frame = |app: &mut App, keys: &str, ms: u32| {
        if !keys.is_empty() {
            press(app, keys);
        }
        frames.push(serde_json::json!({"ms": ms, "html": screen_html(app, 128, 30)}));
    };
    frame(&mut app, "", 1800);
    for _ in 0..4 {
        frame(&mut app, "n", 350);
    }
    frame(&mut app, "<right>", 900);
    frame(&mut app, "o", 900);
    for _ in 0..3 {
        frame(&mut app, "<right>", 250);
    }
    frame(&mut app, "C-SPC", 400);
    for _ in 0..8 {
        frame(&mut app, "S-<right>", 250);
    }
    frame(&mut app, "o", 1600);
    frame(&mut app, "2", 1800);
    for _ in 0..5 {
        frame(&mut app, "<right>", 400);
    }
    frame(&mut app, "RET", 1600);
    frame(&mut app, "u", 900);
    frame(&mut app, "4", 1800);
    frame(&mut app, "?", 2500);
    frame(&mut app, "?", 300);
    // Inside a <script> element.
    let json = serde_json::to_string(&frames).unwrap().replace("</", "<\\/");
    std::fs::write(directory.join("tui-tour.json"), json).unwrap();
}
