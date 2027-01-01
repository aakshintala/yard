#!/bin/sh
# Setup step `clones` of a rented lane host (docs/design/machines.md,
# "First-time setup"): `yard-lane`'s clone of each repo, as INSTALL.md section
# 9, step 8 makes it. yardd runs `check` as root, and `run` in a unit
# (unit.sh), because a clone can outlast one command:
#
#   sh clones.sh check <owner/name>...
#   sh clones.sh run <the token file> <owner/name>...
#
# The token file holds one read-only token a line, each for the repo in the
# same place among the arguments.
#
# `check` changes nothing. `run` keeps a clone that is there and removes the
# token's file whatever happens. It holds no secret.
set -eu
umask 022

R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
clones=$R/var/lib/yard-lane/clones

die() {
  echo "clones: $*" >&2
  exit 1
}
cd /

# As the lane user, so nothing it could plant there is followed as root.
lane() {
  runuser -u yard-lane -- env HOME="$R/var/lib/yard-lane" "$@"
}

have() {
  [ "$(lane git -C "$clones/$1" config --get remote.origin.url 2>/dev/null)" = \
    "https://github.com/$1.git" ] &&
    lane git -C "$clones/$1" rev-parse --quiet --verify HEAD >/dev/null 2>&1
}

[ $# -ge 1 ] || die "usage: clones.sh check|run"
mode=$1
shift
case $mode in
  check)
    for repo; do
      have "$repo" || die "there is no clone of $repo"
    done
    ;;
  run)
    token=$R$1
    shift
    trap 'rm -f "$token"' EXIT
    line=0
    for repo; do
      line=$((line + 1))
      ! have "$repo" || continue
      lane mkdir -p -m 700 "$clones/${repo%/*}"
      # Under another name until it is whole, so a machine that stops halfway
      # leaves nothing that looks like a clone.
      sed -n "${line}p" "$token" | lane /bin/sh -c '
        set -eu
        read -r YARD_GIT_TOKEN || [ -n "$YARD_GIT_TOKEN" ]
        export YARD_GIT_TOKEN
        rm -rf "$2.new"
        git -c credential.helper= -c "credential.helper=!/usr/local/bin/yard credential" \
          -c credential.useHttpPath=true clone --quiet "$1" "$2.new"
        rm -rf "$2"
        mv "$2.new" "$2"' yard-setup "https://github.com/$repo.git" "$clones/$repo" ||
        die "could not clone $repo"
    done
    ;;
  *) die "usage: clones.sh check|run" ;;
esac
