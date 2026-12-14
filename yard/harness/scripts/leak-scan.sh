#!/usr/bin/env bash
# Scan recorded streams for leaked recording-user identity or setup text.
# Copied from aakshintala/delegate scripts/leak-scan.sh at commit
# d49f502d038d0eb01c0abac6388e2f7387591f8e.
#
#   scripts/leak-scan.sh [PATH...]   (default: tests/streams)
#
# Patterns: the user's home directory (/Users/$USER, /home/$USER; a bare
# $USER is too common a word, e.g. "runner" in CI), plus fixed markers for hook output and
# global-instruction text. The owner's git name and email are public in
# every commit, so they are not patterns.
#
# Prints "<file>: <pattern-name>" per hit — never the matched text, so
# the output itself cannot leak — and exits 1 when any hit is found,
# 0 when clean, 2 on usage or read errors. There is no allowlist: a fixture
# that quotes a pattern stays uncommitted.
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
if [ $# -eq 0 ]; then
  targets=("$here/../tests/streams")
else
  targets=("$@")
fi
for t in "${targets[@]}"; do
  [ -e "$t" ] || { echo "leak-scan: no such path: $t" >&2; exit 2; }
done

# The scan is `leak_scan` in scripts/repo-checks.sh (its header has the
# patterns), which also runs it over its once-listed files. Run alone, this
# lists the targets once, with one find.
list=$(mktemp)
trap 'rm -f "$list"' EXIT
find "${targets[@]}" -type f >"$list" || { echo "leak-scan: find failed" >&2; exit 2; }
REPO_CHECKS_LIB=1
. "$here/../../scripts/repo-checks.sh"
leak_scan "$list"
