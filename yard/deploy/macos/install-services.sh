#!/bin/sh
# Install Mac home launchd files without starting them or handling keys.
set -eu

if [ "$(id -u)" != 0 ]; then
  echo 'install-services.sh: run as root' >&2; exit 1
fi
roles='' fibers='' replace=false
while [ "$#" -gt 0 ]; do
  case $1 in
    --replace) replace=true; shift ;;
    --role|--fiber)
      option=$1
      [ "$#" -ge 2 ] || { echo "install-services.sh: $option needs a name" >&2; exit 1; }
      role=$2
      case $role in
        ''|*[!abcdefghijklmnopqrstuvwxyz0123456789_-]*|owner|admin|all|yardd)
          echo "install-services.sh: invalid role name: $role" >&2; exit 1 ;;
      esac
      [ "${#role}" -le 64 ] || { echo "install-services.sh: invalid role name: $role" >&2; exit 1; }
      if [ "$option" = --role ]; then
        case " $roles " in *" $role "*) ;; *) roles="$roles $role" ;; esac
      else
        case " $fibers " in *" $role "*) ;; *) fibers="$fibers $role" ;; esac
      fi
      shift 2 ;;
    *) echo "install-services.sh: unknown argument: $1" >&2; exit 1 ;;
  esac
done
for role in $fibers; do
  case " $roles " in *" $role "*) ;; *) echo "install-services.sh: --fiber $role needs --role $role" >&2; exit 1 ;; esac
done
for user in yard yard-review yard-review-run; do
  dscl . -read "/Users/$user" >/dev/null 2>&1 || { echo "install-services.sh: missing account: $user" >&2; exit 1; }
done
for role in $roles; do
  user=yard-role-$role
  dscl . -read "/Users/$user" >/dev/null 2>&1 || { echo "install-services.sh: missing account: $user" >&2; exit 1; }
done

src=$(CDPATH='' cd -- "$(dirname -- "$0")/../launchd" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/yard-services.XXXXXX")
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
# Root must not modify paths below an account-owned home: the account can
# replace a checked path with a symlink before a privileged operation uses it.
account_folder() {
  sudo -u "$1" sh -c '
    set -eu
    user=$1 group=$2 mode=$3 path=$4
    if [ -L "$path" ] || { [ -e "$path" ] && [ ! -d "$path" ]; }; then
      echo "install-services.sh: not a directory: $path" >&2; exit 1
    fi
    if [ ! -d "$path" ]; then mkdir -m "$mode" "$path"; fi
    if [ "$(stat -f %Su "$path")" != "$user" ]; then
      echo "install-services.sh: wrong owner: $path" >&2; exit 1
    fi
    if [ "$(stat -f %Sg "$path")" != "$group" ]; then chgrp "$group" "$path"; fi
    if [ "$(stat -f %Lp "$path")" != "${mode#0}" ]; then chmod "$mode" "$path"; fi
  ' sh "$1" "$1" 0700 "$2"
}
if [ -L /etc/yard/credentials ] || { [ -e /etc/yard/credentials ] && [ ! -d /etc/yard/credentials ]; }; then
  echo 'install-services.sh: not a directory: /etc/yard/credentials' >&2; exit 1
fi
install -d -o yard -g yard -m 0700 /etc/yard/credentials
account_folder yard /var/lib/yard/log
account_folder yard-review /var/lib/yard-review/log
account_folder yard-review-run /var/lib/yard-review-run/log
for role in $roles; do
  account_folder "yard-role-$role" "/var/lib/yard-role-$role/log"
  account_folder "yard-role-$role" "/var/lib/yard-role-$role/tmp"
done
install -d -o root -g wheel -m 0755 /Library/LaunchDaemons /etc/newsyslog.d

# Never overwrite a changed file without explicit consent. diff's status 1 is
# expected here; status 2 (an unreadable file) is an error.
put() {
  source=$1 destination=$2
  if [ -L "$destination" ] || { [ -e "$destination" ] && [ ! -f "$destination" ]; }; then
    echo "install-services.sh: not a regular file: $destination" >&2; exit 1
  fi
  if [ -f "$destination" ] && ! cmp -s "$source" "$destination"; then
    echo "install-services.sh: differs: $destination"
    diff -u "$destination" "$source" || status=$?
    if [ "${status:-0}" -gt 1 ]; then exit "$status"; fi
    status=0
    if [ "$replace" != true ]; then echo 'kept (use --replace to replace)'; return; fi
  fi
  if [ ! -f "$destination" ] || ! cmp -s "$source" "$destination"; then
    install -o root -g wheel -m 0644 "$source" "$destination"
  else
    [ "$(stat -f %Su "$destination")" = root ] || chown root "$destination"
    [ "$(stat -f %Sg "$destination")" = wheel ] || chgrp wheel "$destination"
    [ "$(stat -f %Lp "$destination")" = 644 ] || chmod 0644 "$destination"
  fi
}
for name in yardd review-worker review-runner; do
  put "$src/dev.yard.$name.plist" "/Library/LaunchDaemons/dev.yard.$name.plist"
done
for role in $roles; do
  sed "s/@ROLE@/$role/g" "$src/dev.yard.role.template.plist" > "$tmp/role.plist"
  put "$tmp/role.plist" "/Library/LaunchDaemons/dev.yard.role.$role.plist"
done
for role in $fibers; do
  sed "s/@ROLE@/$role/g" "$src/dev.yard.fiber-hub.template.plist" > "$tmp/fiber.plist"
  put "$tmp/fiber.plist" "/Library/LaunchDaemons/dev.yard.fiber-hub.$role.plist"
done
{
  echo '# yard Mac home logs: owner:group mode count size(KB) when flags'
  echo '/var/lib/yard/log/yardd.log yard:yard 600 7 10240 * JN'
  echo '/var/lib/yard-review/log/review-worker.log yard-review:yard-review 600 7 10240 * JN'
  echo '/var/lib/yard-review-run/log/review-runner.log yard-review-run:yard-review-run 600 7 10240 * JN'
  for role in $roles; do
    echo "/var/lib/yard-role-$role/log/role.log yard-role-$role:yard-role-$role 600 7 10240 * JN"
  done
  for role in $fibers; do
    echo "/var/lib/yard-role-$role/log/fiber-hub.log yard-role-$role:yard-role-$role 600 7 10240 * JN"
  done
} > "$tmp/newsyslog.conf"
put "$tmp/newsyslog.conf" /etc/newsyslog.d/yard-home.conf
echo 'install-services.sh: installed; no services started'
