#!/usr/bin/env bash
# Sets up an empty machine to run Fiber's check: system packages, shellcheck
# and cargo-nextest at pinned versions, the lane user (no admin rights), its
# rustup, its clone of the repo and its toolchain, and the older Fiber binary,
# installed root-owned where lane cannot change it.
#
# Run as root, with the repo's public address and the older Fiber commit:
#   setup-check-machine.sh <repo-url> <fiber-commit-sha>
# The script holds no secret. Each step first checks whether it is already
# done; it prints "<step> exit <code>" (with "(already done)" when it skipped),
# and the run stops at the first step that fails. Running it again is safe.
# See yard/deploy/INSTALL.md ("Check machine") and yard/docs/design/machines.md.
set -euo pipefail
umask 022

die() {
  echo "setup-check-machine: $*" >&2
  exit 1
}

if [ $# -ne 2 ]; then
  echo "usage: setup-check-machine.sh <repo-url> <fiber-commit-sha>" >&2
  exit 64
fi
REPO_URL=$1
FIBER_COMMIT=$2
case $FIBER_COMMIT in
  *[!0-9a-f]*|'') die "fiber commit must be a full lowercase sha" ;;
esac
[ "${#FIBER_COMMIT}" -eq 40 ] || die "fiber commit must be a full 40-digit sha"
if [ "$EUID" -ne 0 ] && [ -z "${YARD_CHECK_SKIP_ROOT_CHECK:-}" ]; then
  die "run as root"
fi

