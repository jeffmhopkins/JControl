#!/usr/bin/env bash
# Prints the crates compiled into jcontrol for the package targets (Windows, Ubuntu, Mac), one
# "<name> v<version>" per line, sorted, without the workspace's own crates (M7-6).
# generate.sh writes this list into THIRD-PARTY-NOTICES.txt, and check.sh compares the
# two, so the file goes stale the moment Cargo.lock or a feature changes what is built.
# Needs only cargo, so the package builds can run it without cargo-about.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

# Normal dependencies only: build scripts and dev-dependencies put nothing in the binary.
# --color never: with CARGO_TERM_COLOR=always (as in CI) cargo tree colours its "(*)" marks,
# which the sed below would then miss.
# A path in parentheses is a workspace crate, which is JControl's own (/... on Linux,
# C:\... or \\?\... on Windows); "(proc-macro)" stays, without its tag.
cargo tree --quiet --locked --color never \
    --manifest-path "$root/Cargo.toml" -p jcontrol \
    -e normal \
    --target x86_64-pc-windows-msvc --target x86_64-unknown-linux-gnu \
    --target aarch64-apple-darwin \
    --prefix none --format '{p}' \
  | tr -d '\r' \
  | sed -e 's/ (\*)$//' -e 's/ (proc-macro)$//' \
  | grep -v '^$' \
  | grep -Ev ' \((/|[A-Za-z]:|\\\\)' \
  | LC_ALL=C sort -u
