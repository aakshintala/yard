#!/bin/sh
# Setup step `network` of a rented lane host (docs/design/machines.md, "The
# join key"): the private network's program, and this machine joined to it.
# yardd sends this text to the machine and runs it as root:
#
#   sh network.sh check <the machine's name on the network>
#   sh network.sh act <that name> <the file that holds the join key>
#
# `check` changes nothing. The key's file is under /run, only root can read it,
# and it is removed whatever happens. It holds no secret itself.
set -eu
umask 022

R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi

die() {
  echo "network: $*" >&2
  exit 1
}

# "<state> <name>", as the program tells it.
status() {
  tailscale status --json 2>/dev/null | python3 -I -c '
import json, sys
told = json.load(sys.stdin)
print(told.get("BackendState"), (told.get("Self") or {}).get("HostName"))' 2>/dev/null || echo unknown
}

check() {
  command -v tailscale >/dev/null || die "tailscale is not installed"
  # Just after a start it takes a moment to find its identity again.
  tries=0
  while :; do
    now=$(status)
    case $now in
      "Running $1") return ;;
      "NoState "* | "Starting "* | unknown) ;;
      *) break ;;
    esac
    tries=$((tries + 1))
    [ "$tries" -lt 20 ] || break
    sleep 1
  done
  die "the machine is not on the private network as $1: ${now%% *}"
}

act() {
  key=$R$2 # Not `$2` in the trap: at the exit that is the script's own.
  trap 'rm -f "$key"' EXIT
  if ! command -v tailscale >/dev/null; then
    release=$(. /etc/os-release && echo "$ID/$VERSION_CODENAME")
    site=https://pkgs.tailscale.com/stable/$release
    command -v curl >/dev/null || {
      apt-get update >&2
      DEBIAN_FRONTEND=noninteractive apt-get install -y curl ca-certificates >&2
    }
    curl --proto '=https' -fsSL "$site.noarmor.gpg" \
      -o /usr/share/keyrings/tailscale-archive-keyring.gpg
    curl --proto '=https' -fsSL "$site.tailscale-keyring.list" \
      -o /etc/apt/sources.list.d/tailscale.list
    apt-get update >&2
    DEBIAN_FRONTEND=noninteractive apt-get install -y tailscale >&2
  fi
  systemctl enable --now tailscaled >&2
  tailscale up --auth-key="file:$key" --shields-up --hostname="$1" --timeout=120s >&2
}

case "${1:-} $#" in
  "check 2") check "$2" ;;
  "act 3") act "$2" "$3" ;;
  *) die "usage: network.sh check <name> | act <name> <key file>" ;;
esac
