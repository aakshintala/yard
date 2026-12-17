#!/usr/bin/env bash
# The quarantine bring-back check (t-897, t-969). This comment owns the rule.
#
# Each quarantine entry is a file in yard/scripts/quarantine/<workspace>/,
# yard/ or app/ (the directory's README holds the list's rule). A branch fails when it has an entry file whose path
# main's history deleted: a merge that kept the branch's side would otherwise
# skip a fixed test again with no one told.
#
#   - <base> is $FILE_SIZE_BASE, else origin/main, else HEAD^1 under
#     GITHUB_EVENT_NAME=pull_request, as file-size.sh finds it. With no base
#     the check prints that it skipped and passes. The base's history must be
#     whole: CI unshallows its checkout before running this.
#   - For each entry file in the working tree that <base> does not have, it
#     fails when `git log --diff-filter=D <base>` shows that path deleted,
#     naming the newest commit that deleted it.
#   - The same goes for the entry's old place, a file straight in the
#     directory before the workspace folders: a deletion there counts.
#   - An entry never on main passes: the coordinator's quarantine PRs add files.
#   - On main (GITHUB_EVENT_NAME=push, or FILE_SIZE_MODE=main) the base is
#     HEAD^1, and a brought-back entry is a warning: the script exits 0, as
#     file-size.sh does.
#
# Usage: quarantine-check.sh [<repo root>]
#   <repo root>  default: the repo this script is in.
set -euo pipefail

root="${1:-$(cd "$(dirname "$0")/../.." && pwd)}"
dir=yard/scripts/quarantine
cd "$root"

mode=pr
if [ "${FILE_SIZE_MODE:-}" = main ] || { [ -z "${FILE_SIZE_MODE:-}" ] && [ "${GITHUB_EVENT_NAME:-}" = push ]; }; then
  mode=main
fi

base="${FILE_SIZE_BASE:-}"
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
  echo "quarantine-check: no base (FILE_SIZE_BASE, origin/main or HEAD^1 on main), skipped"
  exit 0
fi

word=error
[ "$mode" = main ] && word=warning
count=0
for path in "$dir"/*/*; do
  [ -f "$path" ] || continue
  git cat-file -e "$base:$path" 2>/dev/null && continue
  commit=$(git log -1 --diff-filter=D --format=%H "$base" -- ":(literal)$path" 2>/dev/null || true)
  if [ -z "$commit" ]; then
    # Before the workspace folders the entry was a file straight in $dir: a
    # fix that deleted it there is a deletion of this entry too (F-4429).
    legacy="$dir/${path##*/}"
    commit=$(git log -1 --diff-filter=D --format=%H "$base" -- ":(literal)$legacy" 2>/dev/null || true)
  fi
  [ -n "$commit" ] || continue
  count=$((count + 1))
  echo "quarantine-check: $word: $path is back, which ${commit:0:12} deleted on $base; delete the file or quarantine the test under a new ticket"
done

if [ "$count" = 0 ]; then
  echo "quarantine-check: ok"
  exit 0
fi
if [ "$mode" = main ]; then
  echo "::warning title=quarantine-check::$count quarantine entries main deleted are back"
  exit 0
fi
echo "quarantine-check: $count entry file(s) bring back quarantine entries main deleted"
exit 1
