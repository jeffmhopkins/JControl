#!/usr/bin/env bash
# Builds JControl's Ubuntu .deb with cargo-deb (M7-3), after checking that the third-party
# notices it installs cover the crates the binary is built from (M7-6).
#
#   packaging/linux/build.sh [cargo deb options]
#
# Runs `cargo deb -p jcontrol --locked` from the repo root, passing any options on, and
# writes target/debian/jcontrol_<version>-1_amd64.deb. Needs cargo-deb
# (`cargo install cargo-deb --locked`). A missing or stale
# packaging/notices/THIRD-PARTY-NOTICES.txt stops it before anything is built.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

"$root/packaging/notices/check.sh"
cd "$root"
exec cargo deb -p jcontrol --locked "$@"
