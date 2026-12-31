#!/bin/sh
# Install the update helper on this host, and nothing else: the program, its
# folders, its config, and the units (Linux) or the plist (macOS) that start it
# (docs/design/worker.md section 9a; deploy/UPDATE.md says what it does).
#
#   sudo sh deploy/install-update-helper.sh yardd|lane|rented <owner/name>
#
# `yardd` is yardd's host, `lane` a lane host. `rented` is a new rented Linux
# lane host, whose binaries the helper itself fetches first and whose services
# come after them (docs/design/machines.md, "First-time setup"): only its users
# must be there, and the helper's last check waits until `yard` is installed.
# <owner/name> is the one repo builds come from. The host's users, binaries and
# services must be there already (deploy/INSTALL.md): this makes no user, and
# restarts no service.
#
# It can be run again. It replaces the program and the units, and never
# replaces an existing config: it only adds installed review services and role
# runner instances to its `services`, then prints how that one differs
# from the one it would write. It checks what it can before the first change. It ends by
# saying whether the helper accepts this host, and exits 1 if not.
set -eu
umask 022

# A test sets this to a folder that stands for `/`, with its own commands on
# PATH and the uid that stands for root's. sudo passes none of them on.
R=${YARD_UPDATE_TEST_ROOT:-}
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
fi
here=$(cd "$(dirname "$0")" && pwd)

die() {
  echo "install-update-helper.sh: $*" >&2
  exit 1
}

[ "$(id -u)" = 0 ] || die "run it as root (sudo sh $0 ...)"
[ $# = 2 ] || die "usage: install-update-helper.sh yardd|lane|rented <owner/name>"
kind=$1 repo=$2 new=""
[ "$kind" != rented ] || kind=lane new=yes
case $repo in
  *[!A-Za-z0-9_./-]* | */*/* | /* | */) die "the repo must be owner/name" ;;
  */*) ;;
  *) die "the repo must be owner/name" ;;
esac
case $kind in
  yardd) user=yard ;;
  lane) user=yard-worker ;;
  *) die "the kind of host is yardd, lane or rented, not $kind" ;;
esac
case "$(uname -s) $(uname -m)" in
  "Linux x86_64") platform=linux private="" units=/etc/systemd/system ;;
  "Linux aarch64") platform=linux-arm64 private="" units=/etc/systemd/system ;;
  "Darwin arm64")
    # /etc and /var are links there; the helper opens the real folders.
    platform=macos private=/private units=/Library/LaunchDaemons
    [ "$kind" = lane ] || die "yardd's host is Linux; a Mac is a lane host"
    [ -z "$new" ] || die "a rented host is Linux"
    ;;
  *) die "yard has no builds for this system" ;;
esac
program=/usr/local/sbin/yard-update
state=$private/var/lib/yard-update
config=$private/etc/yard-update.json
briefs=/usr/local/share/yard/briefs

# Nothing below follows a link: each path's folders are checked from `/` down to
# be real folders of root's that nobody else can write, so none can appear in
# them later either.
root_uid=0
[ -z "$R" ] || root_uid=$YARD_UPDATE_TEST_UID

# safe <file or folder>: root's, and not writable by group or others.
safe() {
  # shellcheck disable=SC2012 # stat's options differ between Linux and macOS.
  ls -ldn "$1" | awk -v uid="$root_uid" \
    '{ exit !($3 == uid && substr($1, 6, 1) != "w" && substr($1, 9, 1) != "w") }'
}

# root_dir <path> [make|later]: check it and every folder above it. With `make`,
# one that is missing is made; with `later` it may be missing; without, that is
# refused.
root_dir() {
  path=$1 make=${2:-} at=""
  rest=${path#/}
  while [ -n "$rest" ]; do
    at=$at/${rest%%/*}
    case $rest in */*) rest=${rest#*/} ;; *) rest="" ;; esac
    [ ! -L "$R$at" ] || die "$at is a link; the helper follows none"
    if [ ! -e "$R$at" ]; then
      [ -n "$make" ] || die "$at is missing"
      [ "$make" = make ] || return 0
      mkdir "$R$at"
      chown 0:0 "$R$at"
      chmod 755 "$R$at"
    fi
    [ -d "$R$at" ] || die "$at is not a folder"
    safe "$R$at" || die "$at must be root's and not writable by group or others"
  done
}

# plain <path>: missing, or a plain file.
plain() {
  [ ! -L "$R$1" ] || die "$1 is a link; the helper follows none"
  [ ! -e "$R$1" ] || [ -f "$R$1" ] || die "$1 is not a plain file"
}

