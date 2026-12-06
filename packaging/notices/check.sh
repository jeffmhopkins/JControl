#!/usr/bin/env bash
# Fails when THIRD-PARTY-NOTICES.txt is missing or stale (M7-6): when the crates compiled
# into jcontrol, from Cargo.lock, aren't the ones the file lists. The package builds run it
# before they package anything. Fix a failure with packaging/notices/generate.sh.
#
#   packaging/notices/check.sh
#
# Needs only cargo.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
file="$here/THIRD-PARTY-NOTICES.txt"
fix="run packaging/notices/generate.sh and commit the result"

if [[ ! -f "$file" ]]; then
  echo "check.sh: $file is missing; $fix" >&2
  exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

"$here/crates.sh" > "$tmp/built"
tr -d '\r' < "$file" \
  | sed -n '/^Crates compiled into jcontrol/,/^End of crate list\.$/p' \
  | sed -e '1d' -e '$d' -e 's/^  //' > "$tmp/listed"

if ! grep -q . "$tmp/listed"; then
  echo "check.sh: $file has no crate list; $fix" >&2
  exit 1
fi
if ! diff -u "$tmp/listed" "$tmp/built" > "$tmp/diff"; then
  echo "check.sh: THIRD-PARTY-NOTICES.txt is stale: the crates built into jcontrol changed" \
       "(- listed, + built); $fix" >&2
  tail -n +3 "$tmp/diff" | grep '^[-+]' >&2
  exit 1
fi
echo "check.sh: THIRD-PARTY-NOTICES.txt covers the $(wc -l < "$tmp/built" | tr -d ' ') crates built into jcontrol"
