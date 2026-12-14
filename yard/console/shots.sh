#!/usr/bin/env bash
# Screenshots of the console on its fixtures and of docs/design/console-sketch.html,
# at 1440, 900 and 390 wide, for a reviewer to compare side by side. Not run by CI.
#   bash console/shots.sh [out-dir]     (default: a new temp directory)
# Uses headless Chrome or Chromium when one is installed, and says so when none is.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
out="${1:-$(mktemp -d "${TMPDIR:-/tmp}/console-shots.XXXXXX")}"
mkdir -p "$out"

chrome=""
for c in "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
         "/Applications/Chromium.app/Contents/MacOS/Chromium" \
         google-chrome google-chrome-stable chromium chromium-browser; do
  if [ -x "$c" ] || command -v "$c" >/dev/null 2>&1; then chrome="$c"; break; fi
done
if [ -z "$chrome" ]; then
  echo "shots.sh: no headless Chrome or Chromium found, so no screenshots were taken"
  exit 0
fi

# A local static server for console/ and docs/, so the page loads its fixtures and fonts from its own origin.
# Headless Chrome's window is never narrower than 500 px, so frame.html shows each page in a frame of the exact size.
# &click=<selector> presses that control in the page once it is drawn, to open a menu before the shot.
site="$(mktemp -d "${TMPDIR:-/tmp}/console-shots-site.XXXXXX")"
ln -s "$here" "$site/console"
ln -s "$root/docs" "$site/docs"
cat > "$site/frame.html" <<'HTML'
<!doctype html><style>body { margin: 0; } iframe { border: 0; display: block; }</style><iframe id="f"></iframe>
<script>
const q = new URLSearchParams(location.search), f = document.getElementById("f");
f.style.width = q.get("w") + "px"; f.style.height = q.get("h") + "px"; f.src = q.get("src");
const sel = q.get("click");
if (sel) f.addEventListener("load", function press(n = 0) {
  const b = f.contentDocument.querySelector(sel);
  if (b) b.click(); else if (n < 60) setTimeout(() => press(n + 1), 50);
});
</script>
HTML
port="$(python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
python3 -I -m http.server "$port" --bind 127.0.0.1 --directory "$site" >/dev/null 2>&1 &
server=$!
profile="$(mktemp -d "${TMPDIR:-/tmp}/console-shots-profile.XXXXXX")"
trap 'kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; rm -rf "$profile" "$site"' EXIT
for _ in $(seq 50); do
  curl -sf "http://127.0.0.1:$port/console/index.html" >/dev/null && break
  sleep 0.1
done

shot() {   # name path width height [selector to press] [dark|light]
  scheme=()
  if [ "${6:-}" = dark ]; then scheme=(--force-dark-mode --blink-settings=preferredColorScheme=0); fi   # prefers-color-scheme: dark
  if [ "${6:-}" = light ]; then scheme=(--blink-settings=preferredColorScheme=1); fi   # prefers-color-scheme: light, whatever the host uses
  src="$(python3 -I -c 'import sys, urllib.parse as u; print(u.quote(sys.argv[1], safe=""))' "$2")"
  frame="http://127.0.0.1:$port/frame.html?w=$3&h=$4&src=$src"
  if [ -n "${5:-}" ]; then frame="$frame&click=$(python3 -I -c 'import sys, urllib.parse as u; print(u.quote(sys.argv[1], safe=""))' "$5")"; fi
  "$chrome" --headless=new --disable-gpu --hide-scrollbars --no-first-run --user-data-dir="$profile" ${scheme[@]+"${scheme[@]}"} \
    --window-size="$3,$4" --virtual-time-budget=3000 --screenshot="$out/$1-$3.png" "$frame" >/dev/null 2>&1
}
for size in 1440x900 900x900 390x844; do
  w="${size%x*}" h="${size#*x}"
  shot console "/console/index.html?fixtures=1#needs/topic/10" "$w" "$h"
  shot sketch "/docs/design/console-sketch.html" "$w" "$h"
done
# The phone's thread and its rows (console-api.md ticket 28): a question with its answer buttons in the card, and the role list.
shot question "/console/index.html?fixtures=1#needs/topic/1" 390 844
shot roles "/console/index.html?fixtures=1#general/new/thread" 390 844 '[data-menu="role"]'
# A thread with a grey tick, a blue tick and the activity line, tall enough to hold its foot.
shot thread "/console/index.html?fixtures=1#w/fiber-cutover/topic/30" 390 3200
# One layout for every post (ticket 33): a thread at 390px, light and dark, with a question owed (topic 10) and one answered (topic 30).
shot thread-light "/console/index.html?fixtures=1#needs/topic/10" 390 3200
shot thread-dark "/console/index.html?fixtures=1#needs/topic/10" 390 3200 "" dark
shot answered-dark "/console/index.html?fixtures=1#w/fiber-cutover/topic/30" 390 3200 "" dark
# A channel as a chat (ticket 31): one entry per thread in started order with day lines, opened at the newest, light and dark.
shot channel-light "/console/index.html?fixtures=1#w/identities" 390 844
shot channel-dark "/console/index.html?fixtures=1#w/identities" 390 844 "" dark
# Files on a post (console-api.md ticket 44): post 12 of topic 10 holds two images and a PDF's row, at 390px.
shot files "/console/index.html?fixtures=1#needs/topic/10" 390 3200
# The permission card (console-api.md ticket 35): waiting, denied with a note, and expired, at 390px.
shot perm-waiting "/console/index.html?fixtures=1#needs/topic/100" 390 1400
shot perm-denied "/console/index.html?fixtures=1#needs/topic/102" 390 844
shot perm-expired "/console/index.html?fixtures=1#needs/topic/104" 390 844
# Four weights of the face (ticket t-499): a channel and the ticket page at 1280px, light and dark.
for mode in light dark; do
  shot "weights-channel-$mode" "/console/index.html?fixtures=1#w/identities" 1280 900 "" "$mode"
  shot "weights-ticket-$mode" "/console/index.html?fixtures=1#needs/t/t-33" 1280 900 "" "$mode"
done
# The left column as home (ticket 30, t-279): Inbox, Channels, Direct and the Yard section at 1280px, light and dark.
for mode in light dark; do
  shot "column-$mode" "/console/index.html?fixtures=1#inbox" 1280 900 "" "$mode"
done
# The thread beside its channel (console-api.md ticket 61): a channel at 1440px with no thread, with a thread, and with the thread by itself.
shot channel-alone "/console/index.html?fixtures=1#w/identities" 1440 900
shot channel-thread "/console/index.html?fixtures=1#w/identities/topic/10" 1440 900
shot thread-solo "/console/index.html?fixtures=1#w/identities/topic/10?solo=1" 1440 900
echo "shots.sh: wrote $(ls "$out"/*.png | wc -l | tr -d ' ') screenshots to $out"
# A question's card (console-cards.md, Cards in the page): owed at 1440, 900 and 390 wide, then answered at 390.
for size in 1440x900 900x900 390x844; do
  shot "card-${size%x*}" "/console/index.html?fixtures=1#needs/topic/45" "${size%x*}" "${size#*x}"
done
shot card-tall "/console/index.html?fixtures=1#needs/topic/45" 390 2000
shot card-answered "/console/index.html?fixtures=1#needs/topic/40" 390 1400