# put <source> <path> <mode>: replace by rename, so nothing ever sees half a file.
put() {
  rm -f "$R$2.new"
  cp "$1" "$R$2.new"
  chown 0:0 "$R$2.new"
  chmod "$3" "$R$2.new"
  mv -f "$R$2.new" "$R$2"
}

# own_dir <path> <uid> <mode>: a folder of the helper's own.
own_dir() {
  [ ! -L "$R$1" ] || die "$1 is a link; the helper follows none"
  [ -d "$R$1" ] || mkdir -m 700 "$R$1"
  chown "$2:0" "$R$1"
  chmod "$3" "$R$1"
}

# What must be there before anything changes.

uid=$(id -u "$user" 2>/dev/null) || die "there is no user $user: set up the host first (deploy/INSTALL.md)"
[ "$uid" != 0 ] || die "$user must not be root"
/usr/bin/python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 9))' 2>/dev/null ||
  die "the helper needs Python 3.9 or newer at /usr/bin/python3"
root_dir "$units"
root_dir "$private/etc"
root_dir "$private/var/lib"
root_dir /usr/local/bin
root_dir "${program%/*}" later
root_dir "$briefs" later
plain "$program"
plain "$config"
# Before anything in it: who can write the folder could put a link in it after
# the look below.
root_dir "$state" later
plain "$state/state.json"
for name in "$state/builds" "$state/request"; do
  [ ! -L "$R$name" ] || die "$name is a link; the helper follows none"
  [ ! -e "$R$name" ] || [ -d "$R$name" ] || die "$name is not a folder"
done

