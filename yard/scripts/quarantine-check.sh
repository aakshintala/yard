#!/usr/bin/env bash
# The quarantine bring-back check (t-897). This comment owns the rule.
#
# A branch fails when its yard/scripts/quarantine.txt has a line that main's
# history removed: a merge of main that took the branch's side of the file
# would otherwise skip a fixed test again with no one told.
#
#   - The branch's lines are the working tree's quarantine.txt, skipping blank
#     lines and lines starting with #.
#   - <base> is $FILE_SIZE_BASE, else origin/main, else HEAD^1 under
#     GITHUB_EVENT_NAME=pull_request, as file-size.sh finds it. With no base
#     the check prints that it skipped and passes. The base's history must be
#     whole: CI unshallows its checkout before running this.
#   - For each branch line the base's quarantine.txt does not have, it fails
#     when `git log -p <base> -- yard/scripts/quarantine.txt` shows that exact
#     line removed. The failure names the line and the commit that removed it.
#   - A line never on main passes: the coordinator's quarantine PRs add lines.
#   - On main (GITHUB_EVENT_NAME=push, or FILE_SIZE_MODE=main) the base is
#     HEAD^1, and a brought-back line is a warning: the script exits 0, as
#     file-size.sh does.
#
# Usage: quarantine-check.sh [<repo root>]
#   <repo root>  default: the repo this script is in.
set -euo pipefail

root="${1:-$(cd "$(dirname "$0")/../.." && pwd)}"
path=yard/scripts/quarantine.txt
cd "$root"

mode=pr
if [ "${FILE_SIZE_MODE:-}" = main ] || { [ -z "${FILE_SIZE_MODE:-}" ] && [ "${GITHUB_EVENT_NAME:-}" = push ]; }; then
  mode=main
fi

base="${FILE_SIZE_BASE:-}"
if [ "$mode" = main ]; then
  # On main a push judges what its commit brought in: the base is the commit
  # before it, so a line the push brought back that main had removed warns.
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

if [ ! -f "$path" ]; then
  echo "quarantine-check: no $path, nothing to check"
  exit 0
fi

lines=$(grep -vE '^[[:space:]]*(#|$)' "$path" || true)
at_base=$(git show "$base:$path" 2>/dev/null || true)
history=$(git log -p --format='commit %H' "$base" -- "$path" 2>/dev/null || true)

found=$(lines="$lines" at_base="$at_base" history="$history" awk '
  BEGIN {
    m = split(ENVIRON["at_base"], parts, "\n")
    for (i = 1; i <= m; i++) on_base[parts[i]] = 1
    m = split(ENVIRON["lines"], parts, "\n")
    for (i = 1; i <= m; i++) {
      if (parts[i] == "" || (parts[i] in on_base)) continue
      wanted[parts[i]] = 1
      order[++n] = parts[i]
    }
    # git log runs newest first: the first removal seen is the newest one.
    m = split(ENVIRON["history"], parts, "\n")
    for (i = 1; i <= m; i++) {
      l = parts[i]
      if (substr(l, 1, 7) == "commit ") { commit = substr(l, 8); continue }
      if (substr(l, 1, 4) == "--- ") continue
      if (substr(l, 1, 1) != "-") continue
      text = substr(l, 2)
      if ((text in wanted) && !(text in removed_by)) removed_by[text] = commit
    }
    for (i = 1; i <= n; i++)
      if (order[i] in removed_by)
        printf "%s\t%s\n", substr(removed_by[order[i]], 1, 12), order[i]
  }')

if [ -z "$found" ]; then
  echo "quarantine-check: ok"
  exit 0
fi

count=$(printf '%s\n' "$found" | wc -l | tr -d ' ')
if [ "$mode" = main ]; then
  word=warning
else
  word=error
fi
while IFS=$'\t' read -r commit line; do
  echo "quarantine-check: $word: $path has \"$line\", which $commit removed on $base; drop the line or quarantine the test under a new ticket"
done <<EOF
$found
EOF
if [ "$mode" = main ]; then
  echo "::warning title=quarantine-check::$count quarantine lines main removed are back"
  exit 0
fi
echo "quarantine-check: $count line(s) bring back quarantine entries main removed"
exit 1
