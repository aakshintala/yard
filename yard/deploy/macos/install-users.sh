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

# The home setup validates its entire plan before the existing lane setup can
# mutate anything. The argument-free path deliberately keeps its old order.
home_mode=false
roles=''
if [ "$#" -gt 0 ]; then
  while [ "$#" -gt 0 ]; do
    case $1 in
      --home) home_mode=true; shift ;;
      --role)
        if [ "$#" -lt 2 ]; then echo 'install-users.sh: --role needs a name' >&2; exit 1; fi
        role=$2
        case $role in
          ''|*[!abcdefghijklmnopqrstuvwxyz0123456789_-]*|owner|admin|all|yardd)
            echo "install-users.sh: invalid role name: $role" >&2; exit 1 ;;
        esac
        if [ "${#role}" -gt 64 ]; then echo "install-users.sh: invalid role name: $role" >&2; exit 1; fi
        case " $roles " in *" $role "*) ;; *) roles="$roles $role" ;; esac
        shift 2 ;;
      *) echo "install-users.sh: unknown argument: $1" >&2; exit 1 ;;
    esac
  done
  if [ "$home_mode" != true ]; then echo 'install-users.sh: --role needs --home' >&2; exit 1; fi
fi

if [ "$home_mode" = true ]; then
  users='yard-worker yard-lane yard yard-review yard-review-run'
  for role in $roles; do users="$users yard-role-$role"; done
  groups="$users yard-clients"
  needed=0
  for user in $users; do
    if dscl . -read "/Users/$user" >/dev/null 2>&1; then
      hidden=$(dscl . -read "/Users/$user" IsHidden 2>/dev/null || :)
      if [ "$hidden" != 'IsHidden: 1' ]; then
        echo "install-users.sh: $user is not hidden; fix: sudo dscl . -create /Users/$user IsHidden 1" >&2
        exit 1
      fi
      for group in staff admin; do
        if dseditgroup -o checkmember -m "$user" "$group" >/dev/null 2>&1; then
          echo "install-users.sh: $user is in $group; fix: sudo dseditgroup -o edit -d $user -t user $group" >&2
          exit 1
        fi
      done
    else
      needed=$((needed + 1))
    fi
  done
  for group in $groups; do
    if ! dscl . -read "/Groups/$group" >/dev/null 2>&1; then needed=$((needed + 1)); fi
  done
  used=$( { dscl . -list /Users UniqueID; dscl . -list /Groups PrimaryGroupID; } | awk '{print $2}')
  available=0
  candidate=450
  while [ "$candidate" -lt 500 ]; do
    if ! printf '%s\n' "$used" | grep -qx "$candidate"; then available=$((available + 1)); fi
    candidate=$((candidate + 1))
  done
  if [ "$available" -lt "$needed" ]; then
    echo "install-users.sh: not enough free ids under 500 (need $needed, have $available)" >&2
    exit 1
  fi
fi

# Check every managed path before changing accounts or folders.
check_folder() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -d "$1" ]; }; then
    echo "install-users.sh: not a directory: $1" >&2
    exit 1
  fi
}
check_folder /var/lib/yard-worker/log
for dir in clones worktrees jobs tmp log .config .config/yard run; do
  check_folder "/var/lib/yard-lane/$dir"
done
if [ "$home_mode" = true ]; then
  for dir in clones worktrees jobs tmp; do
    check_folder "/var/lib/yard-review-run/$dir"
  done
fi

