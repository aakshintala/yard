#!/usr/bin/env bash
# Chooses what the local check runs beyond its fixed parts, from the paths the
# change touches (ci-throughput.md section 4). Yard knows nothing of cargo
# (repos.md section 3), so the choice lives here, in the repo.
#
#   bash yard/scripts/check-select.sh             the paths changed since the base
#   bash yard/scripts/check-select.sh <path>...   these paths, relative to the repo root
#
# The base is `git merge-base HEAD $CHECK_BASE` (default origin/main): the
# commit the change was diffed against, which the check's receipt is keyed by.
# The changed paths are those differing between the base and the working tree,
# committed or not, and untracked files git does not ignore.
#
# It prints one line per choice, sorted and unique:
#   all                  every test of yard's crates (yard and harness)
#   lib <module>::       yard's lib tests under that top-level module
#                        (every change under yard/src or yard/store/src/store also
#                        chooses `lib base_branch::`: its scan reads both trees)
#   test <name>          yard's integration tests in tests/<name>.rs or tests/<name>/main.rs:
#                        the module <name> of the `suite` program, but lane_uid,
#                        a program of its own, and suite, the whole program
#   harness              the harness crate's tests
#   build-script         the tests that include build.rs
#   app                  the app's fmt, clippy and tests (its own workspace)
#   app-live             the app's live tests against yardd (src/live_tests.rs)
#   console              yard/console/check.sh
#   eval                 the eval unit tests
#   deploy               the deploy and setup Python tests
# A script yard/scripts/<name>.sh maps to its test tests/<name>_script.rs, with
# `-` read as `_`; local-check.sh is tested with this script.
# A path it cannot map prints `all`. With CHECK_SCOPE=all it prints `all`
# whatever changed. No changed path prints nothing: the check's fixed parts
# still run. A line `base <sha>` comes first when the base was read from git.
set -euo pipefail
cd "$(dirname "$0")/../.." || exit 1

out=()
choose() { out+=("$1"); }

# One path, relative to the repo root.
map() {
  case "$1" in
    yard/docs/design/console-api.md | yard/docs/design/app.md | yard/docs/design/console-api/* | yard/docs/design/app/*) choose console ;;
    yard/docs/*) ;;
    */*.md) case "$1" in yard/*/*) map_yard "$1" ;; esac ;;
    *.md) ;;
    yard/*) map_yard "$1" ;;
    app/* | .github/workflows/app.yml) choose app ;;
    *) choose all ;;
  esac
}

map_yard() {
  local path="$1" rest mod name
  case "$path" in
    yard/build.rs | yard/src/testing/build_env_allow.rs | yard/tests/build_script.rs | yard/tests/build_version.rs)
      choose build-script ;;
  esac
  case "$path" in
    yard/src/service/* | yard/src/types.rs | yard/src/types/* | yard/values/src/values/ids.rs)
      choose app-live ;;
  esac
  case "$path" in
    yard/build.rs)
      ;;
    yard/src/lib.rs | yard/src/main.rs | yard/src/bin/* | yard/src/testing.rs | yard/src/testing/* | yard/src/test_wait.rs)
      choose all ;;
    yard/src/*)
      # base_branch's literal-"main" scan reads every file under src (t-1590),
      # so any source change runs it beside its own module's tests.
      choose "lib base_branch::"
      rest="${path#yard/src/}"
      mod="${rest%%/*}"
      mod="${mod%.rs}"
      # A top-level module that is not there, or has no tests of its own,
      # may be tested from elsewhere: the filter would run none of them.
      if [ ! -e "yard/src/$mod.rs" ] && [ ! -d "yard/src/$mod" ]; then
        choose all
        return
      fi
      if ! grep -rqs 'cfg(test)' "yard/src/$mod.rs" "yard/src/$mod" && [ ! -f "yard/tests/$mod.rs" ]; then
        choose all
        return
      fi
      choose "lib ${mod}::"
      [ -f "yard/tests/$mod.rs" ] && choose "test $mod"
      case "$path" in
        yard/src/service/*) choose "test console_contract" ;;
      esac ;;
    yard/tests/*)
      rest="${path#yard/tests/}"
      name="${rest%%/*}"
      name="${name%.rs}"
      if [ -f "yard/tests/$name.rs" ] || [ -f "yard/tests/$name/main.rs" ]; then
        choose "test $name"
      else
        choose all
      fi ;;
    yard/store/src/store/*)
      # Default workspace members include yard-store. Keep its test prefix
      # and the application-owned integration tests in the library selection.
      # The literal-main scan reads this tree as well as yard/src.
      choose "lib base_branch::"
      choose "lib store::"
      choose "lib store_integration::" ;;
    yard/harness/*)
      choose harness ;;
    yard/console/*)
      choose console
      choose "lib service::"
      choose "test console_contract" ;;
    yard/eval/*)
      choose eval ;;
    yard/deploy/*)
      choose deploy ;;
    yard/scripts/local-check.sh)
      choose "test check_select_script" ;;
    yard/scripts/*.sh)
      name="$(basename "$path" .sh)"
      name="${name//-/_}_script"
      if [ -f "yard/tests/$name.rs" ]; then
        choose "test $name"
      else
        choose all
      fi ;;
    yard/scripts/quarantine/*)
      ;;
    *) choose all ;;
  esac
}

paths=()
if [ "$#" -gt 0 ]; then
  paths=("$@")
else
  base="$(git merge-base HEAD "${CHECK_BASE:-origin/main}")"
  echo "base $base"
  while IFS= read -r -d '' p; do paths+=("$p"); done \
    < <(git diff --name-only -z --no-renames "$base"; git ls-files -z --others --exclude-standard)
fi

if [ "${CHECK_SCOPE:-}" = all ]; then
  echo all
  exit 0
fi
for p in ${paths[@]+"${paths[@]}"}; do
  map "$p"
done
[ "${#out[@]}" -gt 0 ] && printf '%s\n' "${out[@]}" | LC_ALL=C sort -u
exit 0
