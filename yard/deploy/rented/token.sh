#!/bin/sh
# Setup step `token` of a rented lane host (docs/design/machines.md, "The
# worker token"): the token in the file only `yard-worker` can read. yardd
# sends this text to the machine and runs it as root:
#
#   sh token.sh check          SHA-256 sums of the live tokens on standard input
#   sh token.sh act <file>     the file put-secret.sh wrote the token to
#
# `check` changes nothing. The worker rotates its token through
# `worker.token.next`, so a token in either file counts. It holds no secret.
set -eu
umask 077

R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
token=$R/var/lib/yard-worker/worker.token

die() {
  echo "token: $*" >&2
  exit 1
}
cd /

check() {
  live=$(tr '\n' ' ')
  [ ! -L "$token" ] && [ -f "$token" ] || die "there is no worker token"
  case $(stat -c '%U:%G %a' "$token") in
    "yard-worker:yard-worker 400" | "yard-worker:yard-worker 600") ;;
    *) die "the worker token is not yard-worker's alone" ;;
  esac
  for file in "$token" "$token.next"; do
    [ ! -L "$file" ] && [ -f "$file" ] || continue
    sum=$(tr -d '\n' <"$file" | sha256sum)
    case " $live " in *" ${sum%% *} "*) return ;; esac
  done
  die "the worker token is not one yardd will take for long"
}

act() {
  sent=$R$1 # Not `$1` in the trap: at the exit that is the script's own.
  trap 'rm -f "$sent"' EXIT
  # As the worker, so nothing in its directory is followed as root.
  runuser -u yard-worker -- env HOME="$R/var/lib/yard-worker" /bin/sh -c '
    set -eu
    umask 277
    rm -f "$1.new" "$1.next"
    cat >"$1.new"
    mv -f "$1.new" "$1"' yard-setup "$token" <"$sent"
}

case "${1:-} $#" in
  "check 1") check ;;
  "act 2") act "$2" ;;
  *) die "usage: token.sh check | act <file>" ;;
esac
