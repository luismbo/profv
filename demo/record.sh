#!/bin/sh
# Records demo/ripgrep.json.gz: ripgrep searching the Rust crates in Cargo's
# cache, which are public, with perf and DWARF stacks, named here and saved
# in the Firefox Profiler's format, so that it shows the same everywhere.
#
# Needs perf, which may record one's own programs (kernel.perf_event_paranoid
# at most 2, or 1 for the kernel's functions), and, for the names of libc's
# functions, its debugging information (libc6-dbg on Debian and Ubuntu).
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
crates=$(ls -d "$HOME"/.cargo/registry/src/*/ | head -n 1)

# With its own symbols and full debugging information, which releases leave
# out, for the names of what is inlined.
CARGO_TARGET_DIR="$work/target" CARGO_PROFILE_RELEASE_DEBUG=full \
    CARGO_PROFILE_RELEASE_STRIP=none \
    cargo install --quiet --locked --version 16.0.0 --root "$work" ripgrep
rm -rf "$work/target"
rg="$work/bin/rg"

# Once first, so that the files are read from memory, as is usual.
"$rg" -c -i '\w+error\b' "$crates" > /dev/null
perf record -q -F 1999 --call-graph dwarf -o "$work/perf.data" -- \
    "$rg" -c -i '\w+error\b' "$crates" > /dev/null

cargo run --quiet -p profv -- export "$work/perf.data" "$work/ripgrep.json"
# Without the folders of this computer: crates' files from their own.
sed -E 's#"/[^"]*/\.cargo/registry/src/[^/"]*/#"#g' "$work/ripgrep.json" |
    gzip -9 > demo/ripgrep.json.gz
