#!/bin/sh
# Exercise the real merge-check in a temporary non-git tree, without builds.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/yard/scripts" "$tmp/yard/store/src/store/migrations"
cp "$root/yard/scripts/repo-checks.sh" "$root/yard/scripts/released-steps.py" "$tmp/yard/scripts/"
cp "$root/yard/store/src/store/migrations/released.txt" "$tmp/yard/store/src/store/migrations/"
cp "$root/yard/store/src/store/migration_checks.rs" "$tmp/yard/store/src/store/"
printf '#!/bin/sh\nexit 0\n' > "$tmp/yard/scripts/merge-check.sh"
touch "$tmp/yard/store/src/store/migrations/0000_baseline.sql"
touch "$tmp/yard/store/src/store/migrations/replaced.txt"
cd "$tmp"
check() {
  output=$(CI= sh yard/scripts/repo-checks.sh merge-check)
  case "$2:$output" in
    yes:*'warning: 51 migrations follow the baseline'*) ;;
    no:*warning:*) echo "unexpected warning at $1" >&2; exit 1 ;;
    no:*) ;;
    *) echo "missing warning at $1" >&2; exit 1 ;;
  esac
  echo "$1 migrations: passed"
}
check 0 no
i=1
while [ "$i" -le 51 ]; do
  name=$(printf '202601%06d_test.sql' "$i")
  touch "yard/store/src/store/migrations/$name"
  [ "$i" -ne 50 ] || check 50 no
  i=$((i + 1))
done
check 51 yes
