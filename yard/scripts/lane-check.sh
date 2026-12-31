#!/usr/bin/env bash
# Tracked replacement for yard's local check. Run from the repository root,
# including when its contents are passed to bash -c from origin/main.
set -uo pipefail
root="$PWD"
dry=0
if [ "${1:-}" = --dry-run ]; then dry=1; shift; fi

paths=() deleted=0
base="$(git merge-base HEAD "${CHECK_BASE:-origin/main}" 2>/dev/null || :)"
if [ "$#" -gt 0 ]; then
  paths=("$@")
else
  if [ -z "$base" ]; then
    echo 'local-check: cannot find diff base' >&2
    exit 1
  fi
  while IFS= read -r -d '' path; do paths+=("$path"); done < <(
    git diff --name-only -z --no-renames "$base"; git ls-files --others --exclude-standard -z
  )
  if [ -n "$(git diff --name-only --diff-filter=DR "$base")" ]; then deleted=1; fi
fi
app=0 app_clippy=0 console=0 eval_tests=0 deploy=0 setup=0 clippy=$deleted macos=0
for path in ${paths[@]+"${paths[@]}"}; do
  case "$path" in app/*) app=1; app_clippy=1 ;; yard/console/fixtures/*) app_clippy=1 ;; esac
  case "$path" in yard/console/*|yard/docs/design/console-api.md|yard/docs/design/console-api/*|yard/docs/design/app.md|yard/docs/design/app/*) console=1 ;; esac
  case "$path" in yard/eval/*) eval_tests=1 ;; esac
  case "$path" in yard/deploy/setup/*) setup=1 ;; yard/deploy/*) deploy=1 ;; esac
  case "$path" in *.rs|Cargo.toml|Cargo.lock|*/Cargo.toml|*/Cargo.lock|*/migrations/*) clippy=1 ;; esac
  if [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Linux ]; then
    case "$path" in yard/*.rs)
      if { [ -f "$path" ] && grep -q target_os "$path"; } ||
         { [ -n "$base" ] && git show "$base:$path" 2>/dev/null | grep target_os >/dev/null; }; then macos=1; fi ;;
    esac
  fi
done
if [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Linux ] && [ "${CHECK_SCOPE:-}" = all ]; then macos=1; fi

failed=0
start_all=$(date +%s)
part() {
  local name="$1" dir="$2" start status
  shift 2
  if [ "$dry" = 1 ]; then
    echo "local-check: would run $name: (cd $dir && $*)"
    return 0
  fi
  start=$(date +%s)
  (cd "$root/$dir" && "$@")
  status=$?
  if [ "$status" = 0 ]; then
    echo "local-check: $name ok $(($(date +%s) - start))s"
  else
    echo "local-check: $name failed $(($(date +%s) - start))s"
    failed=1
  fi
  return 0
}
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
app_tests() {
  local out
  local -a skips=()
  out="$(bash "$root/yard/scripts/quarantine-skips.sh" app)" || return 1
  while IFS= read -r arg; do [ -n "$arg" ] && skips+=("$arg"); done <<<"$out"
  cargo test --locked --no-fail-fast -- ${skips[@]+"${skips[@]}"}
}
app_env=()
if [ -n "${CARGO_TARGET_DIR:-}" ]; then app_env=(env "CARGO_TARGET_DIR=${CARGO_TARGET_DIR%/}/app"); fi
part repo-checks . sh yard/scripts/repo-checks.sh leak-scan deploy briefs fixtures hermetic
part quarantine . bash yard/scripts/quarantine-check.sh
part app-fmt app cargo fmt --check
if [ "$app_clippy" = 1 ]; then part app-clippy app ${app_env[@]+"${app_env[@]}"} cargo clippy --locked --all-targets -- -D warnings; fi
if [ "$app" = 1 ] && [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Darwin ]; then
  part app-ios app ${app_env[@]+"${app_env[@]}"} cargo check --locked --target aarch64-apple-ios
  # Functions cannot be run through env; set the target inside a subshell instead.
  app_tests_env() { if [ -n "${CARGO_TARGET_DIR:-}" ]; then export CARGO_TARGET_DIR="${CARGO_TARGET_DIR%/}/app"; fi; app_tests; }
  part app-tests app app_tests_env
fi
part fmt yard cargo fmt --check
if [ "$console" = 1 ]; then part console yard bash console/check.sh; fi
if [ "$eval_tests" = 1 ]; then part eval yard python3 eval/run_tests.py; fi
if [ "$deploy" = 1 ] && [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Linux ]; then part deploy yard python3 -m unittest discover -s deploy; fi
if [ "$setup" = 1 ] && [ "${LOCAL_CHECK_OS:-$(uname -s)}" = Linux ]; then part deploy-setup yard python3 -m unittest discover -s deploy/setup; fi
if [ "$clippy" = 1 ]; then part clippy yard cargo clippy --all-targets -- -D warnings; else echo 'local-check: clippy skipped'; fi
if [ "$macos" = 1 ]; then part clippy-macos yard clippy_macos; fi
if [ "$dry" = 0 ]; then
  if [ "$failed" = 0 ]; then result=ok; else result=failed; fi
  echo "local-check: total $result $(($(date +%s) - start_all))s"
fi
exit "$failed"
