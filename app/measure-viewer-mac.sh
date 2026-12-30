#!/bin/bash
# Run from a logged-in Mac screen. Writes only the requested report and Cargo build output.
# No installation, signing credentials, app preferences or ordinary Yard session is used.
set -euo pipefail
if [ "$#" -ne 1 ]; then
    echo 'Usage: bash app/measure-viewer-mac.sh <report-file>' >&2
    exit 2
fi
report="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
cd "$(dirname "$0")"
exec >"$report" 2>&1
printf 'Page viewer release measurement\n'
printf 'Device: '; sysctl -n hw.model
sw_vers
printf 'Commit: '; git rev-parse HEAD
printf '\n'
ulimit -n 61440
# An absolute destination survives slot_copy: ignored output is not copied back.
viewer_dir="$(pwd)/target/page-viewer-measure"
build=(sh -c 'cargo build --locked --release --features page-viewer --bin yard-app && target=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '\''import json,sys; print(json.load(sys.stdin)["target_directory"])'\'') && mkdir -p "$1" && cp "$target/release/yard-app" "$1/yard-app"' sh "$viewer_dir")
# The chief has no job token and builds directly. Lane jobs must hold a build slot.
if [ -n "${YARD_JOB:-}" ]; then
    build=(/usr/local/bin/yard slot run -- "${build[@]}")
fi
if ! "${build[@]}"; then
    echo 'All figures unavailable: release build failed (see above).'
    exit 1
fi
# Prevent Python bytecode cache writes outside the requested report and build output.
PYTHONDONTWRITEBYTECODE=1 python3 measure_viewer_mac.py "$viewer_dir/yard-app"
