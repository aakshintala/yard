#!/usr/bin/env bash
# Prints libtest's skip arguments for every test in quarantine.txt, one
# argument per line (`--skip`, then the name), read into an array:
#   skips=(); while IFS= read -r arg; do skips+=("$arg"); done < <(bash scripts/quarantine-skips.sh)
#   cargo test -- "${skips[@]}"
# A skip matches by substring, so a full name skips that test and any test
# whose name contains it.
#
# With --nextest it prints one cargo-nextest filterset instead, which runs
# every test but those in quarantine.txt, matched by their full name:
#   cargo nextest run -E "$(bash scripts/quarantine-skips.sh --nextest)"
set -euo pipefail
list="$(dirname "$0")/quarantine.txt"
if [ "${1:-}" = --nextest ]; then
  { grep -vE '^[[:space:]]*(#|$)' "$list" || true; } | awk '{ e = e (e == "" ? "" : " | ") "test(=" $1 ")" }
    END { print (e == "" ? "all()" : "not (" e ")") }'
  exit 0
fi
grep -vE '^[[:space:]]*(#|$)' "$list" | while read -r name _; do
  printf -- '--skip\n%s\n' "$name"
done
