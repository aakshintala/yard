#!/usr/bin/env bash
# Builds the web app bundle (index.html, app.js, app_bg.wasm) and prints its size.
# Usage: ./build-web.sh [--quick] [DIR], by default a release bundle in cargo's target directory.
# Needs the wasm32-unknown-unknown target, clang (for `ring`) and the wasm-bindgen command at the
# version in Cargo.lock.
set -euo pipefail

app=$(cd "$(dirname "$0")" && pwd)
mode=release
if [[ ${1:-} == --quick ]]; then
    mode=quick
    shift
fi
if [[ $# -gt 1 || ${1:-} == --* ]]; then
    echo "Usage: $0 [--quick] [DIR]" >&2
    exit 2
fi
out=${1:-}
[[ -z $out || $out == /* ]] || out=$PWD/$out
cd "$app"

want=$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)
have=$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }' || true)
if [[ $have != "$want" ]]; then
    echo "build-web.sh needs wasm-bindgen $want, found ${have:-none}: cargo install wasm-bindgen-cli --version $want --locked" >&2
    exit 1
fi

# Small over fast to build: a browser downloads this before it shows anything.
if [[ $mode == release ]]; then
    export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
    export CARGO_PROFILE_RELEASE_LTO=fat
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
else
    export CARGO_PROFILE_RELEASE_OPT_LEVEL=0
    export CARGO_PROFILE_RELEASE_LTO=false
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
fi
export CARGO_PROFILE_RELEASE_PANIC=abort
export CARGO_PROFILE_RELEASE_DEBUG=0
# The bundle is served to others, so the builder's own directories stay out of its panic messages.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$app=app --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo"

# `--crate-type` here, not in Cargo.toml, so that no other build of the library links a cdylib.
cargo rustc --locked --release --lib --crate-type cdylib --target wasm32-unknown-unknown

target=$(cargo metadata --locked --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
out=${out:-$target/web}
mkdir -p "$out"
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir "$out" --out-name app "$target/wasm32-unknown-unknown/release/yard_app.wasm"

# Rune embeds a cut of Inter and fetches the full faces from beside app.js.
fonts=$(cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown |
    grep -o '"manifest_path":"[^"]*/rune-text-fonts/Cargo.toml"' | cut -d'"' -f4)
faces=(Inter-Regular.ttf Inter-Medium.ttf Inter-SemiBold.ttf)
for face in "${faces[@]}"; do
    cp "${fonts%/Cargo.toml}/assets/web/$face" "$out/$face"
done

cat > "$out/index.html" <<'HTML'
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="color-scheme" content="light dark">
<title>Yard</title>
<link rel="icon" href="data:,">
<style>html,body{margin:0;width:100%;height:100%;overflow:hidden;overscroll-behavior:none;touch-action:pinch-zoom}#status{font:16px system-ui;padding:24px}</style>
<main id="status" aria-live="polite">Loading…</main>
<script type="module" src="./start.js"></script>
</html>
HTML

cat > "$out/start.js" <<'JS'
import init from './app.js';
const status = document.querySelector('#status');
try {
    await init();
    status.remove();
} catch (error) {
    status.textContent = String(error);
    throw error;
}
JS

echo "Bundle in $out (bytes: plain, gzip -9)"
plain_total=0
gzip_total=0
while IFS= read -r file; do
    plain=$(wc -c < "$out/$file")
    gzip -n -9 -c "$out/$file" > "$out/$file.gz"
    packed=$(wc -c < "$out/$file.gz")
    printf '%10d %10d  %s\n' "$plain" "$packed" "$file"
    plain_total=$((plain_total + plain))
    gzip_total=$((gzip_total + packed))
done < <(cd "$out" && { printf '%s\n' index.html start.js app.js app_bg.wasm "${faces[@]}"; [[ ! -d snippets ]] || find snippets -type f ! -name '*.gz' | sort; })
printf '%10d %10d  total\n' "$plain_total" "$gzip_total"
