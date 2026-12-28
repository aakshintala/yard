#!/usr/bin/env bash
# Yard's own repo's local check (ci-throughput.md section 4): what CI would
# catch, scoped to the change, run from the repo root as
#   check = "bash yard/scripts/local-check.sh"
#
# Always, in this order:
#   - the scans that take seconds: repo-checks.sh (merge-check, leak scan,
#     deploy, briefs, fixtures, hermetic), the
#     quarantine bring-back check (quarantine-check.sh), the
#     console's fixture contract when its paths changed, and cargo fmt;
#   - clippy on every target; on Linux, macOS clippy when a changed yard Rust
#     file contains target_os before or after the change, or CHECK_SCOPE=all;
#   - the build of every test target of yard's crates, then quarantine-skips.sh
#     --check-listed over libtest's list of them, so an entry in
#     scripts/quarantine/yard/ that names no test fails here as in CI (t-1252).
# Then what check-select.sh chooses from the paths changed since the base:
# the tests of the modules touched (or every test, for a path it cannot map),
# the build-script tests, the console check, the eval and deploy Python tests, and
# the app's check (on a Mac with the iOS target's cargo check too) or its live tests,
# each followed by the same --check-listed guard over the app's tests. Tests in
# scripts/quarantine/<workspace>/ are skipped.
#
# Every part runs even when one before it failed, so one run names every
# failure, except that no test runs when the test targets did not build. Each
# part ends with a line
#   local-check: <part> ok|failed <secs>s
# and the run with
#   local-check: total ok|failed <secs>s
# which eval/check_measures.py reads for the check's time and its parts
# (section 7, measure 6). It exits 1 when any part failed.
#
# --dry-run prints each part's command and runs none of them, after printing
# check-select.sh's choice. Paths after the options are handed to
# check-select.sh in place of the diff. CHECK_BASE (default origin/main) and CHECK_SCOPE
# are check-select.sh's.
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1
root="$PWD"

dry=0
if [ "${1:-}" = --dry-run ]; then
  dry=1
  shift
fi

select_out="$(bash yard/scripts/check-select.sh "$@")" || {
  echo "local-check: check-select.sh failed" >&2
  exit 1
}
printf '%s\n' "$select_out" | sed -e 's/^base /local-check: base /' -e t -e 's/^/local-check: chose /'

base=""
all=0
lib=()
# Module filters of the `suite` program; lane_uid is a program of its own.
tests=()
suite=0 lane_uid=0
harness=0
build_script=0
app=0
app_live=0
console=0
eval_tests=0
deploy_tests=0
while IFS= read -r line; do
  case "$line" in
    "base "*) base="${line#base }" ;;
    all) all=1 ;;
    "lib "*) lib+=("${line#lib }") ;;
    "test suite") suite=1 ;;
    "test lane_uid") lane_uid=1 ;;
    "test "*) tests+=("${line#test }::") ;;
    harness) harness=1 ;;
    build-script) build_script=1 ;;
    app) app=1 ;;
    app-live) app_live=1 ;;
    console) console=1 ;;
    eval) eval_tests=1 ;;
    deploy) deploy_tests=1 ;;
    "") ;;
    *) echo "local-check: check-select.sh printed an unknown line: $line" >&2; exit 1 ;;
  esac
done <<<"$select_out"
if [ "$build_script" = 1 ]; then
  tests+=(build_script:: build_version::)
fi

skips=() app_skips=()
# Each list is read into a variable first: a process substitution would hide
# the script's failure (an entry outside a workspace folder) behind an empty
# list, and every quarantined test would run.
yard_skips_out="$(bash yard/scripts/quarantine-skips.sh yard)" || exit 1
app_skips_out="$(bash yard/scripts/quarantine-skips.sh app)" || exit 1
while IFS= read -r arg; do [ -n "$arg" ] && skips+=("$arg"); done <<<"$yard_skips_out"
while IFS= read -r arg; do [ -n "$arg" ] && app_skips+=("$arg"); done <<<"$app_skips_out"

# The app is its own workspace, on its own toolchain. Its separate target
# stays inside the slot's target so the shared-tree guard also cleans it.
app_env=()
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  app_env=(env "CARGO_TARGET_DIR=${CARGO_TARGET_DIR%/}/app")
fi

failed=0
start_all=$(date +%s)

# part <name> <dir> <command>...: runs the command in <dir> under the repo
# root and prints its line.
part() {
  local name="$1" dir="$2" start status
  shift 2
  if [ "$dry" = 1 ]; then
    echo "local-check: would run $name: (cd $dir && $*)"
    return 0
  fi
  echo "local-check: $name: $*"
  start=$(date +%s)
  (cd "$root/$dir" && "$@")
  status=$?
  if [ "$status" = 0 ]; then
    echo "local-check: $name ok $(($(date +%s) - start))s"
  else
    echo "local-check: $name failed $(($(date +%s) - start))s"
    failed=$((failed + 1))
  fi
  return "$status"
}

# check_listed <workspace> <cargo test command>...: the command lists the
# workspace's compiled tests (libtest's `--list --format terse`) into a scratch
# file, and quarantine-skips.sh --check-listed fails naming each entry of
# scripts/quarantine/<workspace>/ that is no test there, as CI's step does
# over nextest's list (t-983, t-1252).
check_listed() {
  local ws="$1" list status
  shift
  list="$(mktemp)" || return 1
  "$@" -- --list --format terse >"$list" &&
    bash "$root/yard/scripts/quarantine-skips.sh" "$ws" --check-listed "$list"
  status=$?
  rm -f "$list"
  return "$status"
}

