#!/bin/bash
# Builds for the iPhone simulator, wraps the binary in target/ios/Yard.app (signed ad hoc) and
# runs it on a simulator: UDID=<id> if given, else the iPhone named $SIM_NAME (default "iPhone 17",
# the one simulator the Mac keeps), else a booted iPhone, else the first available one.
# NO_GUI=1 leaves the Simulator window closed.
# PROFILE=release makes an optimised build; PAGE_VIEWER=1 enables the inspection-only viewer.
# Arguments go to the simulator app.
set -euo pipefail
cd "$(dirname "$0")"
TARGET=aarch64-apple-ios-sim
if ! rustup target list --installed | grep -qx "$TARGET"; then
  echo "The Rust target $TARGET is missing. Add it with: rustup target add $TARGET" >&2
  exit 1
fi
if [ -z "${UDID:-}" ]; then
  UDID=$(xcrun simctl list -j devices available | python3 -c '
import json, sys
devices = [d for ds in json.load(sys.stdin)["devices"].values() for d in ds if d["name"].startswith("iPhone")]
named = [d for d in devices if d["name"] == sys.argv[1]]
booted = [d for d in devices if d["state"] == "Booted"]
print((named or booted or devices or [{"udid": ""}])[0]["udid"])' "${SIM_NAME:-iPhone 17}")
fi
if [ -z "$UDID" ]; then
  echo "No iPhone simulator is available. Add one in Xcode, under Settings, Components." >&2
  exit 1
fi
export IPHONEOS_DEPLOYMENT_TARGET=15.0
PROFILE=${PROFILE:-debug}
args=(--target "$TARGET")
if [ "$PROFILE" = release ]; then args+=(--release); fi
if [ "${PAGE_VIEWER:-0}" = 1 ]; then args+=(--features page-viewer); fi
cargo build "${args[@]}"
# The commit About shows, as install.py writes it.
COMMIT=$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)
[ -z "$(git status --porcelain -- . 2>/dev/null)" ] || COMMIT="$COMMIT with changes"
APP=target/ios/Yard.app
rm -rf "$APP"
mkdir -p "$APP"
cp "${CARGO_TARGET_DIR:-target}/$TARGET/$PROFILE/yard-app" "$APP/yard-app"
cat > "$APP/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleName</key><string>Yard</string>
  <key>CFBundleDisplayName</key><string>Yard</string>
  <key>CFBundleIdentifier</key><string>dev.yard.app</string>
  <key>CFBundleExecutable</key><string>yard-app</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>YardCommit</key><string>$COMMIT</string>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>MinimumOSVersion</key><string>15.0</string>
  <key>CADisableMinimumFrameDurationOnPhone</key><true/>
  <key>UIDeviceFamily</key><array><integer>1</integer></array>
  <key>UILaunchScreen</key><dict/>
  <!-- Without it the iOS 26 simulator shows a black screen. -->
  <key>UIApplicationSceneManifest</key><dict><key>UIApplicationSupportsMultipleScenes</key><false/></dict>
  <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>
  <key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationPortrait</string></array>
</dict></plist>
PLIST
python3 install.py icon simulator "$APP"
codesign --force --sign - "$APP" >/dev/null
xcrun simctl boot "$UDID" 2>/dev/null || true
xcrun simctl bootstatus "$UDID" -b >/dev/null
[ "${NO_GUI:-0}" = 1 ] || open -a Simulator --args -CurrentDeviceUDID "$UDID" || true
xcrun simctl install "$UDID" "$APP"
xcrun simctl terminate "$UDID" dev.yard.app >/dev/null 2>&1 || true
xcrun simctl launch "$UDID" dev.yard.app "$@"
echo "Running on simulator $UDID"
