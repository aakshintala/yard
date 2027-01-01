#!/usr/bin/env bash
# Prints libtest's skip arguments for every test quarantined in one
# workspace's folder, scripts/quarantine/<workspace>/ (one file per test,
# named by its full libtest name; scripts/quarantine/README holds the rule),
# one argument per line (`--skip`, then the name), read into an array:
#   skips=(); while IFS= read -r arg; do skips+=("$arg"); done < <(bash scripts/quarantine-skips.sh yard)
#   cargo test -- "${skips[@]}"
# A skip matches by substring, so a full name skips that test and any test
# whose name contains it.
#
# With --nextest it prints one cargo-nextest filterset instead, which runs
# every test but the quarantined ones, matched by their full name:
#   cargo nextest run -E "$(bash scripts/quarantine-skips.sh yard --nextest)"
#
# With --check-listed <list.json> it checks every entry against the compiled
# test list in <list.json>, the output of `cargo nextest list --message-format
# json` (which lists the tests a filterset leaves out too), and fails naming
# each entry that is no test there: a renamed or moved test would otherwise
# run again, unquarantined, with no one told (t-983). Needs jq. <list.json>
# may instead be libtest's list, the output of `cargo test -- --list --format
# terse` (one `<name>: test` line per test), which the local check writes as
# it builds with cargo test, not nextest (t-1252).
#
# Usage: quarantine-skips.sh yard|app [--nextest | --check-listed <list.json>]
#
# The script needs bash: started by sh (dash on Ubuntu), it hands itself to
# bash before any bash-only line is read (the ticket's check runs it with sh).
if [ -z "${BASH_VERSION:-}" ]; then exec bash "$0" "$@"; fi
set -euo pipefail
ws="${1:-}"
case "$ws" in
  yard | app) ;;
  *) echo "usage: quarantine-skips.sh yard|app [--nextest | --check-listed <list.json>]" >&2; exit 2 ;;
esac
root="$(dirname "$0")/quarantine"
# A file straight in quarantine/ is an entry from before the folders (a branch
# started earlier can still add one): no workspace reads it, so refuse it.
for path in "$root"/*; do
  if [ -f "$path" ] && [ "$(basename "$path")" != README ]; then
    echo "quarantine-skips: error: scripts/quarantine/$(basename "$path") is outside a workspace folder and skips nothing; move it to scripts/quarantine/yard/ or scripts/quarantine/app/" >&2
    exit 1
  fi
done
dir="$root/$ws"
names=()
for path in "$dir"/*; do
  [ -f "$path" ] && names+=("$(basename "$path")")
done
case "${2:-}" in
  --nextest)
    e=""
    for name in ${names[@]+"${names[@]}"}; do
      e="$e${e:+ | }test(=$name)"
    done
    if [ -z "$e" ]; then echo 'all()'; else echo "not ($e)"; fi
    ;;
  --check-listed)
    list="${3:?--check-listed needs the nextest list file}"
    # An empty or missing list is the CI step's `cargo nextest list` failing to
    # compile the tests: no list at all, so no entry names no test (t-2094).
    if [ ! -s "$list" ]; then
      echo "quarantine-skips: error: no test list in $list: the tests did not build, so no entry can be checked"
      exit 1
    fi
    if [ "$(head -c 1 "$list")" = "{" ]; then
      listed="$(jq -r '."rust-suites"[].testcases | keys[]' "$list")"
    else
      listed="$(sed -n -e 's/: test$//p' -e 's/: bench$//p' "$list")"
    fi
    stale=0
    for name in ${names[@]+"${names[@]}"}; do
      if ! grep -qxF -- "$name" <<<"$listed"; then
        stale=$((stale + 1))
        echo "quarantine-skips: error: scripts/quarantine/$ws/$name names no test in the $ws workspace; rename it to the test's new full name or delete it"
      fi
    done
    if [ "$stale" != 0 ]; then
      echo "quarantine-skips: $stale $ws entry file(s) name no compiled test"
      exit 1
    fi
    echo "quarantine-skips: ${#names[@]} $ws entries, each names a compiled test"
    ;;
  "")
    for name in ${names[@]+"${names[@]}"}; do
      printf -- '--skip\n%s\n' "$name"
    done
    ;;
  *) echo "quarantine-skips: unknown option ${2}" >&2; exit 2 ;;
esac
