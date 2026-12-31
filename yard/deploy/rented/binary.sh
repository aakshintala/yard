#!/bin/sh
# Setup step `binary` of a rented lane host (docs/design/machines.md, "First-time
# setup"): the update helper, then yardd's own build, which the helper fetches
# and verifies. yardd sends this text to the machine and runs it as root:
#
#   sh binary.sh check <commit>
#   sh binary.sh act <commit> <owner/name> <token file>
#
# `check` changes nothing. `act` needs the helper's files in /run/yard-setup
# (put there by unpack.py) and a short-lived read-only GitHub token in the
# file named, which it removes. The helper does the fetch in its own unit, so
# `act` can exit 75, "still running": run it again to go on waiting.
#
# The helper's own `install` replaces a running build and waits for the
# services, and here there are neither, so the first files are copied by `act`.
# `yard` goes last: it is what `check` reads.
set -eu
umask 022

# A test sets this to a folder that stands for `/`, with its own commands on PATH.
R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
# Under the 10 minutes a service allows one command.
wait_secs=${YARD_SETUP_TEST_WAIT:-480}
bin=$R/usr/local/bin briefs=$R/usr/local/share/yard/briefs
state=$R/var/lib/yard-update

die() {
  echo "binary: $*" >&2
  exit 1
}

mode=${1:-} commit=${2:-}
case $commit in
  *[!0-9a-f]* | "") die "the commit must be 40 hex digits" ;;
esac
[ ${#commit} = 40 ] || die "the commit must be 40 hex digits"
build=$state/builds/$commit
cd /

check() {
  short=$(printf %.12s "$commit")
  [ -x "$bin/yard" ] && [ -x "$bin/yardd" ] || die "yard is not installed"
  case $("$bin/yard" --version) in
    *"+$short") ;;
    *) die "the installed yard is not build $short" ;;
  esac
  "$R/usr/local/sbin/yard-update" --check >/dev/null || die "the helper does not accept this host"
}

busy() {
  [ -e "$state/request/request.json" ] && return 0
  case $(systemctl show -p ActiveState --value yard-update.service) in
    active | activating | deactivating) return 0 ;;
    *) return 1 ;;
  esac
}

# The token goes from its file to the request through a pipe, never an argument.
ask() {
  # shellcheck disable=SC2016 # The inner shell expands its own argument.
  python3 -I -c '
import json, sys, time
commit, path = sys.argv[1:]
with open(path) as opened:
    token = opened.read().strip()
print(json.dumps({"id": f"setup-{commit[:12]}-{time.time_ns()}", "action": "fetch",
                  "commit": commit, "token": token}))
' "$commit" "$1" | runuser -u yard-worker -- sh -c \
    'umask 077 && cat >"$1/.new" && mv -f "$1/.new" "$1/request.json"' ask "$state/request"
}

# put <source> <target> <mode>: by rename, so nothing ever sees half a file.
put() {
  rm -f "$2.new"
  cp "$1" "$2.new"
  chown 0:0 "$2.new"
  chmod "$3" "$2.new"
  mv -f "$2.new" "$2"
}

act() {
  repo=$1 token=$R$2
  trap 'rm -f "$token"' EXIT
  sh "$R/run/yard-setup/install-update-helper.sh" rented "$repo" >&2
  if [ ! -e "$build/verified.json" ]; then
    busy || ask "$token"
    rm -f "$token"
    waited=0
    while busy; do
      if [ "$waited" -ge "$wait_secs" ]; then
        [ ! -e "$state/request/request.json" ] || die "the update helper did not start"
        echo "binary: the update helper is still fetching" >&2
        exit 75
      fi
      sleep 2
      waited=$((waited + 2))
    done
  fi
  if [ ! -e "$build/verified.json" ]; then
    reason=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["reason"])' \
      "$state/result.json" 2>/dev/null) || reason="it left no result"
    die "the update helper fetched no build: $reason"
  fi
  for brief in "$build"/briefs/*.md; do
    put "$brief" "$briefs/${brief##*/}" 644
  done
  put "$build/yardd" "$bin/yardd" 755
  put "$build/yard" "$bin/yard" 755
}

case "$mode $#" in
  "check 2") check ;;
  "act 4") act "$3" "$4" ;;
  *) die "usage: binary.sh check <commit> | act <commit> <owner/name> <token file>" ;;
esac
