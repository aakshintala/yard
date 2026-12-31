#!/bin/sh
# Setup step `check` of a rented lane host (docs/design/machines.md,
# "First-time setup"): INSTALL.md's own checks of a worker and its runner.
# yardd sends this text to the machine and runs it as root:
#
#   sh check.sh check|wait
#
# `check` changes nothing and exits 1 naming the first thing that is not so.
# `wait` gives a worker that has just started time to connect.
set -eu

R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
worker=$R/var/lib/yard-worker lane=$R/var/lib/yard-lane
cd /

die() {
  echo "check: $*" >&2
  exit 1
}

as() {
  user=$1
  shift
  runuser -u "$user" -- "$@" >/dev/null 2>&1
}

case "${1:-} $#" in
  "check 1")
    for unit in yard-runner yard-worker; do
      systemctl is-active --quiet "$unit" || die "$unit is not running"
    done
    ! as yard-lane cat "$worker/worker.token" || die "yard-lane can read the worker's token"
    ! as yard-lane test -w "$worker" || die "yard-lane can write the worker's directory"
    as yard-worker stat -f "$lane/worktrees" || die "yard-worker cannot see the lanes' disk"
    ! as yard-worker ls "$lane/clones" || die "yard-worker can read the clones"
    [ "$(stat -c '%U:%G %a' "$worker/bare")" = "yard-worker:yard-worker 700" ] ||
      die "the worker's bare repositories are not its alone"
    ;;
  "wait 1") sleep 15 ;;
  *) die "usage: check.sh check|wait" ;;
esac
