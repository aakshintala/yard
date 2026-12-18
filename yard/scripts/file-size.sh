#!/usr/bin/env bash
# The file-size ratchet (t-549, D-549-1). This comment owns the rule.
#
# Counted: tracked files (git ls-files) ending in .rs, .js or .md under yard/
# and app/, skipping fixtures and vendored or generated files:
# yard/console/fixtures/, any path with a vendor/ directory, and *.min.js.
# A file's size is its line count, as `wc -l` gives it.
#
#   - Over 800 lines: a warning. The file passes and may grow up to 1,500.
#   - Over 1,500 lines: a failure, unless yard/scripts/file-size-ceilings.txt
#     gives the file a ceiling. Then it fails only when it grows past that
#     ceiling. A file under its ceiling passes: lowering the ceiling when a
#     file shrinks is the author's choice, never forced. A file that drops
#     under 1,500 may have its line deleted.
#
# Who is judged (P-3168, D-549-9). A file that grows past its ceiling is
# raised in the same PR: edit its line in the ceilings file and put a one-line
# reason on it (a `# reason` line above the entry). A lane never lowers or
# deletes another file's entry; splits are their own tickets.
#
# Yard writes the raise (t-702, D-702-1; yard/docs/design/pipeline.md,
# section 5, "A check failed only on file size"). When the local check's
# only named failure is this script's growth failure, yard runs
# file-size-raise.sh, which raises each file's entry to its size under a new
# reason line, `# <ticket>: grew <old> -> <new> lines`. Yard commits the
# raise on the branch, with no model job, and runs the check again in full. The
# 3,000-line stop: a file whose new size is over 3,000 lines is never raised
# by yard. Its failure says to split it or ask, and goes to a fix job.
#
# Yard clamps after a merge of main (t-896; pipeline.md section 5, "A merge
# of main changed the ceilings file"): file-size-clamp.sh lowers each entry the
# union merge kept above its file's size, and yard amends the merge with it, or commits it on top of a repair job's later commits; main's own line is lowered only for a file the branch changed.
#
# Changes to the ceilings file (D-663-1), checked on a pull request against
# the ceilings file at the merge-base:
#   - Raising (or adding) an entry: it may go up to the file's size in the
#     PR's tree and no higher, in every PR: a ceiling is never headroom. So a
#     PR that changes only the ceilings file may raise an unchanged oversized
#     file to its current size, which records an overshoot main already has.
#   - A raised entry needs a reason: the `#` line directly above it. It must
#     be new in this PR, or different from the line above that entry at the
#     merge-base. An unchanged old reason above a raised number fails.
#   - An entry for a file the PR changed may be lowered, but not below the
#     file's size in the PR's tree, and deleted only when the file is 1,500
#     lines or fewer. For a file the PR did not change, lowering or deleting
#     its entry fails, except deleting an entry for a path no longer counted
#     (gone, or moved out of the counted set): that entry fails nothing.
#   - On a pull request (the default), only files the change touched are
#     judged: those in `git diff --name-only <base>...HEAD`, plus uncommitted
#     changes. <base> is $FILE_SIZE_BASE, else origin/main, else HEAD^1 under
#     GITHUB_EVENT_NAME=pull_request; with none of these every file is judged.
#     A file the PR did not change never fails it, whatever main grew it to.
#     A touched file is judged against the larger of its limit and its size
#     at `git merge-base <base> HEAD` (0 if it did not exist there), so it
#     fails only when it grows past both: growth main made since the PR
#     branched never fails the PR.
#   - On main (GITHUB_EVENT_NAME=push, or FILE_SIZE_MODE=main) a file over its
#     ceiling is reported as a warning and the script exits 0, so main is
#     never red from growth a PR already recorded or that merged before the
#     ratchet. It also prints one GitHub Actions annotation naming them all,
#     `::warning title=file-size::<n> files over their ceiling on main: <path>
#     (<size> > <ceiling>), ...`, shown on the run's summary page. It raises
#     no ceiling and files nothing.
#
# The ceilings file holds one line per file, `<ceiling> <path>`, path from
# the repo root; blank lines and lines starting with # are skipped. It was
# seeded with each file's size when the ratchet began. A ceiling naming a
# file no longer counted is reported and fails nothing. The repo's
# .gitattributes merges the ceilings file with merge=union (t-684), so after a
# merge one path may have several lines: the largest ceiling wins.
#
# Usage: file-size.sh [<repo root> [<file list>]]
#   <repo root>  default: the repo this script is in.
#   <file list>  a file (or - for stdin) holding the repo's tracked paths,
#                one per line, as `git ls-files` prints them. A caller that
#                runs several checks lists the files once and hands each the
#                list; with none given, this script runs git ls-files itself.
# The counting is one wc over all the counted files, never one per file.
set -euo pipefail

