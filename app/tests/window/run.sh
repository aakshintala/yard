#!/usr/bin/env bash
# Drags both boundaries in a real window, with Rune's `--window-script`, then opens the app
# again on the widths it kept. Mac only: it opens a window, and needs a debug build.
#
#   cargo build && bash tests/window/run.sh
#
# The window is 1200 x 800 points, the left column 300 and the thread 440 at first.
#
# First run, `drag.json`: the left column 300 -> 250, to its least (180) and its greatest (340);
# then the thread, from 440 to its greatest (1200 - 340 - 320 = 540), to its least (460) and to 490.
# Second run, `relaunch.json`, a new process on the same settings: the left column from 340
# -> 290 and the thread from 490 -> 520, so both started where the first run left them.
#
# A replay's clock starts at the window's first frame and cannot wait, so the script does not
# guess how long the app takes to load: the driver waits for the server to answer, polls the kept
# widths for each step's result, and runs a replay again from the same settings when it stops
# because the list or the thread had not drawn yet ("no element").
#
# `serve.py` beside it is a console on plain HTTP that serves the fixtures. Run by hand on the Mac;
# it is not part of `cargo test`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
app="$here/../../target/debug/yard-app"
work="$(mktemp -d)"
prefs="$work/dev.yard.app/prefs.json"
port=$((20000 + RANDOM % 20000))
python3 "$here/serve.py" "$port" &
server=$!
running=""
cleanup() {
  [ -z "$running" ] || kill "$running" 2>/dev/null || true
  kill "$server" 2>/dev/null || true
  wait "$server" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

# Wait for the console to answer: any status will do.
ready=0
for _ in $(seq 1 50); do
  if curl -s -o /dev/null "http://127.0.0.1:$port/"; then ready=1; break; fi
  sleep 0.2
done
[ "$ready" = 1 ] || { echo "FAIL: the console did not answer"; exit 1; }

mkdir -p "$work/dev.yard.app"
cat > "$prefs" <<JSON
{"origin": "http://127.0.0.1:$port", "window": {"position": [100, 100], "size": [2400, 1600], "scale": 2.0, "maximized": false, "full_screen": false}}
JSON
widths() { python3 -c "import json,sys; p=json.load(open(sys.argv[1])); print(p.get('width:left'), p.get('width:thread'))" "$prefs" 2>/dev/null || true; }

# One run of a replay. After each step it waits for the kept widths to be the ones given, in
# order. The app stays open when a replay ends: stop the one started here. Returns 2 when the
# script found no element yet (not ready), 1 on any other failure.
run_once() {
  local name=$1 want ticks rc=0
  shift
  local log="$work/$name.log"
  RUNE_PREFS_DIR="$work" "$app" --window-script "$here/$name.json" > "$log" 2>&1 &
  running=$!
  for want in "$@"; do
    ticks=0
    until [ "$(widths)" = "$want" ]; do
      if grep -q "^rune-script-error.*no element" "$log"; then rc=2; break 2; fi
      if grep -q "^rune-script-error" "$log"; then
        echo "FAIL: the $name replay: $(grep '^rune-script-error' "$log")"; rc=1; break 2
      fi
      if grep -q "^rune-script-done" "$log" && [ "$(widths)" != "$want" ]; then
        echo "FAIL: the $name replay ended with the kept widths $(widths), not $want"; rc=1; break 2
      fi
      ticks=$((ticks + 1))
      if [ "$ticks" -gt 150 ]; then
        echo "FAIL: the $name replay: the kept widths are $(widths), not $want after 30 seconds"; rc=1; break 2
      fi
      sleep 0.2
    done
  done
  if [ "$rc" = 0 ]; then
    ticks=0
    until grep -q "^rune-script-\(done\|error\)" "$log"; do
      ticks=$((ticks + 1))
      [ "$ticks" -le 150 ] || { echo "FAIL: the $name replay did not finish"; rc=1; break; }
      sleep 0.2
    done
    grep -q "^rune-script-done" "$log" || { [ "$rc" != 0 ] || echo "FAIL: the $name replay: $(grep '^rune-script-error' "$log")"; rc=1; }
  fi
  kill "$running" 2>/dev/null || true
  wait "$running" 2>/dev/null || true
  running=""
  return "$rc"
}

# A replay with its expected widths, run again from the same settings while it is not ready.
replay() {
  local name=$1 attempt rc
  cp "$prefs" "$work/before.json"
  for attempt in 1 2 3; do
    rc=0
    run_once "$@" || rc=$?
    [ "$rc" = 2 ] || break
    echo "retry: the $name replay found nothing drawn yet (attempt $attempt)"
    cp "$work/before.json" "$prefs"
  done
  [ "$rc" = 0 ] || { [ "$rc" = 1 ] || echo "FAIL: the $name replay: $(grep '^rune-script-error' "$work/$name.log")"; exit 1; }
}

replay drag "250.0 None" "180.0 None" "340.0 None" "340.0 540.0" "340.0 460.0" "340.0 490.0"
replay relaunch "290.0 490.0" "290.0 520.0"
echo "ok: both boundaries dragged to both limits in a real window and kept"
