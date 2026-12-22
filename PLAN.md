# Plan

A standalone program to explore statistical profiles, based on what we learned
from [eprof](https://github.com/luismbo/eprof). It has three interfaces over
one core:

- a CLI, for text reports and for queries by scripts and agents;
- a TUI, similar to eprof, with transient-like menus;
- a native GUI, modeled on the Firefox Profiler.

It shows profiles that other programs record. It does not record them.

## Decisions

| Topic | Decision |
|---|---|
| Language | Rust |
| TUI | ratatui, with our own transient-like menus |
| GUI | GPUI, native. No browser, web view or bundled Firefox Profiler |
| Binaries | The GUI is separate, so the CLI and TUI don't load graphics libraries |

### Name and license

- **Name.** profv (a profile viewer). `xprof` is OpenXLA's profiler and
  `vprof` a Python profiler. The commands are `profv` and `profv-gui`; the
  crates that users don't run keep generic names (`model`, `formats`, `tui`).
- **License.** MIT. No code is translated from the Firefox Profiler, whose
  MPL-2.0 would apply to such files only.

### Releases and site

- CI (`.github/workflows/test.yml`) checks formatting, Clippy and the tests
  on Linux, and that it builds on macOS and Windows.
- Pushing a tag `vX.Y.Z` makes a GitHub release (`release.yml`) with
  `profv` and `profv-gui` for Linux (x86-64, ARM64), macOS (ARM64, x86-64)
  and Windows (x86-64).
- The web page (`site/`, `site.yml`) is built on each push to main, with
  pictures and a video that the GUI draws off-screen, the TUI as HTML and
  the CLI's reports, all of the demo profile, and published on GitHub
  Pages. The demo, `demo/firefox.json.gz`, is Firefox running the
  Firefox Profiler's examples, which a page clicks through, recorded by
  `demo/firefox/record.sh`: Mozilla's Firefox, headless, driven through
  Marionette, starts its profiler once it is up, and profiler-cli names
  its code with Mozilla's symbol server. It keeps the four threads that
  work, with the screenshots of its window, and without Firefox's folder,
  the CPU's name and telemetry. `demo/ripgrep.json.gz` is ripgrep
  searching Cargo's copies of crates, recorded with perf and DWARF stacks
  by `demo/record.sh`, and saved named, without local folders, as CI has
  neither the binaries nor the kernel. The GUI starts with the first thread
  that did a fair share of the work, not counting what waited.

## Design

### Core (the `model` crate)

- Tables of functions, frames, stacks and samples, as in the Firefox
  Profiler's format. Frames keep lines and addresses. Samples have one
  weight: if perf recorded several events, `--event` chooses which to read.
- Frames have categories, which say what the code was doing: those of the
  profiler (Firefox's JavaScript, DOM, Layout, Idle…, with frames that have
  none taking their caller's), or else those of the kinds of functions.
  Each call node has that of its frames, and a sample that of its node.
  Samples of an idle category don't count as work: the CLI leaves them out
  unless `--idle`, timelines don't draw them, and the GUI's first thread is
  chosen without them. Exports still write kinds as categories, as eprof
  does, so those of the profiler are lost.
- Transforms are applied once per unique stack, not once per sample.
- A sample stands for the time since the one before. But unless idle threads
  were sampled too, it only stands for the CPU time used after a long gap, as
  the thread was waiting: `Profile::find_starts`.
- Inverted trees find callers only when they are shown: whole, they can have as
  many nodes as the frames of all stacks.
- The state of a view (thread, time range, filter, transforms, selection) is
  the same in every interface.
- Layouts of flame graphs, stack charts and timelines are computed here, for
  both the TUI and the GUI. Boxes too small to see are merged here too.
- One table of commands gives the keys, menus and help of both.

### CLI

Every command is stateless and takes the same filters. `PROG` stands for the
name.

    PROG info FILE                         # threads, times, events
    PROG report FILE                       # flat, as perf or sb-sprof
    PROG tree FILE --inverted --thread main --range 1.2s,3s
    PROG callers FILE malloc --drop gc --json
    PROG markers FILE --min-duration 10ms
    PROG export FILE profile.json          # for the Firefox Profiler
    PROG export FILE x.folded --thread main
    PROG tui FILE                          # takes the same filters
    PROG diff OLD NEW                      # functions whose share changed most

- JSON output has a version.
- Functions are named, not numbered. Ambiguous names are errors that list the
  candidates.
- Truncated output says so, and how to get the rest.
- For free-form queries, export to SQLite instead of inventing a language.

### TUI

eprof's keys: `1` to `6` for views, `0` for the timeline, `?` for the menu and
`x` for transforms.

### GUI

- First: timeline with thread tracks and range selection, call tree, flame
  graph, stack chart, marker chart and table, function list with callers and
  callees, sidebar, tooltips, transform menus and breadcrumbs.
- Later: source and assembly views.
- Counters: Firefox's, as memory and process CPU, are `Profile::counters`,
  each of a process with its main thread. A track for each follows the
  threads of its process, in the order of their weights. As in the Firefox
  Profiler, a level (memory) is drawn from the least to the most in view,
  and its tooltip gives it from the least, with the range and the
  operations; a rate (CPU) is count per millisecond, drawn to the most in
  view, and a percent of that. A click shows its thread. The timeline
  starts scrolled to the thread shown first, as tracks of counters and
  screenshots may push it down. The CLI's `info` lists them; the TUI and
  exports leave them out.
- Left out: JS tracer, uploading.
- Network: Firefox's requests, each two markers with an id, a start and an
  end (stop, cancel or redirect), are one marker of the `Network` kind, as
  in the Firefox Profiler, with what its end says of it: status, type,
  size, protocol, and whether it was cached. A thread that made some has a
  Network track after its own, with the requests in rows that they don't
  overlap in, drawn in 7 rows of 5 pixels as there; the mouse on one darkens
  it and shows its marker's tooltip. Its parts (waiting, DNS, TCP, TLS, the
  request and the response, named as there) are `Marker::phases`. The
  GUI's Network tab, shown only if there are requests, is the network
  chart: a row for each request of the threads and time selected, in order
  of start, with its address cut from the left and a bar of its parts in
  colors; keys and clicks select one and zoom into it as in the marker
  views, and the marker filter applies. Across it and the Network track are
  lines for First contentful paint, DOMContentLoaded and Load
  (`markers::page_events`), with tooltips in the chart. The TUI only says
  the chart is in the window.
- IPC: Firefox's messages between threads, which each side marks apart
  (the sender's endpoint, its I/O's transfer start and end, and the
  recipient's endpoint), are paired by the processes, sequence number and
  type of message, as the Firefox Profiler does. Each becomes a marker of
  the `Ipc` kind in the thread that sent it ("IPC sent") and in that which
  received it ("IPC received"), from sending to receiving, with the type
  and the other side in its details ("process N" if it wasn't profiled)
  and its parts as phases: send thread latency, IPC send duration and IPC
  recv latency. A thread with some has an IPC track after its own, drawn
  as the Network track is, and hidden at first, as there.
- Screenshots: Firefox's (`CompositorScreenshot` markers, whose data URLs
  hold JPEGs) are `Profile::screenshots`, not markers. The first track of
  the process that drew them has a band for each window above its graph,
  a filmstrip of what the window showed at each place, decoded once
  drawn; the mouse on one shows it larger. The CLI's `info` counts them;
  the TUI and exports leave them out.

GPUI is before 1.0 and its releases can break its API, so its version is
pinned, and code that uses it stays in the `gui` crate.

## Steps

1. **GUI prototype.** A timeline, call tree and flame graph of a large
   synthetic profile, to check GPUI on an Intel HD 520:
   - the window is visible in under 300 ms, not counting loading;
   - zooming and panning at 60 fps with 100,000 boxes in the visible range;
   - close to no CPU use when idle;
   - text that is good to read.
   Results on 2026-12-20, for 4 threads of 200,000 samples, in a virtual KWin
   at 60 Hz on the HD 520, as the laptop's screen was off:

   | Target | Result |
   |---|---|
   | 60 fps | Met by the median frame: 16.7 to 16.9 ms, with 320,000 boxes in the stack chart's range. The flame graph's 95th percentile is 30 ms |
   | Window in 300 ms | Missed: 340 to 620 ms for a nearly empty window, and 410 to 700 ms for the prototype |
   | Idle CPU | Met: 0.1% or less |
   | Text | Looks good in screenshots, to be judged on a real screen |

   About 1% of frames took 200 ms, but so did those of a GTK program there, so
   this seems to be the virtual KWin. Still to do, on a real screen: repeat
   this, and try the mouse and keyboard.

   What we learned:
   - sort callees only when they are shown, and leave out of flame graphs what
     is under half a pixel: counting samples went from 41 to 5 ms or less;
   - join runs of narrow boxes: painting went from 22 to 3 ms. But zoomed out,
     most of a stack chart is then grey, so runs need a better color, such as
     that of the category with the most time.
2. **Core and CLI.** Read files of the Firefox Profiler and samply, `.eprof`,
   `perf script` and folded stacks. Port eprof's tests, and compare results
   with the Firefox Profiler's `profiler-cli`.

   Done on 2026-12-20. On 9 of the Firefox Profiler's test files, samples per
   function are the same as `profiler-cli`'s in every thread, except that:
   - we keep apart functions with the same name in different libraries;
   - its reader of `perf script` drops functions whose names start with a
     parenthesis, such as `(anonymous namespace)::f`, and we don't;
   - it removes "non-virtual thunk to" from names, and we don't.

   Not read yet: allocations in Firefox's profiles, and the
   original places of code with source maps. No profile from samply itself was
   tried.
3. **TUI.** Call tree, function list and menus, then flame graph, timeline,
   stack chart and markers.

   Done on 2026-12-20: `PROG tui FILE`, with the call tree, inverted or not,
   flame graph, stack chart, timeline with selection of time, function list,
   marker chart and table, callers and callees as a list or flame graphs,
   transforms, filter, search, threads, descriptions, source (in `$EDITOR`),
   copying names, export and menus. What it shows (`State`) and the table of
   commands are in the `model` crate, for the GUI to share.

   With 1,000,000 samples in stacks of up to 60 frames, a transform takes half
   a second, and the rest 0.2 s or less. With stacks of about 1,200 frames, a
   transform takes 5 s. Most could be applied to each stack from the result
   for its prefix, as views without transforms are, instead of to whole stacks.
4. **GUI.** The views above, over the core that the TUI proved.
   Begun on 2026-12-20: `PROG gui FILE` opens a window with the timeline and
   the call tree. It has the range selection and zoom, breadcrumbs, filter,
   inversion, the menu of transforms, the keys of the TUI, and light and dark
   colors as the desktop has. It also has the flame graph and the stack chart,
   with tooltips and the same selection as the tree. Boxes of the flame graph
   can be zoomed into, as in the TUI, which the Firefox Profiler can't do. The
   stack chart shows one thread, zooms with Control or Shift and the wheel, and
   moves by dragging. The function list sorts by clicking its columns, and has
   flame graphs of the callers and callees of the function selected. The
   marker chart puts markers by kind, then by name, with tooltips; the marker
   table sorts by start, duration or name; both have their own filter, and
   zoom into or select a marker's time. A sidebar, open at first for the call
   tree, has the details of the call node or function selected, by category.
   The timeline has tooltips with the stack of each sample, and tracks can be
   hidden, from its menu of tracks or that of each one. As in the Firefox
   Profiler, threads are grouped by process: the first track of a process
   (its main thread) has a triangle that folds away the others, which are
   under it in the timeline and in the menu of tracks; hiding it hides them,
   and showing one of them shows it. The stack chart can
   show the markers of its thread above, with "Show markers" or `e`, and the
   marker table has a sidebar with the marker selected; the sidebar's left
   side can be dragged to change its width. Still to do: trying it all on a
   real screen.
   `profv-bench FILE` replaces the prototype: it uses the window and times it. In
   a virtual KWin, with 1,000,000 samples, frames take 16.5 ms (median) while
   selecting time, and 21 ms when moving in the tree, as that draws the graph
   of the thread again. Hovering the flame graph, the stack chart or the marker
   chart (50,000 markers), or the stack chart with markers above, takes 17 ms, zooming the stack chart 21 ms, and
   selecting time with the flame graph shown 27 ms. Moving in the function
   list takes 33 ms, mostly to draw again which samples of the timeline have
   the function: that is slow without a time selection, in the tree too. The
   window takes 450 to 550 ms to show, and uses no CPU when idle. Pauses of
   200 ms every 30 frames or so remain, even with 535 samples, and come more
   often when frames are slow. Tests use the window without a screen, and can
   draw pictures of it.
5. **More.** Chrome, speedscope, pprof and `perf.data` files; diffs, SQLite,
   source and assembly; opening a profile in the Firefox Profiler's web page.
   Done so far: speedscope (sampled and evented), Chrome and Node
   (`.cpuprofile` files, old and new, and traces: profiles in chunks, a
   "samples" section as Hermes writes, other events as markers, or as stacks
   when there are no samples, and files cut short), pprof (decoded by hand,
   without dependencies; each sample type is an event; Go packages as groups),
   and text in UTF-16. All of speedscope's sample files of these formats read,
   as do Go's own CPU and heap profiles. Not read: Instruments, callgrind, stackprof, V8 logs, JFR, Safari
   and Firefox's own format. `diff OLD NEW` lists functions by how much
   their share of each profile changed, or with `--absolute` their amounts,
   with the options of other reports applied to both; functions are the same
   if their names and groups are. `diff --tree` merges both call trees by
   paths of functions, with the calls that changed most first. `tui OLD NEW`
   and `gui OLD NEW` merge both profiles as the Firefox Profiler does: the
   threads of each, both starting at 0, and a "Comparison" thread where old
   samples weigh less than nothing, shown first. Weights become milliseconds
   if both have intervals, or else new samples are scaled to weigh as much
   in all as the old ones. Its call tree and function list show changes,
   biggest first, with percentages of the old profile; graphs refuse it.
   `web FILE` serves the profile, as the Firefox Profiler's JSON, on
   127.0.0.1 at a path that can't be guessed, only to the page's origin, and
   opens `profiler.firefox.com/from-url/...` in the browser, as samply does.
   It loads in Chromium 147 (headless, with its check of local network
   access off, as it can't ask), with the eprof demo's three threads.
   `source FUNCTION` shows the lines of its source with their own and total
   samples, and some lines around them (`-C`); recursion counts once. The
   file is looked for as named, next to the profile, then in each `--root`.
   `--addresses` lists samples by address of code instead, for formats that
   record them (perf, Firefox). In the TUI, `v` shows the same as a view, at
   the busiest line, and RET opens the editor at the line selected. In the
   GUI, `v` or a double click on a function opens it below the call tree or
   function list, as the Firefox Profiler does. Source files are also looked
   for next to the profile.
   `perf.data` is read too, from files or `perf record -o -`, with its
   records put in order of time first, as perf writes them in rounds.
   Addresses are named from the binaries that ran, with `object` and
   `addr2line`: their symbol tables, and DWARF for inlined functions and
   lines, also in separate files found by build id (/usr/lib/debug,
   ~/.debug) and compressed with zlib, as Go's are; binaries that changed
   since are not used. The kernel's functions come from /proc/kallsyms when
   it is the kernel that ran, and JIT compilers' from /tmp/perf-PID.map.
   Names are demangled for C++ and Rust. Each sample counts as one, as with
   `perf script`. Stacks of `--call-graph dwarf` are unwound from the
   registers and the copy of the stack that each sample has, with the
   rules of each binary's `.eh_frame` (through `.eh_frame_hdr`), or else
   by frame pointers, for x86-64. CPU profiles say that each sample used
   the CPU for an interval, at most since the sample before, so that
   exporting them keeps their mode. Not read: records compressed with
   `perf record -z` (zstd), and big-endian files.
   `asm FUNCTION` (or `disassemble`) shows its machine code with samples by
   instruction, as the Firefox Profiler's assembly view and `perf annotate`
   do, for x86 code, with `iced-x86` in Intel syntax. Functions know their
   binary (`Profile::libraries`), from perf.data and pprof's mappings;
   pprof's addresses are where it was loaded, and are turned into the
   binary's own. The binary is looked for where it ran, then by name next
   to the profile and in `--root`, then in perf's cache by build id. All of
   the functions (symbols) that the samples are in are shown, so code
   inlined elsewhere shows in its callers. Calls show the names of what
   they call, and each instruction its line. In the TUI, `a` in the source
   view switches to it; in the GUI, the Assembly button or `a`. Checked
   against `perf script` and `go tool pprof -disasm`. Not yet: ARM code,
   and the kernel's (it needs vmlinux).

   Compared with the Firefox Profiler on a profile of Firefox itself, done:
   its categories, threads named by the site of their pages, and paths of
   Mozilla's sources (`git:`, `hg:`, `s3:`, `cargo:`) as those of files,
   and its filter of frames (`view::Only`): all of them, only the
   program's own code, or only the native code that runs it, which takes
   out the others as if merged. Own code is that of the `Code` kind, with
   the foreign functions that the Firefox Profiler shows with JavaScript
   (those relevant for it, such as the DOM's); native code is the rest,
   without what a JIT compiler made, which has neither name nor library.
   It is for any profile that mixes the two kinds, named by the profile's
   `code_label` ("JavaScript", "Lisp"): `--only code|native` in the CLI,
   `J` in the TUI and GUI, and radio buttons in the GUI's settings bar.
   Not yet: Firefox's own format,
   naming code with a symbol server, allocations,
   and transforms by category, own samples or markers.

## Risks

- Old versions of the Firefox Profiler's format: its web page upgrades them,
  but we must read them ourselves.
- Symbols for `perf.data`: binaries may be gone or changed. Unwinding DWARF
  stacks follows only the rules that compilers usually write (a CFA from
  the stack or frame pointer), and only for x86-64.
- The GUI is the largest part of the project.
