#!/usr/bin/env bash
# Prints libtest's skip arguments for every test in quarantine.txt, one
# argument per line (`--skip`, then the name), read into an array:
#   skips=(); while IFS= read -r arg; do skips+=("$arg"); done < <(bash scripts/quarantine-skips.sh)
#   cargo test -- "${skips[@]}"
# A skip matches by substring, so a full name skips that test and any test
# whose name contains it.
set -euo pipefail
list="$(dirname "$0")/quarantine.txt"
grep -vE '^[[:space:]]*(#|$)' "$list" | while read -r name _; do
  printf -- '--skip\n%s\n' "$name"
done
