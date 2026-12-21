# profv

profv explores statistical profiles: where a program spends its time and
memory, as call trees, flame graphs, stack charts, timelines and markers.

- **A window** (`profv gui FILE`), modeled on the
  [Firefox Profiler](https://profiler.firefox.com) but native, drawn with
  [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui): no
  browser, and quick with large profiles.
- **A terminal interface** (`profv tui FILE`), with the same views and
  transient-like menus: `?` shows what you can do.
- **Text reports** (`profv report`, `tree`, `callers`, `source`, `asm`,
  `markers`, `diff`, `info`), or JSON with `--json`, for scripts and agents.

It shows the source of a function and its machine code, with the samples of
each line and instruction, and compares two profiles. `profv web` opens a
profile in the Firefox Profiler, and `profv export` writes it for other
programs.

See [its page](https://luismbo.github.io/profv/) for more pictures, a
video, and the terminal interface.

![A stack chart of the main thread, with the phases that the program marked, under a timeline of three threads](https://luismbo.github.io/profv/images/stack-markers.png)

![A flame graph of a selected time range of the main thread](https://luismbo.github.io/profv/images/flame.png)

## Formats

- Linux perf: `perf.data`, named with the binaries that ran, and the output
  of `perf script`
- The Firefox Profiler's, as Firefox and samply write
- pprof, as Go writes
- Chrome and Node.js: `.cpuprofile` and Trace Event files
- speedscope, as py-spy and rbspy write
- [eprof](https://github.com/luismbo/eprof)'s, of Emacs and SBCL
- Folded stacks, as `flamegraph.pl` reads

They may be compressed with gzip.

## Install

Download it for Linux, macOS or Windows from the
[releases](https://github.com/luismbo/profv/releases), or build it with Rust:

    cargo install --locked --git https://github.com/luismbo/profv profv profv-gui

On Linux, building the window needs the development files of xkbcommon,
Wayland, xcb, fontconfig and FreeType (on Debian and Ubuntu:
`libxkbcommon-x11-dev libwayland-dev libxcb1-dev libfontconfig-dev
libfreetype-dev`).

Try it with the profile in `demo/demo.eprof`:

    profv gui demo/demo.eprof

## Development

`make check` runs what CI runs: rustfmt, Clippy and the tests. `make site`
builds the web page in `_site`. Pushing a tag such as `v0.1.0` makes a
release. `PLAN.md` says what is done and what is next.

## License

MIT: see `LICENSE`.
