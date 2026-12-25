#!/usr/bin/env bash
# Linux release packaging. Rune builds the formats; only missing metadata and icon sizes
# are added here (yard/docs/design/app.md, Install). No installation or privilege changes.
set -euo pipefail
cd "$(dirname "$0")"
missing=()
build_tools=()
if [[ ${1:-} != --binary ]]; then
    # Do not accidentally raise the supported distro floor when the lane upgrades libc.
    build_tools=(zig cargo-zigbuild)
fi
for tool in cargo rustc git python3 dpkg-deb tar pkg-config cc "${build_tools[@]}"; do
    command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
done
if ((${#missing[@]})); then
    printf 'Missing prerequisites: %s\n' "${missing[*]}" >&2
    exit 1
fi
[[ $(uname -s) == Linux ]] || { echo 'Linux packaging needs Linux.' >&2; exit 1; }
case $(uname -m) in
    x86_64) arch=x86_64;;
    aarch64|arm64) arch=aarch64;;
    *) echo 'Supported processors: x86-64 and ARM64.' >&2; exit 1;;
esac
rev=$(cat package-linux-rune-rev)
python3 - "$rev" <<'PY'
import re, sys
from pathlib import Path
pins = set(re.findall(r'git = "https://github.com/anomalyco/rune", rev = "([0-9a-f]+)"', Path('Cargo.toml').read_text()))
if pins != {sys.argv[1]}:
    sys.exit('Packager commit differs from the app Rune commit; run bump-rune.py.')
PY
out="${YARD_PACKAGE_OUT:-$PWD/target/package-linux}"
tools="$PWD/target/package-linux-tools"
mkdir -p "$out" "$tools"
# cargo install builds exactly crates/rune-cli at the app's pin, not a PATH rune.
cargo install --git https://github.com/anomalyco/rune --rev "$rev" --locked \
    --root "$tools" rune-cli
if [[ ${1:-} == --binary ]]; then
    [[ $# == 2 && -f $2 ]] || { echo 'Usage: package-linux.sh [--binary FILE]' >&2; exit 1; }
    binary=$(realpath "$2")
else
    [[ $# == 0 ]] || { echo 'Usage: package-linux.sh [--binary FILE]' >&2; exit 1; }
    cargo zigbuild --locked --release --bin yard-app --target "$arch-unknown-linux-gnu.2.39"
    binary="${CARGO_TARGET_DIR:-$PWD/target}/$arch-unknown-linux-gnu/release/yard-app"
fi
# Keep Rune's raw artifacts separate: its receipt describes those, not our enriched files.
raw=$(mktemp -d "$out/.rune.XXXXXX")
trap 'rm -rf "$raw"' EXIT
"$tools/bin/rune" bundle --bin yard-app --bin-path "$binary" --name Yard \
    --id dev.yard.app --icon icon/linux/256.png --format deb,tar-gz --out-dir "$raw"
debs=("$raw"/*.deb)
dpkg-deb --raw-extract "${debs[0]}" "$raw/stage"
for size in 16 24 32 48 64 128 256 512; do
    dest="$raw/stage/usr/share/icons/hicolor/${size}x${size}/apps"
    mkdir -p "$dest"
    cp "icon/linux/$size.png" "$dest/dev.yard.app.png"
done
python3 - "$raw/stage/DEBIAN/control" <<'PY'
import re, sys
from pathlib import Path
p = Path(sys.argv[1])
s = p.read_text()
size = sum(f.stat().st_size for f in (p.parent.parent / 'usr').rglob('*') if f.is_file())
s = re.sub(r'^Installed-Size: .*$', f'Installed-Size: {(size + 1023) // 1024}', s, flags=re.M)
s += 'Depends: libc6 (>= 2.39), libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, mesa-vulkan-drivers\n'
s += 'Recommends: fonts-noto-cjk, fonts-noto-color-emoji\n'
p.write_text(s)
PY
# Both formats carry exactly the same usr/ tree; Debian alone carries package metadata.
dpkg-deb --root-owner-group --build "$raw/stage" "$out/$(basename "${debs[0]}")"
version=$(dpkg-deb -f "${debs[0]}" Version)
prefix="yard-app-$version-linux-$arch"
archive="$out/$prefix.tar.gz"
mkdir "$raw/$prefix"
cp -a "$raw/stage/usr" "$raw/$prefix/"
tar --owner=0 --group=0 -czf "$archive" -C "$raw" "$prefix"
printf 'Packages (%s):\n' "$arch"
ls -lh "$out/$(basename "${debs[0]}")" "$archive"
