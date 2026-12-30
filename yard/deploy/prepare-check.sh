#!/usr/bin/env bash
# Prepares a check machine for one check. Run as the lane user before each
# check. It checks that the wip ref on the origin is the sha asked for, then
# ends lane's other processes, empties lane's home and temp directory except
# what keeps builds fast (rustup, the build directory, cargo's downloads and
# tools), makes the checkout afresh at that commit, points
# refs/remotes/origin/main at the base, cleans the repo's own packages from
# the build directory (dependencies stay), and makes room for the check.
# Safe to run again.
#
#   prepare-check.sh <repo-url> <wip-ref> <sha> <base-sha> <need-free-gb>
#
# <wip-ref> is refs/yard/wip/<name> on the origin. When the disk is still
# short after the cleanup, the script exits 75. The Fiber binary lives outside
# the home (root-owned, see setup-check-machine.sh) and is never touched here.
set -euo pipefail
umask 022

die() {
  echo "prepare-check: $*" >&2
  exit 1
}

if [ $# -ne 5 ]; then
  die "usage: prepare-check.sh <repo-url> <wip-ref> <sha> <base-sha> <need-free-gb>"
fi
REPO_URL=$1
WIP_REF=$2
SHA=$3
BASE_SHA=$4
NEED_GB=$5

case $WIP_REF in
  refs/yard/wip/?*) ;;
  *) die "wip ref must be refs/yard/wip/<name>" ;;
esac
is_sha() {
  case $1 in
    *[!0-9a-f]*|'') return 1 ;;
  esac
  [ "${#1}" -eq 40 ]
}
is_sha "$SHA" || die "sha must be 40 lowercase hex digits"
is_sha "$BASE_SHA" || die "base sha must be 40 lowercase hex digits"
case $NEED_GB in
  ''|*[!0-9.]*|*.*.*) die "need-free-gb must be a number of GB" ;;
esac

# YARD_CHECK_ALLOW_ANY_USER lets the tests run as the test user; it is not
# for a real machine, where only lane runs this.
if [ "$(id -un)" != lane ] && [ -z "${YARD_CHECK_ALLOW_ANY_USER:-}" ]; then
  die "run as the lane user"
fi
HOME_DIR=${HOME:-}
case $HOME_DIR in
  ''|/|/root|/home|/tmp) die "refusing to clean HOME='$HOME_DIR'" ;;
esac
[ -d "$HOME_DIR" ] && [ -O "$HOME_DIR" ] || die "HOME is not a directory owned by this user"
CHECKOUT=$HOME_DIR/checkout
BUILD_DIR=$HOME_DIR/build
export CARGO_TARGET_DIR=$BUILD_DIR
# rustup is installed with --no-modify-path; non-login callers need this too.
export PATH="$HOME_DIR/.cargo/bin:$PATH"

# Free space in whole bytes, so the comparison is exact.
free_bytes() {
  "${YARD_CHECK_DF:-df}" -P -B1 "$HOME_DIR" | awk 'NR == 2 { print $4 }'
}

