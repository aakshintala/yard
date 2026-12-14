#!/usr/bin/env bash
# Yard's own ceiling raise (t-702, D-702-1). The rule is in
# yard/docs/design/pipeline.md, section 5, "A check failed only on file size",
# and in the header of file-size.sh.
#
# Runs file-size.sh on the tree. When its only failures are files that grew
# past their limit, and each one already has a ceiling or crossed 1,500 lines
# in this change, it raises each file's entry in
# yard/scripts/file-size-ceilings.txt to the file's size, with a new reason
# line above it: `# <ticket>: grew <old> -> <new> lines`. Then it runs
# file-size.sh again. It commits nothing: the conductor commits the change.
#
# It raises nothing, and leaves the ceilings file as it found it, when:
#   - file-size.sh passes: there is nothing to raise;
#   - any failure is not a file's growth (an entry failure, or one it cannot
#     read);
#   - a file that grew has no ceiling and was already over 1,500 lines at the
#     merge-base;
#   - a file's new size is over 3,000 lines: split it, or ask;
#   - file-size.sh still fails after the raise.
#
# Usage: file-size-raise.sh <ticket> [<repo root>]
# Exits 0 with the raise written, 1 with nothing written.
set -euo pipefail

stop_at=3000
fail_at=1500

ticket="${1:?usage: file-size-raise.sh <ticket> [<repo root>]}"
here="$(cd "$(dirname "$0")" && pwd)"
root="${2:-$(cd "$here/../.." && pwd)}"
script="$here/file-size.sh"
cd "$root"
ceilings="yard/scripts/file-size-ceilings.txt"

if out=$(bash "$script" "$root" 2>&1); then
  echo "file-size-raise.sh: file-size.sh passes; nothing to raise"
  exit 1
fi
printf '%s\n' "$out"

base="${FILE_SIZE_BASE:-}"
if [ -z "$base" ] && git rev-parse -q --verify origin/main >/dev/null 2>&1; then
  base=origin/main
fi
mb=""
if [ -n "$base" ]; then
  mb=$(git merge-base "$base" HEAD 2>/dev/null || true)
fi

# The largest ceiling the file has, or nothing.
ceiling_of() {
  [ -f "$ceilings" ] || return 0
  awk -v p="$1" '
    /^[[:space:]]*(#|$)/ { next }
    { path = $0; sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", path)
      if (path == p && (best == "" || $1 + 0 > best)) best = $1 + 0 }
    END { if (best != "") print best }' "$ceilings"
}

# Each raise as `<old> <new> <path>`.
raises=""
fails=0
while IFS= read -r line; do
  case "$line" in FAIL\ *) ;; *) continue ;; esac
  fails=$((fails + 1))
  rest=${line#FAIL }
  path=${rest%%: *}
  what=${rest#*: }
  if ! [[ "$what" =~ ^([0-9]+)\ lines,\ (past|over|grew) ]]; then
    echo "file-size-raise.sh: $path: not a file's growth; nothing raised"
    exit 1
  fi
  new=${BASH_REMATCH[1]}
  had=$(ceiling_of "$path")
  at_base=0
  if [ -n "$mb" ]; then
    at_base=$( (git show "$mb:$path" 2>/dev/null || true) | wc -l | tr -d ' ')
  fi
  if [ -z "$had" ] && [ "$at_base" -gt "$fail_at" ]; then
    echo "file-size-raise.sh: $path: no ceiling, and $at_base lines before this change; nothing raised"
    exit 1
  fi
  if [ "$new" -gt "$stop_at" ]; then
    echo "file-size-raise.sh: $path: $new lines, over $stop_at; split it, or ask; nothing raised"
    exit 1
  fi
  old=${had:-$at_base}
  if [ "$at_base" -gt "$old" ]; then old=$at_base; fi
  raises=$(printf '%s\n%s %s %s' "$raises" "$old" "$new" "$path")
done <<<"$out"

if [ "$fails" -eq 0 ] || [ -z "$raises" ]; then
  echo "file-size-raise.sh: no file grew past its limit; nothing raised"
  exit 1
fi

backup=$(mktemp)
trap 'rm -f "$backup"' EXIT
[ -f "$ceilings" ] && cp "$ceilings" "$backup" || : >"$backup"

# Each file's largest entry is replaced by the reason and the new entry; a
# file with no entry gets both at the end.
RAISES="$raises" TICKET="$ticket" awk '
  BEGIN {
    m = split(ENVIRON["RAISES"], parts, "\n")
    for (i = 1; i <= m; i++) {
      if (parts[i] == "") continue
      split(parts[i], f, " ")
      p = parts[i]; sub(/^[0-9]+ [0-9]+ /, "", p)
      old[p] = f[1]; new[p] = f[2]; order[++n] = p
    }
  }
  { line[NR] = $0
    if ($0 ~ /^[[:space:]]*(#|$)/) next
    p = $0; sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", p)
    if ((p in new) && (!(p in at) || $1 + 0 > best[p])) { at[p] = NR; best[p] = $1 + 0 }
  }
  END {
    for (i = 1; i <= n; i++) if (order[i] in at) here[at[order[i]]] = order[i]
    for (r = 1; r <= NR; r++) {
      if (r in here) {
        p = here[r]
        printf "# %s: grew %d -> %d lines\n%d %s\n", ENVIRON["TICKET"], old[p], new[p], new[p], p
      } else print line[r]
    }
    for (i = 1; i <= n; i++) if (!(order[i] in at)) {
      p = order[i]
      printf "# %s: grew %d -> %d lines\n%d %s\n", ENVIRON["TICKET"], old[p], new[p], new[p], p
    }
  }' "$backup" >"$ceilings"

if ! after=$(bash "$script" "$root" 2>&1); then
  cp "$backup" "$ceilings"
  printf '%s\n' "$after"
  echo "file-size-raise.sh: file-size.sh still fails after the raise; nothing raised"
  exit 1
fi
printf '%s\n' "$after"
printf '%s\n' "$raises" | while read -r old new path; do
  [ -n "$path" ] && echo "raised $path: $old -> $new lines"
done
exit 0