warn_at=800
fail_at=1500
stop_at=3000

root="${1:-$(cd "$(dirname "$0")/../.." && pwd)}"
list="${2:-}"
ceilings="$root/yard/scripts/file-size-ceilings.txt"
cd "$root"

mode=pr
if [ "${FILE_SIZE_MODE:-}" = main ] || { [ -z "${FILE_SIZE_MODE:-}" ] && [ "${GITHUB_EVENT_NAME:-}" = push ]; }; then
  mode=main
fi

# The files this change touched, one per line; empty with judge_all=1 when no
# base can be found. mb is the merge-base of the base and HEAD.
changed=""
judge_all=0
mb=""
if [ "$mode" = pr ]; then
  base="${FILE_SIZE_BASE:-}"
  if [ -z "$base" ]; then
    if git rev-parse -q --verify origin/main >/dev/null 2>&1; then
      base=origin/main
    elif [ "${GITHUB_EVENT_NAME:-}" = pull_request ] && git rev-parse -q --verify 'HEAD^1' >/dev/null 2>&1; then
      base='HEAD^1'
    fi
  fi
  if [ -n "$base" ] && git rev-parse -q --verify "$base" >/dev/null 2>&1; then
    if [ "$base" = 'HEAD^1' ]; then
      changed=$(git diff --name-only HEAD^1 HEAD)
    else
      changed=$(git diff --name-only "$base"...HEAD 2>/dev/null || git diff --name-only "$base" HEAD)
    fi
    mb=$(git merge-base "$base" HEAD 2>/dev/null || true)
    if git rev-parse -q --verify HEAD >/dev/null 2>&1; then
      changed=$(printf '%s\n%s\n' "$changed" "$(git diff --name-only HEAD)")
    fi
  else
    judge_all=1
  fi
fi

if [ -z "$list" ]; then
  tracked=$(git ls-files)
elif [ "$list" = - ]; then
  tracked=$(cat)
else
  tracked=$(cat "$list")
fi

counted=$(printf '%s\n' "$tracked" \
  | grep -E '^(yard|app)/.*\.(rs|js|md)$' \
  | grep -vE '^yard/console/fixtures/|(^|/)vendor/|\.min\.js$' || true)

[ -f "$ceilings" ] || ceilings=/dev/null

# Each touched, counted file's size at the merge-base, `<lines> <path>` per
# line; 0 for a file that did not exist there. One git show per file.
base_sizes=""
if [ -n "$mb" ]; then
  while IFS= read -r path; do
    [ -n "$path" ] || continue
    n=$( (git show "$mb:$path" 2>/dev/null || true) | wc -l | tr -d ' ')
    base_sizes=$(printf '%s\n%s %s' "$base_sizes" "$n" "$path")
  done <<EOF
$(printf '%s\n' "$changed" | grep -xF -f <(printf '%s\n' "$counted") | sort -u || true)
EOF
fi

# The ceilings file at the merge-base, to judge what this PR changed in it.
check_entries=0
base_ceilings=""
if [ -n "$mb" ]; then
  check_entries=1
  base_ceilings=$(git show "$mb:yard/scripts/file-size-ceilings.txt" 2>/dev/null || true)
fi

