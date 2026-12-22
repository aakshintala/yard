#!/bin/sh
# Portable regression tests for the Mac probe logic; no account changes.
set -eu
cd "$(dirname "$0")"
script=check-lane.sh
helpers=$(sed -n '/^failed=0$/,/^# Read the root-level/{ /^# Read the root-level/!p; }' "$script")
eval "$helpers"

# The diagnosis regression: a failed identity setup must not pass a refusal.
# Extract by section, not the old fragile sed line numbers 42,50.
sudo() { return 1; }
# Simulate failure in the replacement privilege-drop mechanism too.
id() { echo '450 452'; }
perl() { echo 'cannot become yard-lane: failed; groups wanted: 450 452; found: 450' >&2; return 125; }
for check in expect refuse; do
  output=$($check 'lane probe' as_lane ls /)
  case $output in *'FAIL  lane probe'*'groups wanted: 450 452; found: 450'*) ;; *) echo "BUG: $check hid setup failure: $output"; exit 1 ;; esac
done
unset -f perl id
# Run the comparison inside the actual Perl probe without switching identities.
probe=$(sed -n "/^  perl -e '/,/^  ' --/{ /^  ' --/q; /^  perl -e '/d; p; }" "$script")
perl -e "$probe" -- --compare '450 452 12' '12 450 452'
if perl -e "$probe" -- --compare '450 452' '450 452 12'; then exit 1; fi
if perl -e "$probe" -- --compare '450 452' '450'; then exit 1; fi
for status in 0 125 126 127; do
  command_status() { return "$status"; }
  output=$(refuse probe command_status)
  case $output in FAIL*) ;; *) exit 1 ;; esac
done
command_status() { return 1; }
[ "$(refuse probe command_status)" = 'ok    probe' ]

# Either broken control stops the script before any refusal is reached.
controls=$(sed -n '/^# Positive controls/,/^# The daemons/{ /^# The daemons/!p; }' "$script")
clones='/configured clones'
for broken in tmp clones; do
  as_lane() { case "$*" in *"$broken"*) return 1 ;; *) return 0 ;; esac; }
  if (failed=0; eval "$controls"; echo 'BUG: continued') > /dev/null; then
    echo "broken $broken control did not stop probes"; exit 1
  fi
done
as_lane() { return 0; }
(failed=0; eval "$controls") >/dev/null

# Read configured paths, preserving spaces and ignoring nested table keys.
parser=$(sed -n '/^worker_path()/,/^clones=/{ /^clones=/!p; }' "$script")
# Redirect only the config filename to a temporary fixture.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
printf '%s\n' 'clones = "/Volumes/Lane Disk/clones" # comment' "worktrees = '/Volumes/Lane Disk/worktrees'" '[other]' 'clones = "wrong"' > "$tmp/worker.toml"
worker_config=$tmp/worker.toml
eval "$parser"
[ "$(worker_path clones)" = '/Volumes/Lane Disk/clones' ]
[ "$(worker_path worktrees)" = '/Volumes/Lane Disk/worktrees' ]
[ -z "$(worker_path missing)" ]
# Absent config keys retain the historical defaults.
paths=$(sed -n '/^clones=$(worker_path clones)/,/^# Positive controls/{ /^# Positive controls/!p; }' "$script")
: > "$tmp/worker.toml"
eval "$paths"
[ "$clones" = /var/lib/yard-lane/clones ]
[ "$worktrees" = /var/lib/yard-lane/worktrees ]

# Store checks cover listing and yard.db, including missing paths and skips.
store_probes=$(sed -n '/^# Both commands traverse/,/^# The worker/{ /^# The worker/!p; }' "$script")
store=
[ "$(eval "$store_probes")" = 'skip  no --store given' ]
store="$tmp/store with spaces"
mkdir "$store"
touch "$store/yard.db"
as_lane() { return 1; }
failed=0; eval "$store_probes" >/dev/null; [ "$failed" = 0 ]
as_lane() { return 0; }
failed=0; eval "$store_probes" >/dev/null; [ "$failed" = 1 ]
rm "$store/yard.db"
as_lane() { return 1; }
failed=0; eval "$store_probes" >/dev/null; [ "$failed" = 1 ]
rmdir "$store"
failed=0; eval "$store_probes" >/dev/null; [ "$failed" = 1 ]
echo 'check-lane regression tests pass'
