#!/bin/sh
# Check a Mac lane host (deploy/INSTALL.md section 11): the worker and the
# runner run under launchd as their own users, every running job runs as
# yard-lane, and yard-lane cannot read the owner's home or Keychain, the
# worker's token or write its lease. Run it as root, from the owner's account:
#
#   sudo sh deploy/macos/check-lane.sh [<owner>] [--app <clone>] [--worker-config <file>]
#
# <owner> defaults to the user who ran sudo. It needs a running job (with none
# it FAILs, so start one first) and the owner's home and Keychain in place (it
# exits 2 when the home is not a directory). With --app, it also runs the app's
# library tests as yard-lane in <clone> (a lane clone of yard's repo), which
# needs the lane user's toolchain. Prints one line per check, `ok` or `FAIL`,
# and exits 1 on any FAIL.
set -u

owner=${SUDO_USER:-}
app=
worker_config=/etc/yard/worker.toml
while [ $# -gt 0 ]; do
  case $1 in
    --app) app=$2; shift 2 ;;
    --worker-config) worker_config=$2; shift 2 ;;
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
expect() { what=$1; shift; if "$@" >/dev/null 2>&1; then pass "$what"; else fail "$what"; fi; }
# refuse <what> <command...>: the command must fail.
refuse() { what=$1; shift; if "$@" >/dev/null 2>&1; then fail "$what"; else pass "$what"; fi; }
# A job's groups: the runner starts jobs as yard-lane with primary group
# yard-worker (dev.yard.runner.plist), so the probes do too.
as_lane() { sudo -u yard-lane -g yard-worker -H "$@"; }
# refuse_at <what> <path> <command...>: the path must exist, as root sees it,
# and the command must fail. A command that fails on a path that is not there
# shows nothing about access.
refuse_at() {
  what=$1; path=$2; shift 2
  if [ ! -e "$path" ]; then fail "$what (no such path: $path)"; return; fi
  refuse "$what" "$@"
}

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
refuse_at "yard-lane cannot open the owner's login Keychain" "$keychain" as_lane security dump-keychain "$keychain"
if [ -e "$home/.ssh" ]; then
  refuse "yard-lane cannot read the owner's SSH keys" as_lane ls "$home/.ssh"
else
  echo "skip  the owner has no ~/.ssh"
fi

# The worker's files.
refuse_at "yard-lane cannot read the worker token" /var/lib/yard-worker/worker.token as_lane cat /var/lib/yard-worker/worker.token
refuse_at "yard-lane cannot write the worker's directory (the lease)" /var/lib/yard-worker as_lane touch /var/lib/yard-worker/probe
expect "yard-worker reads the lanes disk's free space" sudo -u yard-worker df /var/lib/yard-lane/worktrees
refuse "yard-worker cannot list the lane clones" sudo -u yard-worker ls /var/lib/yard-lane/clones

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
      /var/lib/yard-lane/.local/bin/fiber hub status --json) || return 1
    running=$(printf '%s\n' "$status" | plutil -extract running raw -expect bool -o - -) || return 1
    [ "$running" = true ]
  }
  expect "Fiber hub answers as yard-lane at ~/.fiber/run/hub" hub_answers
fi

if [ -n "$app" ]; then
  expect "cargo test --locked --lib passes in app/ as yard-lane" \
    as_lane sh -c 'cd "$1/app" && PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin" TMPDIR="$HOME/tmp" cargo test --locked --lib' sh "$app"
fi

exit $failed