# Select cross-clippy from the same changed paths and base as check-select.
# Explicit paths support dry runs; a missing git base simply has no old file.
macos=0
if [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Linux ]; then
  if [ "${CHECK_SCOPE:-}" = all ]; then
    macos=1
  else
    paths=()
    if [ "$#" -gt 0 ]; then
      paths=("$@")
      scan_base="$(git merge-base HEAD "${CHECK_BASE:-origin/main}" 2>/dev/null || :)"
    else
      scan_base="$base"
      while IFS= read -r -d '' path; do paths+=("$path"); done \
        < <(git diff --name-only -z --no-renames "$base"; git ls-files -z --others --exclude-standard)
    fi
    for path in ${paths[@]+"${paths[@]}"}; do
      case "$path" in
        yard/*.rs)
          if { [ -f "$path" ] && grep -q 'target_os' "$path"; } ||
             { [ -n "$scan_base" ] && git show "$scan_base:$path" 2>/dev/null | grep 'target_os' >/dev/null; }; then
            macos=1
            break
          fi ;;
      esac
    done
  fi
fi

# Install in yard/ so rustup uses the workspace's pinned toolchain. A missing
# target is a skipped part, not a failed check; clippy failures still fail it.
clippy_macos() {
  local why
  if ! rustup target list --installed | grep -qx aarch64-apple-darwin; then
    if ! why="$(rustup target add aarch64-apple-darwin 2>&1)"; then
      echo "local-check: clippy-macos not run: $why"
      return 0
    fi
  fi
  CC_aarch64_apple_darwin="$root/yard/scripts/macos-clippy-cc.sh" \
  AR_aarch64_apple_darwin="$root/yard/scripts/macos-clippy-cc.sh" \
    cargo clippy --all-targets --target aarch64-apple-darwin -- -D warnings
}

part repo-checks . sh yard/scripts/repo-checks.sh
part quarantine yard bash scripts/quarantine-check.sh
part contract yard bash console/contract.sh --if-changed "${CHECK_BASE:-origin/main}"
part fmt yard cargo fmt --check
part clippy yard cargo clippy --all-targets -- -D warnings
if [ "$macos" = 1 ]; then
  part clippy-macos yard clippy_macos
fi
if part build yard cargo test --all-targets --no-run; then
  part yard-check-listed yard check_listed yard cargo test --all-targets
  if [ "$all" = 1 ]; then
    part tests yard cargo test --all-targets --no-fail-fast -- ${skips[@]+"${skips[@]}"}
  else
    if [ "${#lib[@]}" -gt 0 ]; then
      part lib-tests yard cargo test --lib --no-fail-fast -- "${lib[@]}" ${skips[@]+"${skips[@]}"}
    fi
    if [ "$suite" = 1 ]; then
      part suite-tests yard cargo test --no-fail-fast --test suite -- ${skips[@]+"${skips[@]}"}
    elif [ "${#tests[@]}" -gt 0 ]; then
      part suite-tests yard cargo test --no-fail-fast --test suite -- "${tests[@]}" ${skips[@]+"${skips[@]}"}
    fi
    if [ "$lane_uid" = 1 ]; then
      part lane-uid-tests yard cargo test --no-fail-fast --test lane_uid -- ${skips[@]+"${skips[@]}"}
    fi
    if [ "$harness" = 1 ]; then
      part harness yard cargo test -p harness --no-fail-fast -- ${skips[@]+"${skips[@]}"}
    fi
  fi
fi
if [ "$console" = 1 ]; then
  part console yard bash console/check.sh
fi
if [ "$eval_tests" = 1 ]; then
  part eval yard python3 -m unittest discover -s eval
fi
if [ "$deploy_tests" = 1 ]; then
  part deploy yard python3 -m unittest discover -s deploy
  part deploy-setup yard python3 -m unittest discover -s deploy/setup
fi
if [ "$app" = 1 ]; then
  part app-fmt app cargo fmt --check
  part app-clippy app ${app_env[@]+"${app_env[@]}"} cargo clippy --locked --all-targets -- -D warnings
  # On a Mac, the iOS target compiles too: the repo's host check (repos.md,
  # `host_checks`) skips a ticket built on its host because this check
  # already ran there, so this part is what makes that true (t-917).
  if [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Darwin ]; then
    part app-ios app ${app_env[@]+"${app_env[@]}"} cargo check --locked --target aarch64-apple-ios
  fi
  part app-tests app ${app_env[@]+"${app_env[@]}"} cargo test --locked --no-fail-fast -- ${app_skips[@]+"${app_skips[@]}"}
elif [ "$app_live" = 1 ]; then
  part app-live app ${app_env[@]+"${app_env[@]}"} cargo test --locked --no-fail-fast live_tests -- ${app_skips[@]+"${app_skips[@]}"}
fi
if [ "$app" = 1 ] || [ "$app_live" = 1 ]; then
  part app-check-listed app check_listed app ${app_env[@]+"${app_env[@]}"} cargo test --locked
fi

[ "$dry" = 1 ] && exit 0
total=$(($(date +%s) - start_all))
if [ "$failed" = 0 ]; then
  echo "local-check: total ok ${total}s${base:+ base $base}"
  exit 0
fi
echo "local-check: total failed ${total}s, $failed part(s) failed${base:+ base $base}"
exit 1
