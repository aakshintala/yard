#!/usr/bin/env bash
# The quarantine bring-back check (t-897, t-969, t-3394). This comment owns the rule.
#
# Each quarantine entry is a file in yard/scripts/quarantine/<workspace>/,
# yard/ or app/ (the directory's README holds the list's rule). A branch fails when it has an entry file whose path
# main's history deleted: a merge that kept the branch's side would otherwise
# skip a fixed test again with no one told.
#
#   - <base> is $QUARANTINE_BASE, else origin/main, else HEAD^1 under
#     GITHUB_EVENT_NAME=pull_request. With no base the check prints that it
#     skipped and passes. The base's history must be
#     whole: CI unshallows its checkout before running this. A shallow base
#     fails every entry it does not hold, since git log cannot see past its
#     boundary commits (t-3394).
#   - For each entry file in the working tree that <base> does not have, it
#     fails when `git log --full-history --diff-filter=D <base>` shows that
#     path deleted, naming the newest commit that deleted it. --full-history
#     walks every parent of a merge, so a deletion on a merged side counts.
#   - The same goes for the entry's old place, a file straight in the
#     directory before the workspace folders: a deletion there counts.
#   - An entry never on main passes: the coordinator's quarantine PRs add files.
#   - A brought-back entry (t-3394) passes only when its first line is a ticket
#     (`t-<n>`) and no version of that entry in main's history names that
#     ticket. Every version counts: the old place, each repointing, the
#     versions that came before a deletion, and every merged side. A history
#     that cannot be read fails the entry; it is never read as "no old ticket".
#     The check reads the ticket's text only: the merge step refuses a closed
#     ticket or the ticket being merged (conductor/drive/quarantine.rs), and
#     review must check that the named ticket exists and is open.
#   - On main (GITHUB_EVENT_NAME=push, or QUARANTINE_MODE=main) the base is
#     HEAD^1. A brought-back entry that fails the ticket rule is a warning: the
#     script exits 0. An unreadable or shallow history is an error in every
#     mode and exits 1.
#
# Usage: quarantine-check.sh [<repo root>]
#   <repo root>  default: the repo this script is in.
set -euo pipefail

root="${1:-$(cd "$(dirname "$0")/../.." && pwd)}"
dir=yard/scripts/quarantine
cd "$root"

mode=pr
if [ "${QUARANTINE_MODE:-}" = main ] || { [ -z "${QUARANTINE_MODE:-}" ] && [ "${GITHUB_EVENT_NAME:-}" = push ]; }; then
  mode=main
fi

base="${QUARANTINE_BASE:-}"
if [ "$mode" = main ]; then
  # On main a push judges what its commit brought in: the base is the commit
  # before it, so an entry the push brought back that main had deleted warns.
  base='HEAD^1'
elif [ -z "$base" ]; then
  if git rev-parse -q --verify origin/main >/dev/null 2>&1; then
    base=origin/main
  elif [ "${GITHUB_EVENT_NAME:-}" = pull_request ]; then
    base='HEAD^1'
  fi
fi
if [ -z "$base" ] || ! git rev-parse -q --verify "$base" >/dev/null 2>&1; then
  echo "quarantine-check: no base (QUARANTINE_BASE, origin/main or HEAD^1 on main), skipped"
  exit 0
fi

# A shallow base stops at its boundary commits: git log reads nothing older
# there, so a deletion or an earlier ticket can be cut off without a sign.
shallow=0
shallow_file=$(git rev-parse --git-path shallow)
if [ -s "$shallow_file" ]; then
  reachable=$(git rev-list "$base") || {
    echo "quarantine-check: error: cannot list $base's history; the check fails without it"
    exit 1
  }
  if grep -qxFf "$shallow_file" <<<"$reachable"; then
    shallow=1
  fi
fi

# Prints the first line of every version of an entry that <base>'s history
# holds, at its workspace path or its old place: each commit that touched
# either, and each of its parents. --full-history keeps every merged side,
# which the default simplification would drop when a merge's tree matches its
# first parent. Returns non-zero when any of it cannot be read, so the caller
# fails the entry instead of reading a gap as "none".
main_first_lines() {
  local base=$1 path=$2 legacy=$3 commit parents at place listed content line lines
  lines=$(git log --full-history --format='%H %P' "$base" -- ":(literal)$path" ":(literal)$legacy") || return 1
  while read -r commit parents; do
    for at in $commit $parents; do
      for place in "$path" "$legacy"; do
        listed=$(git ls-tree "$at" -- "$place") || return 1
        [ -n "$listed" ] || continue
        content=$(git show "$at:$place") || return 1
        line=$(head -n 1 <<<"$content")
        printf '%s\n' "$line"
      done
    done
  done <<<"$lines"
}

word=error
[ "$mode" = main ] && word=warning
count=0
hard=0
for path in "$dir"/*/*; do
  [ -f "$path" ] || continue
  git cat-file -e "$base:$path" 2>/dev/null && continue
  if [ "$shallow" = 1 ]; then
    echo "quarantine-check: error: $path is not on $base, and $base's history is shallow; the entry fails without the whole history"
    count=$((count + 1))
    hard=1
    continue
  fi
  # Before the workspace folders the entry was a file straight in $dir: a
  # fix that deleted it there is a deletion of this entry too (F-4429).
  legacy="$dir/${path##*/}"
  if ! commit=$(git log -1 --full-history --diff-filter=D --format=%H "$base" -- ":(literal)$path" ":(literal)$legacy"); then
    echo "quarantine-check: error: cannot read $base's history of $path; the entry fails without it"
    count=$((count + 1))
    hard=1
    continue
  fi
  [ -n "$commit" ] || continue
  first=$(head -n 1 "$path")
  if ! [[ $first =~ ^t-[0-9]+$ ]]; then
    echo "quarantine-check: $word: $path is back, and its first line '$first' is not a ticket (t-<n>)"
    count=$((count + 1))
    continue
  fi
  if ! versions=$(main_first_lines "$base" "$path" "$legacy"); then
    echo "quarantine-check: error: cannot read $base's history of $path; the entry fails without it"
    count=$((count + 1))
    hard=1
    continue
  fi
  if grep -qxF -- "$first" <<<"$versions"; then
    echo "quarantine-check: $word: $path is back under $first, which $base named for it (deleted by ${commit:0:12}); quarantine the test under a new ticket"
    count=$((count + 1))
    continue
  fi
  echo "quarantine-check: $path is back under $first, a ticket $base never named for it"
done

if [ "$count" = 0 ]; then
  echo "quarantine-check: ok"
  exit 0
fi
if [ "$mode" = main ] && [ "$hard" = 0 ]; then
  echo "::warning title=quarantine-check::$count quarantine entries main deleted are back"
  exit 0
fi
echo "quarantine-check: $count entry file(s) bring back quarantine entries main deleted, or cannot be checked"
exit 1
