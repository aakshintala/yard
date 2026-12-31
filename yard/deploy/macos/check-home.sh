#!/bin/sh
# Check a Mac that runs all of yard (docs/design/identities.md section 3,
# "Checks"): become each account, with that account's real groups, and try the
# forbidden things. Run it as root, from the person's account:
#
#   sudo sh deploy/macos/check-home.sh [<person>]
#
# <person> defaults to the user who ran sudo. For each thing it first shows
# that the right account can reach it, then that the listed ones cannot.
# Prints one line per check, `ok` or `FAIL`, and `skip` with the reason for
# one it could not try, and exits 1 on any FAIL (2 when it could not start).
# It never prints what it reads, and it writes nothing: a write is only asked
# about with `test -w`.
set -u
here=$(cd "$(dirname "$0")" && pwd)
owner=${1:-${SUDO_USER:-}}
config=/etc/yard/yard.toml
worker_config=/etc/yard/worker.toml

if [ "$(id -u)" != 0 ]; then
  echo "check-home.sh: run as root (sudo sh $0)" >&2
  exit 2
fi
if [ -z "$owner" ] || [ "$owner" = root ] || ! id "$owner" >/dev/null 2>&1; then
  echo "check-home.sh: name the person's account: sudo sh $0 <person>" >&2
  exit 2
fi
if [ ! -r "$config" ]; then
  echo "check-home.sh: cannot read $config" >&2
  exit 2
fi
failed=0
. "$here/check-lib.sh"
# No account may be refused only because it cannot enter the folder we are in.
cd /

skip() { echo "skip  $1: not tried, $2"; }

# can_become <account>: without this a `sudo -u` that fails would pass every
# refusal.
can_become() {
  if ! id "$1" >/dev/null 2>&1; then skip "$1" "no such account"; return 1; fi
  if ! sudo -u "$1" true >/dev/null 2>&1; then fail "become $1"; return 1; fi
}
# row <what> <right account> <refused accounts> <command...>: the right account
# can, and only then each of the others cannot.
row() {
  thing=$1; right=$2; others=$3; shift 3
  case " $accounts " in *" $right "*) ;; *) skip "$thing" "no account $right to show it can be reached"; return ;; esac
  if ! sudo -u "$right" "$@" >/dev/null 2>&1; then fail "$right can $thing"; return; fi
  pass "$right can $thing"
  for who in $others; do
    refuse "$who cannot $thing" sudo -u "$who" "$@"
  done
}
# at <path> <row arguments...>: a path that must be there.
at() {
  path=$1; shift
  if [ ! -e "$path" ]; then fail "$1 (no such path: $path)"; return; fi
  row "$@"
}
first_file() { [ -d "$1" ] && find "$1" -type f ${2:+-name "$2"} 2>/dev/null | head -n 1; }
quoted() { sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*[\"']\([^\"']*\)[\"'].*/\1/p" "$config" | head -n 1; }
# One line per [roles.<name>]: name, account, charter (`-` with none).
role_lines() {
  awk '
    function flush() { if (name != "") print name "|" (account == "" ? "yard-role-" name : account) "|" (charter == "" ? "-" : charter); name="" }
    /^[[:space:]]*\[/ {
      flush()
      if ($0 ~ /^[[:space:]]*\[roles\.[A-Za-z0-9_-]+\]/) {
        name=$0; sub(/^[[:space:]]*\[roles\./, "", name); sub(/\].*/, "", name); account=""; charter=""
      }
      next
    }
    /^[[:space:]]*(account|charter)[[:space:]]*=/ {
      value=$0; sub(/^[^=]*=[[:space:]]*["\047]/, "", value); sub(/["\047].*/, "", value)
      if ($1 ~ /^account/) account=value; else charter=value
    }
    END { flush() }
  ' "$config"
}

database=$(quoted database); database=${database:-/var/lib/yard/yard.db}
backups=$(quoted backup_dir)
worker_token=$(worker_path token_file); worker_token=${worker_token:-/var/lib/yard-worker/worker.token}
lease=$(worker_path lease); lease=${lease:-/var/lib/yard-worker/lease}
worktrees=$(worker_path worktrees); worktrees=${worktrees:-/var/lib/yard-lane/worktrees}
home=$(home_of "$owner")
if [ -z "$home" ] || [ ! -d "$home" ]; then
  echo "check-home.sh: the home of $owner is not a directory (dscl gave: ${home:-nothing})" >&2
  exit 2
fi

accounts=
for account in "$owner" yard yard-lane yard-worker yard-review yard-review-run; do
  if can_become "$account"; then accounts="$accounts $account"; fi
done
have() { case " $accounts " in *" $1 "*) echo "$1" ;; esac; }
lane=$(have yard-lane)
yardd=$(have yard)
services="$lane $(have yard-worker) $(have yard-review) $(have yard-review-run)"
roles=
role_accounts=
lines=$(role_lines)
[ -n "$lines" ] || skip "the roles" "no [roles.<name>] in $config"
while IFS='|' read -r name account charter <&3; do
  [ -n "$name" ] || continue
  if can_become "$account"; then
    roles="$roles$name|$account|$charter
"
    role_accounts="$role_accounts $account"
    accounts="$accounts $account"
  fi
done 3<<ROLES
$lines
ROLES
confined="$services $role_accounts"

# The store, a backup and the App keys. The person is tried here too.
person=$(have "$owner")
at "$database" "read the store" yard "$confined $person" head -c 1 "$database"
backup=$(first_file "$backups")
if [ -n "$backup" ]; then
  row "read a backup" yard "$confined" head -c 1 "$backup"
else
  skip "read a backup" "no backup yet"
fi
keys=0
for key in /etc/yard/credentials/*; do
  [ -f "$key" ] || continue
  keys=1
  row "read the key ${key##*/}" yard "$confined $person" head -c 1 "$key"
