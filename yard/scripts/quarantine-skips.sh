#!/usr/bin/env bash
# Prints libtest's skip arguments for every test quarantined in
# scripts/quarantine/ (one file per test, named by its full libtest name; the
# directory's README holds the rule), one argument per line (`--skip`, then
# the name), read into an array:
#   skips=(); while IFS= read -r arg; do skips+=("$arg"); done < <(bash scripts/quarantine-skips.sh)
#   cargo test -- "${skips[@]}"
# A skip matches by substring, so a full name skips that test and any test
# whose name contains it.
#
# With --nextest it prints one cargo-nextest filterset instead, which runs
# every test but the quarantined ones, matched by their full name:
#   cargo nextest run -E "$(bash scripts/quarantine-skips.sh --nextest)"
set -euo pipefail
dir="$(dirname "$0")/quarantine"
names=()
for path in "$dir"/*; do
  name="$(basename "$path")"
  [ -f "$path" ] && [ "$name" != README ] && names+=("$name")
done
if [ "${1:-}" = --nextest ]; then
  e=""
  for name in ${names[@]+"${names[@]}"}; do
    e="$e${e:+ | }test(=$name)"
  done
  if [ -z "$e" ]; then echo 'all()'; else echo "not ($e)"; fi
  exit 0
fi
for name in ${names[@]+"${names[@]}"}; do
  printf -- '--skip\n%s\n' "$name"
done
