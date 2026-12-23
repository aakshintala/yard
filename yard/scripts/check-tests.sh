#!/usr/bin/env bash
# Yard's own `check_tests`: runs again the failed tests named in its
# arguments, from the repo root, as the local check's rerun and base run do.
#   - a name with no space is a libtest name: `cargo test -- --exact <names>`
#     in yard/, and then in app/, when it exists, for each name yard/'s run
#     printed no `test <name> ... ` line for (a name of one workspace matches
#     nothing in the other, which exits 0 having run no test; t-864). A yard
#     test is rerun without building app/, whose build may fail for another
#     reason. A name neither workspace runs prints no line: the job runner
#     reads a test as passed only by a line naming it;
#   - a name with a space is the console's (`app.test.js: FAIL <name>` or
#     `FAIL headless Chrome:`, or `INFRA headless Chrome:` when Chrome never
#     started): console/check.sh runs again whole, since its
#     tests cannot be picked one by one;
#   - `scan:<name>` is a failed scan: `scan:contract` runs console/contract.sh
#     whole, any other name scripts/repo-checks.sh for that check, so the base
#     run says whether main fails it too.
# Its output keeps each runner's FAIL lines, so the repo's
# failed_test_pattern list reads it as it reads the check.
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1

libtest=()
console=0
contract=0
scans=()
for name in "$@"; do
  case "$name" in
    scan:contract) contract=1 ;;
    scan:*) scans+=("${name#scan:}") ;;
    *" "*) console=1 ;;
    *) libtest+=("$name") ;;
  esac
done

status=0
if [ "${#libtest[@]}" -gt 0 ]; then
  out="$(mktemp)"
  (cd yard && cargo test -- --exact "${libtest[@]}") 2>&1 | tee "$out"
  status="${PIPESTATUS[0]}"
  rest=()
  for name in "${libtest[@]}"; do
    grep -qF "test $name ... " "$out" || rest+=("$name")
  done
  rm -f "$out"
  if [ "${#rest[@]}" -gt 0 ] && [ -d app ]; then
    (cd app && cargo test -- --exact "${rest[@]}") || status=$?
  fi
fi
if [ "$console" = 1 ]; then
  bash yard/console/check.sh || status=$?
fi
if [ "$contract" = 1 ]; then
  bash yard/console/contract.sh || status=$?
fi
if [ "${#scans[@]}" -gt 0 ]; then
  sh yard/scripts/repo-checks.sh "${scans[@]}" || status=$?
fi
exit "$status"