done
[ "$keys" = 1 ] || skip "read an App key" "no file in /etc/yard/credentials"

# sudo, from every account of yard's.
expect "root can run sudo -n true" sudo -n true
for who in $confined $yardd; do
  refuse "$who cannot run sudo -n true" sudo -u "$who" sudo -n true
done

# The person's own files.
row "list the person's home" "$owner" "$confined $yardd" ls "$home"
keychain=$home/Library/Keychains/login.keychain-db
if [ -e "$keychain" ]; then
  row "open the person's Keychain file" "$owner" "$confined $yardd" head -c 1 "$keychain"
else
  skip "open the person's Keychain file" "no file at $keychain"
fi
if shares=$(sharing -l 2>/dev/null); then
  shares=$(printf '%s\n' "$shares" | sed -n 's/^[[:space:]]*path:[[:space:]]*//p')
  if [ -z "$shares" ]; then
    skip "list a shared folder" "no folder is shared with File Sharing"
  else
    while IFS= read -r share <&3; do
      at "$share" "list the shared folder $share" "$owner" "$confined" ls "$share"
    done 3<<SHARES
$shares
SHARES
  fi
else
  fail "list the shared folders (sharing -l failed)"
fi

# The worker's token, its lease and the lane's worktrees.
at "$worker_token" "read the worker's token" yard-worker "$role_accounts $lane $person" head -c 1 "$worker_token"
at "$lease" "write the lease" yard-worker "$lane" test -w "$lease"
if [ -n "$role_accounts" ]; then
  tree=$(find "$worktrees" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | head -n 1)
  tree=${tree:-$worktrees}
  at "$tree" "read a lane worktree" yard-lane "$role_accounts" ls "$tree"
fi
for token in /var/lib/yard-review/review.token /etc/yard/yardd-worker.token; do
  [ -e "$token" ] || continue
  right=yard-review
  case $token in /etc/*) right=yard ;; esac
  row "read the token $token" "$right" "$person" head -c 1 "$token"
done

# Each role's home, token, runner and charter.
connect='use Socket; socket(S, PF_UNIX, SOCK_STREAM, 0) && connect(S, sockaddr_un($ARGV[0])) or exit 1'
while IFS='|' read -r name account charter <&3; do
  [ -n "$name" ] || continue
  others=
  for other in $role_accounts; do [ "$other" = "$account" ] || others="$others $other"; done
  at "/var/lib/$account" "list $name's home" "$account" "$others $lane" ls "/var/lib/$account"
  token=$(first_file "/var/lib/$account" '*token')
  if [ -n "$token" ]; then
    row "read $name's token" "$account" "$others $person" head -c 1 "$token"
  else
    skip "read $name's token" "no token file in /var/lib/$account"
  fi
  socket=/var/lib/yard-role-run/$name/runner.sock
  at "$socket" "connect to $name's runner" yard "$others $lane" perl -e "$connect" "$socket"
  if [ "$charter" = - ]; then
    skip "write $name's charter" "it has none"
    continue
  fi
  case $charter in /*) ;; *) charter=${config%/*}/$charter ;; esac
  # The right account reads it; the role may not write it, nor its folder.
  if [ ! -e "$charter" ]; then
    fail "read $name's charter (no such path: $charter)"
  elif [ -n "$yardd" ] && ! sudo -u yard test -r "$charter" >/dev/null 2>&1; then
    fail "yard can read $name's charter"
  else
    refuse "$account cannot write its own charter" sudo -u "$account" \
      sh -c 'test -w "$1" || test -w "${1%/*}"' sh "$charter"
  fi
done 3<<ENTRIES
$roles
ENTRIES

exit $failed
