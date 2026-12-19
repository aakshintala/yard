#!/usr/bin/env bash
# Lists the files of yard/ and app/ that have grown too big, busiest first,
# for the daily split review. File size is an architecture signal for that
# review, never a gate (owner ruling 12-19, t-1051). What counts, the order,
# the exclusions and the line format: yard/docs/design/pipeline.md section 5,
# "File size never gates". No CI job runs this.
#
# Usage: file-size-report.sh [ref]. Commits are counted on `ref`, by default
# origin/main when the clone has it, else main. It reads the checkout it sits in.
set -euo pipefail
root="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
cd "$root"
git() { command git -c core.quotePath=false "$@"; }

ref="${1:-}"
if [ -z "$ref" ]; then
  if git rev-parse --verify -q origin/main >/dev/null; then ref=origin/main; else ref=main; fi
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Commits on the ref in the window, one line per file each touched.
git log "$ref" --since='7 days ago' --format= --name-only -- yard app \
  | grep . > "$tmp/churn" || true

# Tracked files over 800 lines, minus the exclusions: `lines<TAB>path`.
git ls-files -- yard app \
  | grep -E '\.(rs|js|md)$' \
  | grep -vE '(^|/)(fixtures|vendor|node_modules)/|\.min\.js$|^app/screens/[^/]*\.txt$' \
  | while IFS= read -r f; do [ -f "$f" ] && printf '%s\0' "$f"; done \
  | xargs -0 awk '{ n[FILENAME] = FNR } END { for (f in n) if (n[f] > 800) print n[f] "\t" f }' \
  > "$tmp/sizes" || true

# Score is lines x commits; quiet files score 0 and so follow, by lines.
awk -F'\t' -v OFS='\t' -v churn="$tmp/churn" '
  FILENAME == churn { c[$0]++; next }
  { k = ($2 in c) ? c[$2] : 0; print $1 * k, $1, k, $2 }
' "$tmp/churn" "$tmp/sizes" \
  | sort -t "$(printf '\t')" -k1,1nr -k2,2nr -k4,4 \
  | awk -F'\t' '{ print $2 " " $3 " " $4 }'
