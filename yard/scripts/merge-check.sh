#!/bin/sh
# Yard's repo's `merge_check` (contracts.md, the merge step): run at the merge
# step on the pushed head merged with main. Lists store/src/store/migrations/ and
# fails, naming both files, when two migrations share a version outside
# SHARED_VERSIONS in store/src/store/migration_checks.rs (an exact match of the
# version and its slugs, as `no_two_migrations_share_a_version_but_the_listed_ones`
# reads it). Two branches that each add a migration at one version both pass
# their own CI; only the merged tree shows the clash (t-398).
# The caller also runs quick source scans; there is no compile recheck.
#
# MERGE_CHECK_VERSIONS_DONE: set by repo-checks.sh, which ran the listing.
# Usage: merge-check.sh [<crate dir>], default the directory above this script.
set -eu
crate="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
migrations="$crate/store/src/store/migrations"
checks="$crate/store/src/store/migration_checks.rs"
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
