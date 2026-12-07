#!/usr/bin/env bash
# Runs `cargo test --no-fail-fast` (any arguments go to it) with TMPDIR set to a fresh, empty
# directory, then counts the `yard-*` entries the run left there: before the
# run there are none, so every one is a leftover. Fails, listing them, when
# there are any (t-248: tests had left about 15 GB of yard-* in TMPDIR).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
before=$(find "$tmp" -mindepth 1 -maxdepth 1 -name 'yard-*' | wc -l)
status=0
(cd "$here" && TMPDIR="$tmp" cargo test --no-fail-fast "$@") || status=$?
left=$(find "$tmp" -mindepth 1 -maxdepth 1 -name 'yard-*' | sort)
after=$(printf '%s' "$left" | grep -c . || true)
echo "temp-leftovers.sh: yard-* entries in TMPDIR: $before before, $after after"
if [ "$after" -ne "$before" ]; then
  printf '%s\n' "$left" | sed "s|^$tmp/|  |"
  exit 1
fi
exit "$status"
