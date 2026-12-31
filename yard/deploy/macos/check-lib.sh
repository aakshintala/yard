# What check-lane.sh and check-home.sh share: one `ok` or `FAIL` line per
# check, and the config and account lookups. Sourced, not run; the caller
# sets failed=0 first.
pass() { echo "ok    $1"; }
fail() { echo "FAIL  $1"; failed=1; }
# expect <what> <command...>: the command must succeed. Its output is dropped.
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
# refuse_at <what> <path> <command...>: the path must exist, as root sees it,
# and the command must fail. A command that fails on a path that is not there
# shows nothing about access.
refuse_at() {
  what=$1; path=$2; shift 2
  if [ ! -e "$path" ]; then fail "$what (no such path: $path)"; return; fi
  refuse "$what" "$@"
}
# home_of <account>: its home, whole (a home may hold spaces).
home_of() {
  dscl . -read "/Users/$1" NFSHomeDirectory 2>/dev/null | sed -n '1s/^NFSHomeDirectory: //p'
}
# worker_path <key>: a root-level quoted path key of $worker_config.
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