# Pinned downloads. The shellcheck and nextest sha256 values were taken from
# the archives on 2026-12-28; those publishers ship no checksum file. The
# rustup value is the publisher's own rustup-init.sha256 for version 1.29.4.
SHELLCHECK_URL=${YARD_CHECK_SHELLCHECK_URL:-https://github.com/koalaman/shellcheck/releases/download/v0.11.0/shellcheck-v0.11.0.linux.x86_64.tar.xz}
SHELLCHECK_SHA256=${YARD_CHECK_SHELLCHECK_SHA256:-8c3be12b05d5c177a04c29e3c78ce89ac86f1595681cab149b65b97c4e227198}
NEXTEST_URL=${YARD_CHECK_NEXTEST_URL:-https://get.nexte.st/0.9.152/linux}
NEXTEST_SHA256=${YARD_CHECK_NEXTEST_SHA256:-d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a}
RUSTUP_URL=${YARD_CHECK_RUSTUP_URL:-https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-unknown-linux-gnu/rustup-init}
RUSTUP_SHA256=${YARD_CHECK_RUSTUP_SHA256:-dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13}

APT_PACKAGES=(build-essential pkg-config libssl-dev cmake clang mold git curl xz-utils jq bc procps util-linux uuid-runtime zsh fish gdb bubblewrap python3)

# YARD_CHECK_PREFIX moves every absolute path below under a directory; the
# tests use it. Empty on a real machine.
PREFIX=${YARD_CHECK_PREFIX:-}
LOCAL_BIN=$PREFIX/usr/local/bin
OPT=$PREFIX/opt/yard-check
LANE_HOME=$PREFIX/home/lane
CHECKOUT=$LANE_HOME/checkout
FIBER_TREE=$LANE_HOME/fiber-build
FIBER_TARGET=$LANE_HOME/fiber-target

WORK=$(mktemp -d)
chmod 755 "$WORK"
trap 'rm -rf -- "$WORK"' EXIT

# Runs a command as lane, with lane's home and rustup on the path.
as_lane() {
  runuser -u lane -- env HOME="$LANE_HOME" PATH="$LANE_HOME/.cargo/bin:$PATH" "$@"
}

verify_sha256() {  # <expected> <file>
  if ! printf '%s  %s\n' "$1" "$2" | sha256sum -c --status -; then
    echo "sha256 mismatch: $2" >&2
    return 1
  fi
}

toolchain_channel() {
  if [ -f "$CHECKOUT/rust-toolchain.toml" ]; then
    sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' "$CHECKOUT/rust-toolchain.toml" | head -n 1
  elif [ -f "$CHECKOUT/rust-toolchain" ]; then
    head -n 1 "$CHECKOUT/rust-toolchain" | tr -d '[:space:]'
  fi
}

fetch_key() {
  sha256sum "$CHECKOUT/Cargo.lock" | cut -d ' ' -f 1
}

# --- apt -------------------------------------------------------------------
packages_done() {
  local p
  for p in "${APT_PACKAGES[@]}"; do
    dpkg -s "$p" >/dev/null 2>&1 || return 1
  done
}
packages_install() {
  apt-get update
  DEBIAN_FRONTEND=noninteractive apt-get install -y "${APT_PACKAGES[@]}"
}

# --- shellcheck 0.11.0 -----------------------------------------------------
shellcheck_done() {
  "$LOCAL_BIN/shellcheck" --version 2>/dev/null | grep -qx 'version: 0.11.0'
}
shellcheck_install() {
  curl -fsSL -o "$WORK/shellcheck.tar.xz" "$SHELLCHECK_URL"
  verify_sha256 "$SHELLCHECK_SHA256" "$WORK/shellcheck.tar.xz"
  mkdir -p "$WORK/shellcheck"
  tar -xJf "$WORK/shellcheck.tar.xz" -C "$WORK/shellcheck" shellcheck-v0.11.0/shellcheck
  install -d "$LOCAL_BIN"
  install -m 755 "$WORK/shellcheck/shellcheck-v0.11.0/shellcheck" "$LOCAL_BIN/shellcheck"
}

# --- lane user (no sudo or admin group) ------------------------------------
lane_done() {
  id -u lane >/dev/null 2>&1
}
lane_install() {
  useradd --create-home --shell /bin/bash lane
}

# --- rustup, minimal, no default toolchain --------------------------------
rustup_done() {
  [ -x "$LANE_HOME/.cargo/bin/rustup" ]
}
rustup_install() {
  curl -fsSL -o "$WORK/rustup-init" "$RUSTUP_URL"
  verify_sha256 "$RUSTUP_SHA256" "$WORK/rustup-init"
  chmod 755 "$WORK/rustup-init"
  as_lane "$WORK/rustup-init" -y --profile minimal --default-toolchain none --no-modify-path
}

# --- cargo-nextest 0.9.152 -------------------------------------------------
nextest_done() {
  "$LANE_HOME/.cargo/bin/cargo-nextest" --version 2>/dev/null | grep -q '^cargo-nextest 0\.9\.152'
}
nextest_install() {
  curl -fsSL -o "$WORK/nextest.tar.gz" "$NEXTEST_URL"
  verify_sha256 "$NEXTEST_SHA256" "$WORK/nextest.tar.gz"
  mkdir -p "$WORK/nextest"
  tar -xzf "$WORK/nextest.tar.gz" -C "$WORK/nextest" cargo-nextest
  as_lane mkdir -p "$LANE_HOME/.cargo/bin"
  as_lane install -m 755 "$WORK/nextest/cargo-nextest" "$LANE_HOME/.cargo/bin/cargo-nextest"
}

# --- the repo's clone, as lane ---------------------------------------------
clone_done() {
  [ -d "$CHECKOUT/.git" ]
}
clone_install() {
  as_lane git clone --quiet -- "$REPO_URL" "$CHECKOUT"
}

# --- the toolchain named by the repo's own file ----------------------------
toolchain_done() {
  local channel
  channel=$(toolchain_channel)
  [ -n "$channel" ] && as_lane rustup toolchain list 2>/dev/null | grep -Fq -- "$channel-"
}
toolchain_install() {
  local channel
  channel=$(toolchain_channel)
  [ -n "$channel" ] || { echo "no rust-toolchain file in $CHECKOUT" >&2; return 1; }
  as_lane rustup toolchain install "$channel"
}

# --- dependencies, once per Cargo.lock -------------------------------------
fetch_done() {
  [ -f "$OPT/done/fetch-$(fetch_key 2>/dev/null)" ]
}
fetch_install() {
  (cd "$CHECKOUT" && as_lane cargo fetch --locked)
  install -d "$OPT/done"
  : > "$OPT/done/fetch-$(fetch_key)"
}

# --- the older Fiber binary, built as lane, installed root-owned -----------
fiber_done() {
  [ -x "$OPT/fiber" ] && [ "$(cat "$OPT/fiber.commit" 2>/dev/null)" = "$FIBER_COMMIT" ]
}
fiber_install() {
  # Its own target directory, so nothing of this build is left in lane's
  # build directory. The commit is recorded last: a run that fails in the
  # cleanup below is not "already done", and the next run builds again.
  as_lane git -C "$CHECKOUT" worktree remove --force "$FIBER_TREE" 2>/dev/null || true
  as_lane rm -rf -- "$FIBER_TREE" "$FIBER_TARGET"
  as_lane git -C "$CHECKOUT" worktree prune
  as_lane git -C "$CHECKOUT" worktree add --detach "$FIBER_TREE" "$FIBER_COMMIT"
  (cd "$FIBER_TREE" && as_lane env CARGO_TARGET_DIR="$FIBER_TARGET" FIBER_COMMIT="$FIBER_COMMIT" \
    cargo build -p main --bin fiber)
  install -d -m 755 "$OPT"
  install -m 755 "$FIBER_TARGET/debug/fiber" "$OPT/fiber.new"
  mv -f "$OPT/fiber.new" "$OPT/fiber"
  as_lane git -C "$CHECKOUT" worktree remove --force "$FIBER_TREE"
  as_lane git -C "$CHECKOUT" worktree prune
  as_lane rm -rf -- "$FIBER_TARGET"
  printf '%s\n' "$FIBER_COMMIT" > "$OPT/fiber.commit"
}

# Runs one step. A step whose check passes is skipped; otherwise its install
# runs in a subshell with errexit, and a failure stops the whole run.
step() {
  local name=$1 done_fn=$2 install_fn=$3 rc=0
  if "$done_fn"; then
    printf '%s exit 0 (already done)\n' "$name"
    return 0
  fi
  set +e
  ( set -e; "$install_fn" )
  rc=$?
  set -e
  printf '%s exit %s\n' "$name" "$rc"
  if [ "$rc" -ne 0 ]; then
    echo "setup-check-machine: stopped at $name; fix it and run again" >&2
    exit "$rc"
  fi
}

step apt packages_done packages_install
step shellcheck shellcheck_done shellcheck_install
step lane-user lane_done lane_install
step rustup rustup_done rustup_install
step nextest nextest_done nextest_install
step checkout clone_done clone_install
step toolchain toolchain_done toolchain_install
step fetch fetch_done fetch_install
step fiber fiber_done fiber_install

# The version marker is printed last, only when every step has passed.
echo '# yard-check-machine 1'
