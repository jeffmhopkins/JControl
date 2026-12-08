#!/usr/bin/env bash
# Builds JControl's Windows installer from a release jcontrol.exe (M7-2).
#
#   packaging/windows/build.sh [path/to/jcontrol.exe] [out-dir]
#
# The binary defaults to target/x86_64-pc-windows-msvc/release/jcontrol.exe, then
# target/release/jcontrol.exe; the out dir defaults to target/installer. Writes
# JControl-<version>-setup.exe there and prints its path. Needs NSIS 3 (`makensis`) with the
# amd64-unicode stubs: Ubuntu's `apt install nsis` has them, and the release workflow builds
# the installer that way. The NSIS preinstalled on GitHub's Windows runners lacks them. Set
# MAKENSIS to use another makensis. Runs under bash on Linux and under Git Bash on Windows.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

binary="${1:-}"
if [[ -z "$binary" ]]; then
  for candidate in "$root/target/x86_64-pc-windows-msvc/release/jcontrol.exe" \
                   "$root/target/release/jcontrol.exe"; do
    if [[ -f "$candidate" ]]; then binary="$candidate"; break; fi
  done
fi
if [[ -z "$binary" || ! -f "$binary" ]]; then
  echo "build.sh: no jcontrol.exe found; build it with cargo build --release, or pass its path" >&2
  exit 1
fi
out_dir="${2:-$root/target/installer}"
mkdir -p "$out_dir"
# makensis runs from the script's folder, so both paths must be absolute.
binary="$(cd "$(dirname "$binary")" && pwd)/$(basename "$binary")"
out_dir="$(cd "$out_dir" && pwd)"

# A console-subsystem jcontrol.exe opens a console window behind JControl's own: the release
# binary must be a GUI-subsystem program (crates/jcontrol/src/main.rs). The PE header's
# Subsystem field, 2 for GUI and 3 for console, sits 92 bytes after the "PE\0\0" signature,
# whose offset is at 0x3C.
le() { od -An -tu"$3" -j "$2" -N "$3" "$1" 2>/dev/null | tr -d ' ' || true; }
pe="$(le "$binary" 60 4)"
subsystem="$(le "$binary" $((pe + 92)) 2)"
if [[ "$subsystem" != 2 ]]; then
  echo "build.sh: $binary isn't a GUI-subsystem program (subsystem ${subsystem:-unknown}): build it with cargo build --release" >&2
  exit 1
fi

# The workspace version, from [workspace.package] in the root Cargo.toml.
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' "$root/Cargo.toml")"
if [[ -z "$version" ]]; then
  echo "build.sh: no version in [workspace.package] of $root/Cargo.toml" >&2
  exit 1
fi
# The file's version resource takes four numbers: drop any pre-release or build suffix.
core="${version%%[-+]*}"
if [[ ! "$core" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "build.sh: version $version isn't MAJOR.MINOR.PATCH" >&2
  exit 1
fi

# The third-party notices must cover the crates this binary is built from (M7-6): a missing
# or stale file stops the build here.
"$root/packaging/notices/check.sh"

# The licence texts the installer carries (ADR-0016: the fonts' licences ship with the binary;
# AWS-LC.txt is the notice of aws-lc, the TLS crypto library built into it;
# THIRD-PARTY-NOTICES.txt holds those of every other crate built into it).
licences="$(mktemp -d)"
trap 'rm -rf "$licences"' EXIT
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" \
   "$root/crates/jcontrol/assets/fonts/OFL-Figtree.txt" \
   "$root/crates/jcontrol/assets/fonts/OFL-GeistMono.txt" \
   "$root/packaging/licences/AWS-LC.txt" \
   "$root/packaging/notices/THIRD-PARTY-NOTICES.txt" "$licences/"

outfile="$out_dir/JControl-$version-setup.exe"

# Native Windows makensis wants Windows paths; Git Bash has cygpath to give them.
native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s' "$1"; fi; }

makensis="${MAKENSIS:-}"
if [[ -z "$makensis" ]]; then
  if command -v makensis >/dev/null 2>&1; then
    makensis=makensis
  elif [[ -x "/c/Program Files (x86)/NSIS/makensis.exe" ]]; then
    makensis="/c/Program Files (x86)/NSIS/makensis.exe"
  else
    echo "build.sh: makensis not found; install NSIS 3 or set MAKENSIS" >&2
    exit 1
  fi
fi

"$makensis" -V2 -WX \
  "-DVERSION=$version" \
  "-DVI_VERSION=$core.0" \
  "-DBINARY=$(native "$binary")" \
  "-DLICENCES=$(native "$licences")" \
  "-DOUTFILE=$(native "$outfile")" \
  "$(native "$here/jcontrol.nsi")"

echo "$outfile"
