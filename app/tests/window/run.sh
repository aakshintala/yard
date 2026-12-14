#!/usr/bin/env bash
# Drags both boundaries in a real window, with Rune's `--window-script`, then opens the app
# again on the widths it kept. Mac only: it opens a window, and needs a debug build.
#
#   cargo build && bash tests/window/run.sh
#
# The window is 1200 x 800 points. First run: the left column 300 -> 250 and the thread 460 ->
# 560. Second run, a new process on the same settings: 250 -> 200, and the thread dragged past
# its limit stops where the channel keeps 320 (1200 - 200 - 320 = 680).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
app="$here/../../target/debug/yard-app"
work="$(mktemp -d)"
port=$((20000 + RANDOM % 20000))
python3 "$here/serve.py" "$port" &
server=$!
trap 'kill "$server"; wait "$server" 2>/dev/null; rm -rf "$work"' EXIT
mkdir -p "$work/dev.yard.app"
cat > "$work/dev.yard.app/prefs.json" <<JSON
{"origin": "http://127.0.0.1:$port", "window": {"position": [100, 100], "size": [2400, 1600], "scale": 2.0, "maximized": false, "full_screen": false}}
JSON
sleep 1
widths() { python3 -c "import json,sys; p=json.load(open(sys.argv[1])); print(p.get('width:left'), p.get('width:thread'))" "$work/dev.yard.app/prefs.json"; }
# The app stays open when a replay ends: wait for its last line, then stop the one started here.
replay() {
  RUNE_PREFS_DIR="$work" "$app" --window-script "$here/$1.json" > "$work/$1.log" 2>&1 &
  local pid=$! waited=0
  until grep -q "^rune-script-\(done\|error\)" "$work/$1.log"; do
    [ "$waited" -lt 90 ] || { kill "$pid"; echo "FAIL: the $1 replay did not finish"; exit 1; }
    sleep 1
    waited=$((waited + 1))
  done
  kill "$pid"
  wait "$pid" 2>/dev/null || true
  grep -q "^rune-script-done" "$work/$1.log" || { echo "FAIL: the $1 replay: $(grep '^rune-script-error' "$work/$1.log")"; exit 1; }
}
check() {
  [ "$(widths)" = "$1" ] || { echo "FAIL: after $2 the kept widths are $(widths), not $1"; exit 1; }
}
replay drag
check "250.0 560.0" "the drag"
replay relaunch
check "200.0 680.0" "the relaunch"
echo "ok: both boundaries dragged in a real window and kept"
