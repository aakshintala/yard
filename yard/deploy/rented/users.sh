#!/bin/sh
# Setup step `users` of a rented lane host (docs/design/machines.md, "First-time
# setup"): the users, directories and git identity of INSTALL.md section 9,
# steps 3 and 4. yardd sends this text to the machine and runs it as root:
#
#   sh users.sh check|act <the address commits carry>
#
# `check` changes nothing and exits 1 naming the first thing that is not so.
# `act` makes what is missing and can be run again. It holds no secret.
set -eu
umask 022

# A test sets this to a folder that stands for `/`, with its own commands on PATH.
R=${YARD_SETUP_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
worker=/var/lib/yard-worker lane=/var/lib/yard-lane

die() {
  echo "users: $*" >&2
  exit 1
}

[ $# = 2 ] && [ -n "$2" ] || die "usage: users.sh check|act <email>"
mode=$1 email=$2
cd /

# as <user> <command...>: with that user's own home, whatever root's is.
as() {
  user=$1
  shift
  runuser -u "$user" -- env HOME="$R/var/lib/$user" "$@"
}

# folder <path> <owner:group> <mode>
folder() {
  [ ! -L "$R$1" ] && [ -d "$R$1" ] || die "$1 is not a folder"
  [ "$(stat -c '%U:%G %a' "$R$1")" = "$2 $3" ] || die "$1 is not $2 with mode $3"
}

# account <user> <shell>
account() {
  entry=$(getent passwd "$1") || die "there is no user $1"
  [ "${entry#*:*:*:*:*:}" = "/var/lib/$1:$2" ] || die "$1 has another home or shell"
}

check() {
  for name in git python3; do
    command -v "$name" >/dev/null || die "$name is not installed"
  done
  getent group yard-clients >/dev/null || die "there is no group yard-clients"
  account yard-worker /usr/sbin/nologin
  account yard-lane /bin/bash
  case $(passwd -S yard-lane) in
    "yard-lane L"*) ;;
    *) die "yard-lane's password is not locked" ;;
  esac
  folder "$worker" yard-worker:yard-worker 750
  folder "$lane" yard-lane:yard-worker 710
  for name in clones worktrees jobs tmp; do
    folder "$lane/$name" yard-lane:yard-lane 700
  done
  for name in yard-worker yard-lane; do
    [ "$(as "$name" git config --global user.name)" = yard ] &&
      [ "$(as "$name" git config --global user.email)" = "$email" ] ||
      die "$name has no git identity"
  done
}

act() {
  if ! command -v git >/dev/null || ! command -v python3 >/dev/null; then
    apt-get update >&2
    DEBIAN_FRONTEND=noninteractive apt-get install -y git python3 ca-certificates >&2
  fi
  getent group yard-clients >/dev/null || groupadd --system yard-clients
  getent passwd yard-worker >/dev/null ||
    useradd --system --create-home --home-dir "$worker" --shell /usr/sbin/nologin yard-worker
  getent passwd yard-lane >/dev/null ||
    useradd --system --create-home --home-dir "$lane" --shell /bin/bash yard-lane
  passwd -l yard-lane >/dev/null
  chmod 750 "$R$worker"
  chgrp yard-worker "$R$lane"
  chmod 710 "$R$lane"
  for name in clones worktrees jobs tmp; do
    # As the lane user, so nothing it could plant there is followed as root.
    as yard-lane mkdir -p -m 700 "$R$lane/$name"
  done
  for name in yard-worker yard-lane; do
    as "$name" git config --global user.name yard
    as "$name" git config --global user.email "$email"
  done
}

case $mode in
  check) check ;;
  act) act ;;
  *) die "usage: users.sh check|act <email>" ;;
esac
