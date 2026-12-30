#!/bin/bash
# Builds the Mac app, wraps it in target/Yard.app (signed ad hoc, for this Mac only) and opens it.
# PROFILE=release builds the release app; PAGE_VIEWER=1 enables its inspection-only viewer.
# Arguments go to the app.
set -euo pipefail
cd "$(dirname "$0")"
PROFILE="${PROFILE:-debug}"
args=()
if [ "$PROFILE" = release ]; then args+=(--release); fi
if [ "${PAGE_VIEWER:-0}" = 1 ]; then args+=(--features page-viewer); fi
cargo build ${args[@]+"${args[@]}"}
# The commit About shows, as install.py writes it.
COMMIT=$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)
[ -z "$(git status --porcelain -- . 2>/dev/null)" ] || COMMIT="$COMMIT with changes"
APP=target/Yard.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "${CARGO_TARGET_DIR:-target}/$PROFILE/yard-app" "$APP/Contents/MacOS/yard-app"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Yard</string>
  <key>CFBundleDisplayName</key><string>Yard</string>
  <key>CFBundleIdentifier</key><string>dev.yard.app</string>
  <key>CFBundleExecutable</key><string>yard-app</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>YardCommit</key><string>$COMMIT</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
python3 install.py icon mac "$APP"
codesign --force --sign - "$APP" >/dev/null
if [ "${PAGE_VIEWER:-0}" = 1 ]; then
    open -n --env "YARD_PAGE_COUNT=${YARD_PAGE_COUNT:-2}" "$APP" --args "$@"
else
    open "$APP" --args "$@"
fi
