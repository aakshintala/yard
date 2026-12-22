#!/bin/sh
# Check a Mac lane host (deploy/INSTALL.md section 11): the worker and the
# runner run under launchd as their own users, every running job runs as
# yard-lane, and yard-lane cannot read the owner's home or Keychain, the
# worker's token or write its lease. Run it as root, from the owner's account:
#
#   sudo sh deploy/macos/check-lane.sh [<owner>] [--app <clone>] [--store <dir>] [--worker-config <file>]
#
# <owner> defaults to the user who ran sudo. It needs a running job (with none
# it FAILs, so start one first) and the owner's home and Keychain in place (it
# exits 2 when the home is not a directory). With --app, it also runs the app's
# library tests as yard-lane in <clone> (a lane clone of yard's repo), which
# needs the lane user's toolchain. Prints one line per check, `ok` or `FAIL`,
# and exits 1 on any FAIL. --store names yardd's config folder: both listing
# it and reading its yard.db must fail, including through private ancestors.
set -u

owner=${SUDO_USER:-}
app=
store=
worker_config=/etc/yard/worker.toml
while [ $# -gt 0 ]; do
  case $1 in
    --app|--store|--worker-config)
      if [ $# -lt 2 ] || [ -z "$2" ]; then echo "$1 needs a value" >&2; exit 2; fi
      case $1 in --app) app=$2 ;; --store) store=$2 ;; --worker-config) worker_config=$2 ;; esac
      shift 2 ;;
    *) owner=$1; shift ;;
  esac
done

if [ "$(id -u)" != 0 ]; then
  echo "check-lane.sh: run as root (sudo sh $0)" >&2
  exit 2
fi
if [ -z "$owner" ] || ! id "$owner" >/dev/null 2>&1; then
  echo "check-lane.sh: name the owner's account: sudo sh $0 <owner>" >&2
  exit 2
fi
# The whole value: a home may hold spaces (`/Volumes/User Homes/owner`).
home=$(dscl . -read "/Users/$owner" NFSHomeDirectory 2>/dev/null | sed -n '1s/^NFSHomeDirectory: //p')
if [ -z "$home" ] || [ ! -d "$home" ]; then
  echo "check-lane.sh: the home of $owner is not a directory (dscl gave: ${home:-nothing}); refusing to probe a path that is not there" >&2
  exit 2
fi

failed=0
pass() { echo "ok    $1"; }
fail() { echo "FAIL  $1"; failed=1; }
# expect <what> <command...>: the command must succeed.
expect() {
  what=$1; shift
  if detail=$("$@" 2>&1 >/dev/null); then pass "$what"; else
    result=$?; fail "$what"; [ "$result" != 125 ] || echo "  $detail"
  fi
}
# refuse <what> <command...>: the command must fail.
refuse() {
  what=$1; shift
  if detail=$("$@" 2>&1 >/dev/null); then result=0; else result=$?; fi
  case $result in 0|125|126|127) fail "$what"; [ "$result" != 125 ] || echo "  $detail" ;; *) pass "$what" ;; esac
}
# A job's groups: the runner starts jobs as yard-lane with primary group
# yard-worker (dev.yard.runner.plist), so the probes do too.
as_lane() {
  # macOS sudoers can deny -g even to root. Drop groups before the uid.
  # Reserve 125 for setup errors, which must never count as confinement.
  groups=$(id -G yard-lane) || { echo 'cannot become yard-lane: id -G failed; groups wanted: unknown; found: unknown' >&2; return 125; }
  perl -e '
    use POSIX ();
    sub same_groups {
      my ($wanted, $found) = @_;
      my %wanted = map { $_ => 1 } @$wanted;
      my %found = map { $_ => 1 } @$found;
      return join(" ", sort { $a <=> $b } keys %wanted) eq
             join(" ", sort { $a <=> $b } keys %found);
    }
    # This mode exercises the exact comparison without changing credentials.
    if (@ARGV && $ARGV[0] eq "--compare") {
      shift @ARGV;
      my ($wanted, $found) = @ARGV;
      exit(same_groups([split / /, $wanted], [split / /, $found]) ? 0 : 1);
    }
    my ($groups, @command) = @ARGV;
    my @wanted;
    my $found = "unknown";
    sub abort_drop {
      my ($reason) = @_;
      print STDERR "cannot become yard-lane: $reason; groups wanted: ",
        (@wanted ? join(" ", @wanted) : "unknown"), "; found: $found\n";
      exit 125;
    }
    my @user = getpwnam("yard-lane");
    my @group = getgrnam("yard-worker");
    @user && @group or abort_drop("account lookup failed: $!");
    my ($uid, $gid) = ($user[2], $group[2]);
    $groups =~ /^\d+(?:\s+\d+)*\s*$/ or abort_drop("invalid group list");
    my %seen;
    @wanted = grep { !$seen{$_}++ } ($gid, split /\s+/, $groups);
    @wanted <= 16 or abort_drop("more than 16 groups");
    defined POSIX::setgid($gid) or abort_drop("setgid: $!");
    # Perl treats the first value as egid and the rest as supplementary groups.
    $! = 0; $) = join(" ", $gid, @wanted); $! and abort_drop("groups: $!");
    defined POSIX::setuid($uid) or abort_drop("setuid: $!");
    # Darwin getgroups(2): read the kernel credentials, not Perl $).
    my $buffer = "\0" x (16 * 4);
    my $count = syscall(79, 16, $buffer);
    $count >= 0 && $count <= 16 or abort_drop("getgroups failed: $!");
    my @found = unpack("L$count", $buffer);
    $found = join(" ", @found);
    $< == $uid && $> == $uid && $( == $gid && same_groups(\@wanted, \@found)
      or abort_drop("credentials do not match");
    $! = 0; $> = 0;
    $> != 0 or abort_drop("can regain uid 0");
    defined POSIX::setgid(0) and abort_drop("can regain gid 0");
    $ENV{HOME} = $user[7];
    exec @command; abort_drop("exec failed: $!");
  ' -- "$groups" "$@"
}
# refuse_at <what> <path> <command...>: the path must exist, as root sees it,
# and the command must fail. A command that fails on a path that is not there
# shows nothing about access.
refuse_at() {
  what=$1; path=$2; shift 2
  if [ ! -e "$path" ]; then fail "$what (no such path: $path)"; return; fi
  refuse "$what" "$@"
}