# The amount asked for, in whole bytes, from its decimal text (no float rounding).
int=${NEED_GB%%.*}
frac=
case $NEED_GB in
  *.*) frac=${NEED_GB#*.} ;;
esac
frac=${frac}000000000
NEED_BYTES=$(( 10#${int:-0} * 1000000000 + 10#${frac:0:9} ))

free_gb() {
  awk -v b="$(free_bytes)" 'BEGIN { printf "%.2f", b / 1000000000 }'
}

has_room() {
  [ "$(free_bytes)" -ge "$NEED_BYTES" ]
}

# Refuses before anything is removed: the wip ref must be the sha asked for.
# The global and system git config are ignored: a leftover from an earlier
# check (a URL rewrite, say) must not change what this query asks.
check_origin() {
  local got
  got=$(env GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git ls-remote "$REPO_URL" "$WIP_REF" \
    | awk -v ref="$WIP_REF" '$2 == ref { print $1 }')
  [ -n "$got" ] || die "$WIP_REF is not on the origin"
  [ "$got" = "$SHA" ] || die "$WIP_REF is at $got, not $SHA; refusing"
}

# Ends every lane process except this script and its ancestors.
end_lane_processes() {
  [ "$(id -un)" = lane ] || return 0
  local keep=" $$ " pid=$$ parent p victims=()
  while parent=$(ps -o ppid= -p "$pid" 2>/dev/null | tr -d ' ') && [ -n "$parent" ] && [ "$parent" -gt 1 ]; do
    keep+="$parent "
    pid=$parent
  done
  for p in $(pgrep -u lane || true); do
    case $keep in
      *" $p "*) ;;
      *) victims+=("$p") ;;
    esac
  done
  [ "${#victims[@]}" -gt 0 ] || return 0
  echo "ending ${#victims[@]} lane process(es)"
  kill -TERM "${victims[@]}" 2>/dev/null || true
  sleep 2
  for p in "${victims[@]}"; do
    if kill -0 "$p" 2>/dev/null; then
      kill -KILL "$p" 2>/dev/null || true
    fi
  done
}

# Empties the home except rustup, the build directory, and cargo's bin,
# registry and git caches. Removes everything else, including .gitconfig,
# .cargo/config.toml, caches, tmp and the old checkout.
empty_home() {
  local entry name kid
  shopt -s dotglob nullglob
  for entry in "$HOME_DIR"/*; do
    name=${entry##*/}
    case $name in
      .rustup|build) ;;
      .cargo)
        if [ -d "$entry" ] && [ ! -L "$entry" ]; then
          for kid in "$entry"/*; do
            case ${kid##*/} in
              bin|registry|git) ;;
              *) rm -rf -- "$kid" ;;
            esac
          done
        else
          rm -rf -- "$entry"
        fi
        ;;
      *) rm -rf -- "$entry" ;;
    esac
  done
  shopt -u dotglob nullglob
  echo "emptied home except rustup, build, and cargo's bin and downloads"
}

# Empties the temp directory of this run, and on a real machine the lane-owned
# entries in /tmp.
empty_temp() {
  local t=${TMPDIR:-}
  if [ -n "$t" ] && [ -d "$t" ] && [ "$t" != / ] && [ "$t" != /tmp ]; then
    find "$t" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +
  fi
  if [ "$(id -un)" = lane ]; then
    find /tmp -mindepth 1 -maxdepth 1 -user lane -exec rm -rf -- {} + 2>/dev/null || true
  fi
}

# Makes the checkout afresh: a new clone, so no hook or config from an earlier
# check survives, detached at the saved commit and clean.
make_checkout() {
  git clone --quiet -- "$REPO_URL" "$CHECKOUT"
  git -C "$CHECKOUT" fetch --quiet origin "$WIP_REF"
  [ "$(git -C "$CHECKOUT" rev-parse FETCH_HEAD)" = "$SHA" ] || die "fetched $WIP_REF is not $SHA"
  git -C "$CHECKOUT" checkout --quiet --detach "$SHA"
  git -C "$CHECKOUT" reset --quiet --hard "$SHA"
  git -C "$CHECKOUT" clean --quiet -ffdx
  git -C "$CHECKOUT" cat-file -e "$BASE_SHA^{commit}" || die "base $BASE_SHA is not in the repo"
  git -C "$CHECKOUT" update-ref refs/remotes/origin/main "$BASE_SHA"
  [ -z "$(git -C "$CHECKOUT" status --porcelain)" ] || die "checkout is not clean"
  echo "checkout at $SHA, base $BASE_SHA"
}

# Cleans this repo's own packages from the build directory. Dependencies stay.
clean_own_packages() {
  if [ ! -f "$CHECKOUT/Cargo.toml" ]; then
    echo "no Cargo.toml at the checkout root; nothing to clean"
    return 0
  fi
  local names name
  names=$(cd "$CHECKOUT" && cargo metadata --no-deps --format-version 1 | jq -r '.packages[].name')
  while IFS= read -r name; do
    [ -n "$name" ] || continue
    (cd "$CHECKOUT" && cargo clean -q -p "$name")
    echo "cleaned package $name"
  done <<< "$names"
}

# Removes the build directory, then cargo's downloads, only while short.
make_room() {
  if ! has_room; then
    echo "short of $NEED_GB GB (free $(free_gb) GB): removing the build directory"
    rm -rf -- "$BUILD_DIR"
  fi
  if ! has_room; then
    echo "still short (free $(free_gb) GB): removing cargo's downloads"
    rm -rf -- "$HOME_DIR/.cargo/registry" "$HOME_DIR/.cargo/git"
  fi
  echo "free: $(free_gb) GB, needed: $NEED_GB GB"
  if ! has_room; then
    echo "prepare-check: still short after cleaning" >&2
    return 75
  fi
}

check_origin
end_lane_processes
empty_home
empty_temp
make_checkout
clean_own_packages
make_room
echo "prepared $SHA"
