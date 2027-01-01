#!/bin/sh
# Run a setup step that can outlast one command as a systemd unit, on a rented
# lane host (docs/design/machines.md, "First-time setup"). yardd sends this
# text to the machine and runs it as root:
#
#   sh unit.sh start <step> <script file> <its arguments...>
#   sh unit.sh poll <step>
#
# `poll` exits 75 while the unit runs, 3 when there is none, 0 when it ended
# well and 1, with its last 20 lines, when it failed. An ended unit is cleared, so
# the step can start again. It holds no secret.
set -eu

[ -n "${YARD_SETUP_TEST_ROOT:-}" ] || {
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
}
mode=${1:-} unit=yard-setup-${2:?usage: unit.sh start|poll <step>}.service

case $mode in
  start)
    shift 2
    # A hung clone or toolchain must become a failed try, rather than keep a
    # paid machine running indefinitely. systemd reports a timeout as failure.
    systemd-run --quiet --unit="$unit" --remain-after-exit --property=RuntimeMaxSec=1h /bin/sh "$@"
    ;;
  poll)
    active=$(systemctl show --property=ActiveState --value "$unit")
    sub=$(systemctl show --property=SubState --value "$unit")
    case $active/$sub in
      active/exited) systemctl stop "$unit" ;;
      failed/*)
        journalctl --quiet --output=cat --lines=20 "_SYSTEMD_UNIT=$unit" >&2 || :
        systemctl reset-failed "$unit"
        exit 1
        ;;
      inactive/*) exit 3 ;;
      *) exit 75 ;;
    esac
    ;;
  *)
    echo "usage: unit.sh start|poll <step>" >&2
    exit 1
    ;;
esac
