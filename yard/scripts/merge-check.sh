#!/bin/sh
# Yard's repo's `merge_check` (contracts.md, the merge step): run at the merge
# step on the pushed head merged with main. Lists src/store/migrations/ and
# fails, naming both files, when two migrations share a version outside
# SHARED_VERSIONS in src/store/migration_checks.rs (an exact match of the
# version and its slugs, as `no_two_migrations_share_a_version_but_the_listed_ones`
# reads it). Two branches that each add a migration at one version both pass
# their own CI; only the merged tree shows the clash (t-398).
#
# Then, when main has commits the PR head never built on (origin/main is not
# an ancestor of the head), it runs `cargo clippy --locked --all-targets --
# -D warnings` on the merged tree: in the crate, and in app/ when the merged
# tree changes app/ against main (DECISION-mergerecheck-1, t-626). Three
# branches that each pass CI against their own base can leave main unable
# to build together. A clippy failure on the merged tree is checked against
# main alone: when main fails too, the failure is main's, and the script says
# so and passes; main's fix-forward owns it. Cargo exits 101 for a failure of
# its own as well (a read-only target dir, no network), so main's failure
# counts only with rustc's `error: could not compile` in its output.
#
# MERGE_CHECK_VERSIONS_DONE: set by repo-checks.sh, which ran the listing.
# Usage: merge-check.sh [<crate dir>], default the directory above this script.
# CARGO names the cargo to run, default `cargo`.
set -eu
crate="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
migrations="$crate/src/store/migrations"
checks="$crate/src/store/migration_checks.rs"
for path in "$migrations" "$checks"; do
  if [ ! -e "$path" ]; then
    echo "merge-check.sh: $path is missing" >&2
    exit 2
  fi
done

# The migration listing is `migration_clashes` in repo-checks.sh, which also
# runs it over its once-listed files; run alone, this lists the directory once.
# MERGE_CHECK_VERSIONS_DONE says the caller already ran it.
if [ -z "${MERGE_CHECK_VERSIONS_DONE:-}" ]; then
  REPO_CHECKS_LIB=1
  . "$(dirname "$0")/repo-checks.sh"
  names=$(mktemp)
  (cd "$migrations" && ls -1 -- *.sql) >"$names"
  if ! migration_clashes "${migrations#"$PWD"/}" "$checks" "$names"; then
    rm -f "$names"
    echo "Rename the newer migration to a version after every migration on the base branch:"
    echo "the UTC time it is written, as YYYYMMDDHHMM (contracts.md, Migrations)."
    exit 1
  fi
  rm -f "$names"
  echo "merge-check.sh: no two migrations share a version outside SHARED_VERSIONS"
fi

# The clippy recheck. Outside a clone, or with no origin/main, there is no
# main to have moved.
cargo="${CARGO:-cargo}"
main=refs/remotes/origin/main
root=$(git -C "$crate" rev-parse --show-toplevel 2>/dev/null) || exit 0
main_sha=$(git -C "$root" rev-parse -q --verify "$main^{commit}") || exit 0
# The PR head: HEAD, unless HEAD is the merge with main yard just made, which
# no remote ref holds (the pushed head is on the remote, and a PR head that
# already merged main is not a merge made now); then its first parent.
head=HEAD
if [ "$(git -C "$root" rev-parse -q --verify 'HEAD^2' || true)" = "$main_sha" ] &&
  [ -z "$(git -C "$root" for-each-ref --count=1 --contains HEAD refs/remotes/origin)" ]; then
  head='HEAD^1'
fi
if git -C "$root" merge-base --is-ancestor "$main_sha" "$head"; then
  echo "merge-check.sh: main has not moved past the head; no clippy recheck"
  exit 0
fi

lint() {
  (cd "$1" && "$cargo" clippy --locked --all-targets -- -D warnings)
}

# A checkout of main alone, made on first need and removed on exit.
scratch=""
cleanup() {
  if [ -n "$scratch" ]; then
    git -C "$root" worktree remove --force "$scratch/main" >/dev/null 2>&1 || true
    rm -rf "$scratch"
  fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# Each crate to lint, as a path from the top of the clone.
prefix=$(git -C "$crate" rev-parse --show-prefix)
prefix="${prefix%/}"
dirs="${prefix:-.}"
if [ -f "$root/app/Cargo.toml" ] && ! git -C "$root" diff --quiet "$main_sha" HEAD -- app; then
  dirs="$dirs app"
fi
failed=0
for dir in $dirs; do
  echo "merge-check.sh: main has moved past the head; clippy on the merged tree in $dir"
  status=0
  lint "$root/$dir" || status=$?
  if [ "$status" -eq 0 ]; then
    continue
  fi
  # A cargo that could not run says nothing of main.
  if [ "$status" -eq 126 ] || [ "$status" -eq 127 ]; then
    echo "merge-check.sh: $cargo did not run (exit $status)"
    exit 1
  fi
  # Main alone is judged with its output kept out of this one's: the failure
  # the lane must fix is the merged tree's, and stays the last thing printed.
  if [ -z "$scratch" ]; then
    scratch=$(mktemp -d)
    git -C "$root" worktree add --quiet --detach "$scratch/main" "$main_sha"
  fi
  echo "merge-check.sh: clippy failed on the merged tree; running it on main alone"
  if [ ! -d "$scratch/main/$dir" ]; then
    echo "merge-check.sh: main has no crate in $dir, so no failure there is main's"
    failed=1
    continue
  fi
  main_status=0
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/$dir/target}" lint "$scratch/main/$dir" \
    >"$scratch/main.log" 2>&1 || main_status=$?
  if [ "$main_status" -eq 0 ]; then
    echo "merge-check.sh: clippy fails on the merge with main and passes on main: the merge does not build"
    failed=1
  elif [ "$main_status" -eq 101 ] && grep -q '^error: could not compile' "$scratch/main.log"; then
    echo "merge-check.sh: clippy fails on main too: the failure is main's, so this merge is not held for it"
    tail -n 20 "$scratch/main.log"
  else
    echo "merge-check.sh: clippy on main alone did not run to a result (exit $main_status): the merge is held"
    tail -n 20 "$scratch/main.log"
    failed=1
  fi
done
exit "$failed"
