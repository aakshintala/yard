#!/bin/sh
# Make the Mac's yard users, groups and directories (deploy/INSTALL.md
# section 11), as section 2 and 9 make them on a box: yard-worker holds the
# worker token, yard-lane runs every job, check and git command. Run it as
# root, once, and again after a change: it keeps what already exists and sets
# each path's owner and mode.
#
#   sudo sh deploy/macos/install-users.sh
#
# Both users are hidden, have no password (`*`, so nobody logs in as either)
# and are in no group but their own: neither is in `staff`, so neither enters
# the owner's home (0750, group staff). The lane user gets /bin/zsh, which a
# harness that reads the login shell's environment needs; the worker gets
# /usr/bin/false.
set -eu

if [ "$(id -u)" != 0 ]; then
  echo "install-users.sh: run as root (sudo sh $0)" >&2
  exit 1
fi

# The first id from 450 that no user or group has: macOS keeps ids under 500
# for system accounts and uses some of 300 to 449 itself.
free_id() {
  id=450
  while dscl . -list /Users UniqueID | awk '{print $2}' | grep -qx "$id" ||
    dscl . -list /Groups PrimaryGroupID | awk '{print $2}' | grep -qx "$id"; do
    id=$((id + 1))
  done
  if [ "$id" -ge 500 ]; then
    echo "install-users.sh: no free id under 500" >&2
    exit 1
  fi
  echo "$id"
}

# make_user <name> <shell> <home>: a group of the same name and the user in it.
make_user() {
  name=$1 shell=$2 home=$3
  if ! dscl . -read "/Groups/$name" >/dev/null 2>&1; then
    gid=$(free_id)
    dscl . -create "/Groups/$name"
    dscl . -create "/Groups/$name" PrimaryGroupID "$gid"
    dscl . -create "/Groups/$name" Password '*'
    dscl . -create "/Groups/$name" RealName "$name"
  fi
  gid=$(dscl . -read "/Groups/$name" PrimaryGroupID | awk '{print $2}')
  if ! dscl . -read "/Users/$name" >/dev/null 2>&1; then
    uid=$(free_id)
    dscl . -create "/Users/$name"
    dscl . -create "/Users/$name" UniqueID "$uid"
  fi
  dscl . -create "/Users/$name" PrimaryGroupID "$gid"
  dscl . -create "/Users/$name" UserShell "$shell"
  dscl . -create "/Users/$name" NFSHomeDirectory "$home"
  dscl . -create "/Users/$name" RealName "$name"
  dscl . -create "/Users/$name" Password '*'
  dscl . -create "/Users/$name" IsHidden 1
}

make_user yard-worker /usr/bin/false /var/lib/yard-worker
make_user yard-lane /bin/zsh /var/lib/yard-lane

for group in staff admin; do
  for user in yard-worker yard-lane; do
    if dseditgroup -o checkmember -m "$user" "$group" >/dev/null 2>&1; then
      echo "install-users.sh: $user is in $group; take it out: sudo dseditgroup -o edit -d $user -t user $group" >&2
      exit 1
    fi
  done
done

install -d -o root -g wheel -m 0755 /var/lib /etc/yard
# The worker's home: its token, lease, bare repositories and git config.
install -d -o yard-worker -g yard-worker -m 0750 /var/lib/yard-worker
install -d -o yard-worker -g yard-worker -m 0700 /var/lib/yard-worker/log
# The lane user's home, 0710 in the worker's group so the worker reads the
# lanes disk's free space and lists nothing (section 2).
install -d -o yard-lane -g yard-worker -m 0710 /var/lib/yard-lane
for dir in clones worktrees jobs tmp log .config .config/yard; do
  install -d -o yard-lane -g yard-lane -m 0700 "/var/lib/yard-lane/$dir"
done
# The runner's socket directory: /var/run is emptied at boot and launchd makes
# no runtime directory, so it lives in the lane user's home.
install -d -o yard-lane -g yard-worker -m 0750 /var/lib/yard-lane/run

echo "install-users.sh: yard-worker $(id -u yard-worker), yard-lane $(id -u yard-lane): done"