# wc prints `<lines> <path>` per file, then a total line, which awk skips
# (xargs may split a long list into several runs, each with its own total).
# The three lists go to awk as files: Linux refuses an environment string
# over 128 KiB, and the ceilings file outgrew that.
lists=$(mktemp -d)
trap 'rm -rf "$lists"' EXIT
printf '%s' "$changed" > "$lists/changed"
printf '%s' "$base_sizes" > "$lists/base_sizes"
printf '%s' "$base_ceilings" > "$lists/base_ceilings"
{ [ -z "$counted" ] || { printf '%s\n' "$counted" | tr '\n' '\0' | xargs -0 wc -l; }; } | awk \
  -v lists="$lists" -v mode="$mode" -v judge_all="$judge_all" -v check_entries="$check_entries" -v warn_at="$warn_at" -v fail_at="$fail_at" -v stop_at="$stop_at" -v ceilings_name="yard/scripts/file-size-ceilings.txt" '
  # The whole file at path, without its last newline.
  function slurp(path,    s, l) {
    s = ""
    while ((getline l < path) > 0) s = s l "\n"
    close(path)
    return substr(s, 1, length(s) - 1)
  }
  BEGIN {
    # The lists come as files: BSD awk refuses a newline in -v.
    m = split(slurp(lists "/changed"), parts, "\n")
    for (i = 1; i <= m; i++) if (parts[i] != "") touched[parts[i]] = 1
    m = split(slurp(lists "/base_sizes"), parts, "\n")
    for (i = 1; i <= m; i++) {
      if (parts[i] == "") continue
      p = parts[i]
      sub(/^[0-9]+ /, "", p)
      split(parts[i], f, " ")
      at_base[p] = f[1] + 0
    }
    # The ceilings file at the merge-base: for each path its largest entry, the
    # line above that entry, and how often each line appears.
    m = split(slurp(lists "/base_ceilings"), parts, "\n")
    prev = ""
    for (i = 1; i <= m; i++) {
      line = parts[i]
      base_count[line]++
      if (line !~ /^[[:space:]]*(#|$)/) {
        split(line, f, " ")
        if (f[1] ~ /^[0-9]+$/ && f[2] != "") {
          p = line
          sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", p)
          if (!(p in base_ceiling) || f[1] + 0 > base_ceiling[p]) {
            base_ceiling[p] = f[1] + 0
            base_reason[p] = prev
          }
        }
      }
      prev = line
    }
  }
  FILENAME != "-" {
    cur_count[$0]++
    above = prev_line
    prev_line = $0
    if ($0 ~ /^[[:space:]]*(#|$)/) next
    if ($1 !~ /^[0-9]+$/ || NF < 2) {
      printf "file-size.sh: %s:%d: not `<ceiling> <path>`: %s\n", ceilings_name, FNR, $0
      bad = 1
      next
    }
    path = $0
    sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", path)
    # Union merges (t-684) leave several lines for one path: the largest wins.
    if (!(path in ceiling) || $1 + 0 > ceiling[path]) {
      ceiling[path] = $1 + 0
      reason[path] = above
    }
    next
  }
  {
    n = $1 + 0
    path = $0
    sub(/^[[:space:]]*[0-9]+ /, "", path)
    # Every counted path is under yard/ or app/, so a bare "total" is the total line.
    if (path == "total") next
    seen[path] = 1
    size[path] = n
    files++
    limit = fail_at
    if (path in ceiling && ceiling[path] > limit) limit = ceiling[path]
    # A touched file is held to the larger of its limit and its size at the
    # merge-base, so growth main already made does not fail this PR.
    held = limit
    if (path in at_base && at_base[path] > held) held = at_base[path]
    if (n > limit) {
      if (path in ceiling && ceiling[path] > fail_at)
        what = sprintf("%d lines, past its ceiling of %d in %s; raise the ceiling with a reason in this PR", n, ceiling[path], ceilings_name)
      else if (path in ceiling)
        what = sprintf("%d lines, over %d; split it, or raise its existing ceiling of %d in %s with a reason in this PR", n, fail_at, ceiling[path], ceilings_name)
      else
        what = sprintf("%d lines, over %d; split it, or add a ceiling with a reason in %s", n, fail_at, ceilings_name)
      if (mode == "pr" && (judge_all || path in touched) && n > held) {
        if (held > limit)
          what = sprintf("%d lines, grew past max(its limit of %d, its %d lines at the merge-base); raise the ceiling with a reason in %s in this PR", n, limit, held, ceilings_name)
        # Past the stop yard raises nothing (t-702): the author splits it or asks.
        if (n > stop_at)
          what = sprintf("%s; it is over %d lines, so yard does not raise it: split it, or ask", what, stop_at)
        printf "FAIL %s: %s\n", path, what
        failed++
      } else {
        printf "warn %s: %s\n", path, what
        warned++
        if (mode == "main") {
          over++
          overs = overs (over > 1 ? ", " : "") sprintf("%s (%d > %d)", path, n, limit)
        }
      }
    } else if (n > warn_at) {
      printf "warn %s: %d lines, over %d\n", path, n, warn_at
      warned++
    }
  }
  function entry_fail(path, text) {
    printf "FAIL %s: its entry in %s %s\n", path, ceilings_name, text
    failed++
  }
  END {
    for (path in ceiling) if (!(path in seen)) {
      printf "note %s: has a ceiling in %s but is not counted; its line may go\n", path, ceilings_name
    }
    if (check_entries) {
      # Raised or added entries.
      for (path in ceiling) {
        c = ceiling[path]
        had = path in base_ceiling
        b = had ? base_ceiling[path] : 0
        if (had && c <= b) continue
        n = (path in size) ? size[path] : 0
        from = had ? sprintf("was raised from %d to %d", b, c) : sprintf("was added at %d", c)
        if (c > n)
          entry_fail(path, sprintf("%s, above its %d lines; a ceiling may go up to the file'"'"'s size and no higher", from, n))
        r = reason[path]
        if (r !~ /^[[:space:]]*#+[[:space:]]*[^#[:space:]]/ || (had && r == base_reason[path]) || (!had && cur_count[r] <= base_count[r]))
          entry_fail(path, sprintf("%s with no new reason; write why this PR raised it on a `# reason` line directly above the entry", from))
      }
      # Each entry line of the merge-base that is gone, for a file this PR did
      # not change and that is still counted: a smaller duplicate may not go
      # either. Only the largest entry may be replaced, by a raise.
      for (line in base_count) {
        if (line ~ /^[[:space:]]*(#|$)/) continue
        split(line, f, " ")
        if (f[1] !~ /^[0-9]+$/ || f[2] == "" || cur_count[line] >= base_count[line]) continue
        p = line
        sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "", p)
        if ((p in touched) || !(p in seen)) continue
        if ((p in ceiling) && f[1] + 0 == base_ceiling[p] && ceiling[p] > base_ceiling[p]) continue
        if ((p in ceiling) && f[1] + 0 == base_ceiling[p] && ceiling[p] < base_ceiling[p]) continue
        entry_fail(p, sprintf("line `%s` was removed or changed, but this PR did not change the file; a PR never lowers or deletes the entries of files it did not change", line))
      }
      # Lowered or deleted entries.
      for (path in base_ceiling) {
        b = base_ceiling[path]
        n = (path in size) ? size[path] : 0
        if (path in ceiling) {
          c = ceiling[path]
          if (c >= b) continue
          if (!(path in touched))
            entry_fail(path, sprintf("was lowered from %d to %d, but this PR did not change the file; a PR lowers only the entries of files it changes", b, c))
          else if (c < n)
            entry_fail(path, sprintf("was lowered from %d to %d, under its %d lines; lower it no further than the file'"'"'s size", b, c, n))
        } else if (path in seen) {
          if (!(path in touched))
            entry_fail(path, sprintf("of %d was deleted, but this PR did not change the file; a PR deletes only the entries of files it changes", b))
          else if (n > fail_at)
            entry_fail(path, sprintf("of %d was deleted, but the file has %d lines, over %d; keep the entry", b, n, fail_at))
        }
      }
    }
    if (over > 0)
      printf "::warning title=file-size::%d files over their ceiling on main: %s\n", over, overs
    printf "file-size.sh: %d files counted, %d over %d lines, %d failed\n", files, warned + failed, warn_at, failed + 0
    exit (failed > 0 || bad) ? 1 : 0
  }
' "$ceilings" -