# Create and maintain paths inside an account's home as that account.
account_folder() {
  folder_command='
    set -eu
    user=$1 group=$2 mode=$3 path=$4
    if [ -L "$path" ] || { [ -e "$path" ] && [ ! -d "$path" ]; }; then
      echo "install-users.sh: not a directory: $path" >&2
      exit 1
    fi
    if [ ! -d "$path" ]; then
      mkdir -m "$mode" "$path"
    fi
    if [ "$(stat -f %Su "$path")" != "$user" ]; then
      echo "install-users.sh: wrong owner: $path" >&2
      exit 1
    fi
    if [ "$(stat -f %Sg "$path")" != "$group" ]; then chgrp "$group" "$path"; fi
    if [ "$(stat -f %Lp "$path")" != "${mode#0}" ]; then chmod "$mode" "$path"; fi
  '
  if [ "$1" = "$2" ]; then
    sudo -u "$1" sh -c "$folder_command" sh "$1" "$2" "$3" "$4"
  else
    # Set the socket folder's group before dropping the account's uid.
    perl -e '
      use POSIX ();
      my ($user, $group, @command) = @ARGV;
      my @user = getpwnam($user);
      my @group = getgrnam($group);
      @user && @group or die "install-users.sh: account lookup failed\n";
      my ($uid, $gid) = ($user[2], $group[2]);
      $uid != 0 && $gid != 0 or die "install-users.sh: invalid account ids\n";
      defined POSIX::setgid($gid) or die "install-users.sh: setgid: $!\n";
      $! = 0; $) = "$gid $gid"; $! and die "install-users.sh: groups: $!\n";
      defined POSIX::setuid($uid) or die "install-users.sh: setuid: $!\n";
      my $buffer = "\0" x (16 * 4);
      my $count = syscall(79, 16, $buffer);
      $count >= 0 && $count <= 16 or die "install-users.sh: getgroups: $!\n";
      my @groups = unpack("L$count", $buffer);
      $< == $uid && $> == $uid && $( == $gid &&
        !grep { $_ != $gid } @groups or die "install-users.sh: credentials do not match\n";
      $! = 0; $> = 0;
      $> != 0 or die "install-users.sh: can regain uid 0\n";
      defined POSIX::setgid(0) and die "install-users.sh: can regain gid 0\n";
      exec @command; die "install-users.sh: exec: $!\n";
    ' -- "$1" "$2" sh -c "$folder_command" sh "$1" "$2" "$3" "$4"
  fi
}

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
account_folder yard-worker yard-worker 0700 /var/lib/yard-worker/log
# The lane user's home, 0710 in the worker's group so the worker reads the
# lanes disk's free space and lists nothing (section 2).
install -d -o yard-lane -g yard-worker -m 0710 /var/lib/yard-lane
for dir in clones worktrees jobs tmp log .config .config/yard; do
  account_folder yard-lane yard-lane 0700 "/var/lib/yard-lane/$dir"
done
# The runner's socket directory: /var/run is emptied at boot and launchd makes
# no runtime directory, so it lives in the lane user's home.
account_folder yard-lane yard-worker 0750 /var/lib/yard-lane/run

if [ "$home_mode" = true ]; then
  make_user yard /usr/bin/false /var/lib/yard
  make_user yard-review /usr/bin/false /var/lib/yard-review
  make_user yard-review-run /bin/zsh /var/lib/yard-review-run
  for role in $roles; do make_user "yard-role-$role" /bin/zsh "/var/lib/yard-role-$role"; done
  if ! dscl . -read /Groups/yard-clients >/dev/null 2>&1; then
    gid=$(free_id)
    dscl . -create /Groups/yard-clients
    dscl . -create /Groups/yard-clients PrimaryGroupID "$gid"
    dscl . -create /Groups/yard-clients Password '*'
    dscl . -create /Groups/yard-clients RealName yard-clients
  fi
  for user in yard yard-worker yard-lane yard-review; do
    if ! dseditgroup -o checkmember -m "$user" yard-clients >/dev/null 2>&1; then
      dseditgroup -o edit -a "$user" -t user yard-clients
    fi
  done
  for role in $roles; do
    if ! dseditgroup -o checkmember -m "yard-role-$role" yard-clients >/dev/null 2>&1; then
      dseditgroup -o edit -a "yard-role-$role" -t user yard-clients
    fi
    if ! dseditgroup -o checkmember -m yard "yard-role-$role" >/dev/null 2>&1; then
      dseditgroup -o edit -a yard -t user "yard-role-$role"
    fi
  done
  if ! dseditgroup -o checkmember -m yard yard-worker >/dev/null 2>&1; then
    dseditgroup -o edit -a yard -t user yard-worker
  fi
  if ! dseditgroup -o checkmember -m yard-review yard-review-run >/dev/null 2>&1; then
    dseditgroup -o edit -a yard-review -t user yard-review-run
  fi
  install -d -o yard -g yard -m 0700 /var/lib/yard
  install -d -o yard -g yard-clients -m 0711 /var/lib/yard-run
  install -d -o yard-review -g yard-review -m 0750 /var/lib/yard-review
  install -d -o yard-review-run -g yard-review-run -m 0700 /var/lib/yard-review-run
  for dir in clones worktrees jobs tmp; do
    account_folder yard-review-run yard-review-run 0700 "/var/lib/yard-review-run/$dir"
  done
  if [ -n "$roles" ]; then install -d -o root -g wheel -m 0755 /var/lib/yard-role-run; fi
  for role in $roles; do
    install -d -o "yard-role-$role" -g "yard-role-$role" -m 0700 "/var/lib/yard-role-$role"
    install -d -o "yard-role-$role" -g "yard-role-$role" -m 0750 "/var/lib/yard-role-run/$role"
  done
fi

echo "install-users.sh: yard-worker $(id -u yard-worker), yard-lane $(id -u yard-lane): done"
