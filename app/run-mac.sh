#!/bin/bash
# Builds the Mac app, wraps it in target/Yard.app (signed ad hoc, for this Mac only) and opens it.
# PROFILE=release builds the release app. Arguments go to the app.
set -euo pipefail
cd "$(dirname "$0")"
PROFILE="${PROFILE:-debug}"
if [ "$PROFILE" = release ]; then cargo build --release; else cargo build; fi
# The commit About shows, as install.py writes it.
COMMIT=$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)
[ -z "$(git status --porcelain -- . 2>/dev/null)" ] || COMMIT="$COMMIT with changes"
APP=target/Yard.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "target/$PROFILE/yard-app" "$APP/Contents/MacOS/yard-app"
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
python3 install.py icon mac "$APP" "target/$PROFILE/render-icon"
codesign --force --sign - "$APP" >/dev/null
open "$APP" --args "$@"
