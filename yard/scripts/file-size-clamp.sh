#!/usr/bin/env bash
# Yard's clamp of the file-size ceilings after a merge of main (t-896). The
# rule is in yard/docs/design/pipeline.md, section 5, "A merge of main
# changed the ceilings file", and in the header of file-size.sh.
#
# The ceilings file merges by union (t-684), so after a merge one path may
# keep the branch's older, larger ceiling beside a smaller one main brought,
# say after a split on main. A ceiling above its file's size breaks the rule
# that a ceiling is never headroom (D-663-1). This script lowers each entry
# of yard/scripts/file-size-ceilings.txt that is above its file's size, as
# `wc -l` counts it, to that size. Duplicate lines for one path stay, and
# file-size.sh still takes the largest.
#
# With <main> given, a commit, each entry line the ceilings file has at
# <main> is kept as it is, as often as it is there, for a file the branch
# did not change from <main>: those are main's, and a PR may not lower the
# entry of a file it did not change. For a file the branch changed, every
# line is lowered, main's too: the PR may lower it to the file's size.
#
# It changes nothing else: no entry is raised or deleted, an entry for a
# path that is not a file is left as it is, and every reason line, blank
# line and the order of the lines are kept. It commits nothing: the
# conductor amends the merge with it.
#
# Usage: file-size-clamp.sh [<repo root> [<main>]]
# Exits 0, with the ceilings file lowered or left as it was; it prints one
# `clamped <path>: <old> -> <new> lines` per entry lowered.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="${1:-$(cd "$here/../.." && pwd)}"
main="${2:-}"
cd "$root"
ceilings="yard/scripts/file-size-ceilings.txt"
[ -f "$ceilings" ] || exit 0

sizes=$(mktemp)
kept=$(mktemp)
out=$(mktemp)
trap 'rm -f "$sizes" "$kept" "$out"' EXIT

if [ -n "$main" ]; then
  git show "$main:$ceilings" >"$kept" 2>/dev/null || : >"$kept"
fi

# Each named path that is a file, as `<size> <path>`.
awk '
  /^[[:space:]]*(#|$)/ { next }
  { p = $0; sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", p); print p }' "$ceilings" |
  sort -u | while IFS= read -r path; do
    if [ -f "$path" ]; then
      printf '%s %s\n' "$(wc -l <"$path" | tr -d ' ')" "$path"
    fi
  done >"$sizes"

# The paths whose file differs from <main>'s: the branch changed them.
touched=$(mktemp)
trap 'rm -f "$sizes" "$kept" "$out" "$touched"' EXIT
if [ -n "$main" ]; then
  while IFS= read -r line; do
    path="${line#* }"
    if ! git diff --quiet "$main" -- "$path" 2>/dev/null; then
      printf '%s\n' "$path"
    fi
  done <"$sizes" >"$touched"
fi

awk -v out="$out" '
  FILENAME == ARGV[1] { p = $0; sub(/^[0-9]+ /, "", p); size[p] = $1 + 0; next }
  FILENAME == ARGV[2] { touched[$0] = 1; next }
  FILENAME == ARGV[3] { mains[$0]++; next }
  /^[[:space:]]*(#|$)/ { print > out; next }
  mains[$0] > 0 {
    p = $0; sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", p)
    if (!(p in touched)) { mains[$0]--; print > out; next }
  }
  /^[[:space:]]*[0-9]+[[:space:]]+/ {
    p = $0; sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", p)
    if ((p in size) && $1 + 0 > size[p]) {
      printf "clamped %s: %d -> %d lines\n", p, $1, size[p]
      print size[p] " " p > out
      next
    }
  }
  { print > out }' "$sizes" "$touched" "$kept" "$ceilings"

if ! cmp -s "$out" "$ceilings"; then
  cat "$out" >"$ceilings"
fi
exit 0
