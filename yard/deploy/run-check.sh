#!/usr/bin/env bash
# Runs one check on a check machine, from start to answer, as yard starts it:
# detached and as root. It sets the machine up when it was not yet set up by
# this setup script for this repo, prepares lane's home and checkout, runs the
# repo's check as the lane user, and prints the end of the check's output. The
# last line is the answer, written by root after every lane process has ended:
#
#   # yard-check passed <sha>    exit 0
#   # yard-check failed <code>   exit 1
#
# Anything that says nothing about the commit (setup, prepare, a full disk, a
# timeout) exits 75 with no such line. No argument is a secret.
#
#   run-check.sh <repo-url> <wip-ref> <sha> <base-sha> <need-free-gb> \
#     <timeout-seconds> <check> [NAME=value ...]
#
# See yard/docs/design/machines.md ("Check machines").
set -uo pipefail
umask 022

if [ $# -lt 7 ]; then
  echo "usage: run-check.sh <repo-url> <wip-ref> <sha> <base-sha> <need-free-gb> <timeout-seconds> <check> [NAME=value ...]" >&2
  exit 64
fi
REPO_URL=$1
WIP_REF=$2
SHA=$3
BASE_SHA=$4
NEED_GB=$5
TIMEOUT=$6
CHECK=$7
shift 7

# YARD_CHECK_PREFIX moves every absolute path below under a directory; the
# tests use it. Empty on a real machine.
PREFIX=${YARD_CHECK_PREFIX:-}
OPT=$PREFIX/opt/yard-check
LANE_HOME=$PREFIX/home/lane
LOG=$OPT/check.log

no_result() {
  echo "run-check: $*" >&2
  exit 75
}

end_lane() {
  pkill -KILL -u lane >/dev/null 2>&1 || true
}

# Lane's whole environment: nothing of this process's own is passed on.
as_lane() {
  runuser -u lane -- env -i HOME="$LANE_HOME" USER=lane LOGNAME=lane LANG=C.UTF-8 \
    PATH="$LANE_HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin" "$@"
}

# One run at a time, whatever a stopped one left behind. A setup still going
# holds the lock; no lane process does.
exec 9>"$OPT/lock" || no_result "no lock"
end_lane
flock -w 60 9 || no_result "an earlier run still holds this machine"

want=$({ cat "$OPT/setup.sh"; printf '%s\n' "$REPO_URL"; } | sha256sum | cut -d ' ' -f 1)
if [ "$(cat "$OPT/ready" 2>/dev/null)" != "$want" ]; then
  if ! "$OPT/setup.sh" "$REPO_URL" "$BASE_SHA" >"$LOG" 2>&1 </dev/null; then
    tail -c 4000 "$LOG"
    no_result "setup failed"
  fi
  printf '%s\n' "$want" >"$OPT/ready"
fi

if ! as_lane "$OPT/prepare-check.sh" "$REPO_URL" "$WIP_REF" "$SHA" "$BASE_SHA" "$NEED_GB" \
  >"$LOG" 2>&1 </dev/null 9>&-; then
  tail -c 4000 "$LOG"
  no_result "prepare failed"
fi
as_lane mkdir -p "$LANE_HOME/slot" "$LANE_HOME/cache" "$LANE_HOME/build" 9>&- \
  || no_result "no build directories"
cd "$LANE_HOME/checkout" || no_result "no checkout"

timeout --kill-after=30 "$TIMEOUT" runuser -u lane -- env -i \
  HOME="$LANE_HOME" USER=lane LOGNAME=lane LANG=C.UTF-8 \
  PATH="$LANE_HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin" "$@" \
  /bin/sh -c "$CHECK" >"$LOG" 2>&1 </dev/null 9>&-
code=$?
end_lane
tail -c 4000 "$LOG"
echo
case $code in
  0) echo "# yard-check passed $SHA" ;;
  75 | 124 | 137) no_result "the check ended with $code" ;;
  *)
    echo "# yard-check failed $code"
    exit 1
    ;;
esac