review="" roles=""
if [ "$platform" != macos ]; then
  services=""
  for name in yardd.service yard-runner.service yard-worker.service; do
    if [ -e "$R$units/$name" ] || { [ -n "$new" ] && [ "$name" != yardd.service ]; }; then
      services="$services $name"
    fi
  done
  case "$kind $services" in
    yardd*" yardd.service"*) ;;
    yardd*) die "yardd.service is not installed: set up the host first (deploy/INSTALL.md)" ;;
    lane*" yardd.service"*) die "yardd.service is installed: this is yardd's host, not a lane host" ;;
    "lane  yard-runner.service yard-worker.service") ;;
    *) die "yard-runner.service or yard-worker.service is not installed (deploy/INSTALL.md, section 9)" ;;
  esac
  # On either kind of host, and neither needs them.
  for name in yard-review-runner.service yard-review-worker.service; do
    if [ -e "$R$units/$name" ]; then
      review="$review $name"
    fi
  done
  # Enabled instances are symlinks in systemd's target wants directories.
  roles=""
  for unit in "$R$units"/*.wants/yard-role-runner@*.service; do
    [ -e "$unit" ] || continue
    name=${unit##*/}
    instance=${name#yard-role-runner@}
    instance=${instance%.service}
    case $instance in '' | *[!a-z0-9_-]*) continue ;; esac
    directory=${unit%/*}
    root_dir "${directory#"$R"}"
    case " $roles " in *" $name "*) ;; *) roles="$roles $name" ;; esac
  done
  services="$services$roles$review"
  for name in $services; do
    root_dir "$units/$name.d" later
    plain "$units/$name.d/yard-update.conf"
  done
  for name in yard-update-boot.service yard-update.service yard-update.path; do
    plain "$units/$name"
  done
else
  services="dev.yard.runner dev.yard.worker"
  for name in $services; do
    grep -q 'yard-update --gate' "$R$units/$name.plist" 2>/dev/null ||
      die "$units/$name.plist is missing or does not ask the helper before it starts:" \
        "install this checkout's (deploy/INSTALL.md, section 11, step 9), then run this again"
  done
  plain "$units/dev.yard.update.plist"
  # Replacing its job would kill it halfway.
  if launchctl print system/dev.yard.update 2>/dev/null | grep -Eq '^[[:space:]]*pid = '; then
    die "the helper is running; run this again when it has finished"
  fi
fi

# The program and its folders.

root_dir "${program%/*}" make
root_dir "$briefs" make
own_dir "$state" 0 755
own_dir "$state/builds" 0 755
own_dir "$state/request" "$uid" 700
# Written 0600 by an older helper. The Mac's services read it as they start.
[ ! -e "$R$state/state.json" ] || chmod 644 "$R$state/state.json"
put "$here/yard-update.py" "$program" 755

# The config.

wanted=$(mktemp -d)
trap 'rm -rf "$wanted"' EXIT
# shellcheck disable=SC2086 # One argument for each service.
/usr/bin/python3 -I - "$repo" "$uid" "$platform" "$briefs" "$kind" $services \
  >"$wanted/new" <<'PY'
import json
import sys
repo, uid, platform, briefs, kind, *services = sys.argv[1:]
value = {"repo": repo, "request_uid": int(uid), "platform": platform,
         "binaries": "/usr/local/bin", "briefs": briefs, "services": services}
if kind == "yardd":
    value.update(store="/var/lib/yard/yard.db", socket="/run/yard/yardd.sock")
print(json.dumps(value, indent=2))
PY
if [ ! -e "$R$config" ]; then
  put "$wanted/new" "$config" 600
  echo "wrote $config"
else
  # A deploy stops and starts only the services the config names.
  if [ -n "$review$roles" ]; then
    # shellcheck disable=SC2086 # One argument for each service.
    added=$(/usr/bin/python3 -I - "$R$config" "$wanted/added" $roles $review 2>/dev/null <<'PY'
import json
import sys
path, output, *installed = sys.argv[1:]
with open(path) as opened:
    value = json.load(opened)
names = value["services"]
added = [name for name in installed if name not in names]
if isinstance(names, list) and added:
    value["services"] = names + added
    with open(output, "w") as written:
        written.write(json.dumps(value, indent=2) + "\n")
    print(*added)
PY
    ) || added=""
    if [ -n "$added" ]; then
      put "$wanted/added" "$config" 600
      echo "added to the services in $config: $added"
    fi
  fi
  # Compared as values, so that layout and order of keys do not show.
  if /usr/bin/python3 -I - "$R$config" "$wanted" <<'PY'
import json
import sys
path, wanted = sys.argv[1:]
for source, name in ((path, "installed"), (wanted + "/new", "default")):
    with open(source) as opened, open(f"{wanted}/{name}", "w") as output:
        json.dump(json.load(opened), output, indent=2, sort_keys=True)
        output.write("\n")
PY
  then
    if (cd "$wanted" && diff -u installed default >changes); then
      echo "kept $config: it is the one this script would write"
    else
      echo "kept $config. It differs from the one this script would write (+):"
      sed 1,2d "$wanted/changes"
    fi
  else
    echo "kept $config, which is not JSON"
  fi 2>/dev/null
fi

# The units, only once the program is there and lets services start: with the
# gate in place and no working program they would all stay down.

"$R$program" --gate ||
  die "the helper would keep this host's services down (above), so no unit was" \
    "installed. Do what it says, then run this again"
if [ "$platform" != macos ]; then
  # Also a service that only an edited config names.
  more=$(/usr/bin/python3 -I - "$R$config" 2>/dev/null <<'PY'
import json
import re
import sys
for name in json.load(open(sys.argv[1]))["services"]:
    if re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.@-]*\.service", name):
        print(name)
PY
  ) || more=""
  for name in $services $more; do
    root_dir "$units/$name.d" make
    plain "$units/$name.d/yard-update.conf"
    put "$here/systemd/yard-update-gate.conf" "$units/$name.d/yard-update.conf" 644
  done
  for name in yard-update-boot.service yard-update.service yard-update.path; do
    put "$here/systemd/$name" "$units/$name" 644
  done
  systemctl daemon-reload
  systemctl enable yard-update-boot.service yard-update.path
  systemctl restart yard-update.path
else
  label=dev.yard.update
  if ! cmp -s "$here/launchd/$label.plist" "$R$units/$label.plist" ||
    ! launchctl print "system/$label" >/dev/null 2>&1; then
    put "$here/launchd/$label.plist" "$units/$label.plist" 644
    launchctl bootout "system/$label" 2>/dev/null || true
    # Refused for a moment after a bootout.
    for left in 4 3 2 1 0; do
      if launchctl bootstrap system "$R$units/$label.plist"; then
        break
      fi
      [ "$left" != 0 ] || die "launchd did not take $label"
      sleep 1
    done
  fi
fi

if [ -n "$new" ] && [ ! -e "$R/usr/local/bin/yard" ]; then
  echo "The helper is installed. It accepts this host once yard is."
elif "$R$program" --check; then
  echo "The helper would accept this host."
else
  echo "The helper would NOT accept this host: mend what it names above, then run this again." >&2
  exit 1
fi
