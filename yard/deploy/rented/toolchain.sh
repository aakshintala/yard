#!/bin/sh
# Setup step `toolchain` of a rented lane host (docs/design/machines.md,
# "First-time setup"): the person's own script, run once as root. yardd runs
# `check` as root, and `run` in a unit (unit.sh):
#
#   sh toolchain.sh check <the script's SHA-256>
#   sh toolchain.sh run <the script's SHA-256> <its file>
#
# `check` changes nothing. A script that passed is recorded on the disk, and
# another text runs again. It holds no secret.
set -eu
umask 022

R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
passed=$R/var/lib/yard-setup/toolchain
cd /

case "${1:-} $#" in
  "check 2")
    [ "$(cat "$passed" 2>/dev/null)" = "$2" ] || {
      echo "toolchain: the script has not passed" >&2
      exit 1
    }
    ;;
  "run 3")
    # Nothing under /run may be executed, so it runs from the disk.
    mkdir -p "${passed%/*}"
    install -m 700 "$R$3" "$passed.script"
    HOME=${HOME:-/root} "$passed.script"
    echo "$2" >"$passed.new"
    mv -f "$passed.new" "$passed"
    ;;
  *)
    echo "usage: toolchain.sh check <sum> | run <sum> <file>" >&2
    exit 1
    ;;
esac
