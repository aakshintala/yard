#!/bin/sh
# Yard's repo's `merge_check` (contracts.md, the merge step): run at the merge
# step on the pushed head merged with main. Lists src/store/migrations/ and
# fails, naming both files, when two migrations share a version outside
# SHARED_VERSIONS in src/store/migration_checks.rs (an exact match of the
# version and its slugs, as `no_two_migrations_share_a_version_but_the_listed_ones`
# reads it). Two branches that each add a migration at one version both pass
# their own CI; only the merged tree shows the clash (t-398).
#
# Usage: merge-check.sh [<crate dir>], default the directory above this script.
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

# The listed groups, one line each: `<version> <slug> <slug>...`, slugs sorted.
# The block's quoted strings and its `&[` and `]` are read in order, past
# its first line (the type and the outer `&[`): the version, then the slugs
# between `&[` and `]`, then the reason, skipped.
listed=$(
  sed -n '/^const SHARED_VERSIONS/,/^];/p' "$checks" | sed 1d |
    grep -o '"[^"]*"\|&\[\|\]' |
    awk '
      /^&\[$/ { inside = 1; slugs = ""; next }
      /^\]$/ {
        if (inside && version != "") print version slugs
        inside = 0; version = ""; next
      }
      {
        text = substr($0, 2, length($0) - 2)
        if (inside) { slugs = slugs " " text; next }
        if (text ~ /^[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]$/) version = text
      }
    ' |
    while read -r version rest; do
      printf '%s %s\n' "$version" "$(printf '%s\n' $rest | sort | tr '\n' ' ' | sed 's/ $//')"
    done
)

# Every migration, one line each: `<version> <file name>`, in name order.
names=$(cd "$migrations" && ls -1 -- *.sql | sort)
failed=0
for version in $(printf '%s\n' "$names" | sed 's/_.*//' | sort | uniq -d); do
  files=$(printf '%s\n' "$names" | grep "^${version}_")
  slugs=$(printf '%s\n' "$files" | sed "s/^${version}_//; s/\.sql\$//" | sort | tr '\n' ' ' | sed 's/ $//')
  if printf '%s\n' "$listed" | grep -qxF "$version $slugs"; then
    continue
  fi
  failed=1
  echo "migration version $version is in more than one file:"
  printf '%s\n' "$files" | sed "s|^|  ${migrations#"$PWD"/}/|"
done
if [ "$failed" -ne 0 ]; then
  echo "Rename the newer migration to a version after every migration on the base branch:"
  echo "the UTC time it is written, as YYYYMMDDHHMM (contracts.md, Migrations)."
  exit 1
fi
echo "merge-check.sh: no two migrations share a version outside SHARED_VERSIONS"