# Read the root-level quoted path keys used in the installed worker config.
worker_path() {
  perl -e '
    my ($key, $file) = @ARGV;
    open my $fh, "<", $file or exit;
    while (<$fh>) {
      last if /^\s*\[/;
      if (/^\s*\Q$key\E\s*=\s*(["\x27])(.*?)\1\s*(?:#.*)?$/) {
        print "$2\n"; last;
      }
    }
  ' "$1" "$worker_config"
}
clones=$(worker_path clones)
worktrees=$(worker_path worktrees)
clones=${clones:-/var/lib/yard-lane/clones}
worktrees=${worktrees:-/var/lib/yard-lane/worktrees}

# Positive controls must pass before ANY refusal can be trusted.
expect "yard-lane can list its tmp folder" as_lane ls /var/lib/yard-lane/tmp
expect "yard-lane can list its clones" as_lane ls "$clones"
[ "$failed" = 0 ] || exit 1

# The daemons and the users their processes run as.
for label in runner worker; do
  expect "launchd runs dev.yard.$label" launchctl print "system/dev.yard.$label"
done
user_of() { ps -axo user=,command= | awk -v want="$1" '$2 == "/usr/local/bin/yard" && $3 == want { print $1 }' | sort -u; }
[ "$(user_of runner)" = yard-lane ] && pass "yard runner runs as yard-lane" || fail "yard runner runs as yard-lane (got: $(user_of runner | tr '\n' ' '))"
[ "$(user_of worker)" = yard-worker ] && pass "yard worker runs as yard-worker" || fail "yard worker runs as yard-worker (got: $(user_of worker | tr '\n' ' '))"
jobs=$(user_of supervise)
if [ -z "$jobs" ]; then
  fail "a job runs as yard-lane (no job is running: run this again while one runs)"
elif [ "$jobs" = yard-lane ]; then
  pass "every running job (yard supervise) runs as yard-lane"
else
  fail "every running job runs as yard-lane (got: $(echo "$jobs" | tr '\n' ' '))"
fi

# yard-lane's groups: none that reaches the owner's files or admin rights.
for group in staff admin; do
  refuse "yard-lane is not in $group" dseditgroup -o checkmember -m yard-lane "$group"
done

# The owner's home and Keychain.
keychain=$home/Library/Keychains/login.keychain-db
refuse_at "yard-lane cannot list the owner's home ($home)" "$home" as_lane ls "$home"
refuse_at "yard-lane cannot read the owner's login Keychain file" "$keychain" as_lane cat "$keychain"
if [ -e "$home/.ssh" ]; then
  refuse "yard-lane cannot read the owner's SSH keys" as_lane ls "$home/.ssh"
else
  echo "skip  the owner has no ~/.ssh"
fi

# Both commands traverse the parent chain too: a private ancestor suffices.
if [ -n "$store" ]; then
  refuse_at "yard-lane cannot list the owner's store" "$store" as_lane ls "$store"
  refuse_at "yard-lane cannot read the owner's store database" "$store/yard.db" as_lane cat "$store/yard.db"
else
  echo "skip  no --store given"
fi

# The worker's files.
refuse_at "yard-lane cannot read the worker token" /var/lib/yard-worker/worker.token as_lane cat /var/lib/yard-worker/worker.token
refuse_at "yard-lane cannot write the worker's directory (the lease)" /var/lib/yard-worker as_lane touch /var/lib/yard-worker/probe
expect "yard-worker reads the lanes disk's free space" sudo -u yard-worker df "$worktrees"
refuse_at "yard-worker cannot list the lane clones" "$clones" sudo -u yard-worker ls "$clones"

# Check whether the app's pinned toolchain has the iOS target. A missing target
# is a setup failure, not an app compile failure.
check_ios_target() {
  app_root=$1
  channel=$(sed -n 's/^channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$app_root/rust-toolchain.toml" | head -n 1)
  if [ -z "$channel" ]; then
    fail "app pinned toolchain declares a channel"
    return
  fi
  if as_lane sh -c 'PATH="$HOME/.cargo/bin:$PATH" rustup target list --installed --toolchain "$1"' sh "$channel" | grep -Fxq aarch64-apple-ios; then
    pass "app pinned toolchain ($channel) has target aarch64-apple-ios"
  else
    fail "app pinned toolchain ($channel) is missing target aarch64-apple-ios"
  fi
}

# The lane user's credentials file, when there is one: yard-lane's alone.
env_file=/var/lib/yard-lane/.config/yard/harness.env
if [ -e "$env_file" ]; then
  [ "$(stat -f '%Su %Lp' "$env_file")" = "yard-lane 600" ] && pass "harness.env is yard-lane's, mode 0600" || fail "harness.env is yard-lane's, mode 0600 (got: $(stat -f '%Su %Lp' "$env_file"))"
fi

# A usable Fiber hub, not just a socket file or a registered launchd label.
# Read only the top-level refuse_harness string array, allowing line breaks
# and comments. An absent entry means Fiber is allowed. Unrecognized spelling
# never skips the hub probe. The worker itself validates the full TOML.
if [ ! -r "$worker_config" ]; then
  fail "Fiber hub check cannot read worker config ($worker_config)"
elif awk '
  /^[[:space:]]*\[/ && !array { exit }
  /^[[:space:]]*refuse_harness[[:space:]]*=/ {
    sub(/^[^=]*=[[:space:]]*\[/, ""); array=1
  }
  array {
    sub(/#.*/, "")
    items=items $0
    if (index($0, "]")) exit
  }
  END {
    sub(/\].*$/, "", items)
    n=split(items, values, ",")
    for (i=1; i<=n; i++) {
      gsub(/^[[:space:]]+|[[:space:]]+$/, "", values[i])
      if (values[i] == "\"fiber\"" || values[i] == "\047fiber\047") exit 0
    }
    exit 1
  }
' "$worker_config"; then
  echo "skip  Fiber hub (fiber is in refuse_harness)"
else
  # hub status never starts a hub and exits 0 even when none is running.
  # Its bounded socket exchange must report the boolean running=true.
  hub_answers() {
    status=$(as_lane env FIBER_HOME=/var/lib/yard-lane/.fiber \
      /var/lib/yard-lane/.local/bin/fiber hub status --json) || return $?
    running=$(printf '%s\n' "$status" | plutil -extract running raw -expect bool -o - -) || return 1
    [ "$running" = true ]
  }
  expect "Fiber hub answers as yard-lane at ~/.fiber/run/hub" hub_answers
fi

if [ -n "$app" ]; then
  check_ios_target "$app/app"
  expect "cargo test --locked --lib passes in app/ as yard-lane" \
    as_lane sh -c 'cd "$1/app" && PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin" TMPDIR="$HOME/tmp" cargo test --locked --lib' sh "$app"
fi

exit $failed
