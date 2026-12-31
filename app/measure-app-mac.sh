#!/bin/bash
# Build and measure only scratch copies. Never install or stop an existing app.
set -euo pipefail
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo 'Usage: bash app/measure-app-mac.sh <report-file> [seed-prefs.json]' >&2
    exit 2
fi
report="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
seed="${2:-}"
if [ -n "$seed" ]; then
    seed="$(cd "$(dirname "$seed")" && pwd)/$(basename "$seed")"
    [ -f "$seed" ] || { echo 'Seed preferences file not found' >&2; exit 2; }
fi
cd "$(dirname "$0")"
exec >"$report" 2>&1
printf 'Ordinary app release measurement\nDevice: '
sysctl -n hw.model
sw_vers
printf 'Commit: '; git rev-parse HEAD
printf 'Other builds running: unverified; record this with the report.\n'
ulimit -n 61440
out="$(pwd)/target/app-measure"
build=(sh -c 'cargo build --locked --release --bin yard-app && target=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '\''import json,sys; print(json.load(sys.stdin)["target_directory"])'\'') && mkdir -p "$1" && cp "$target/release/yard-app" "$1/yard-app"' sh "$out")
if [ -n "${YARD_JOB:-}" ]; then
    build=(/usr/local/bin/yard slot run -- "${build[@]}")
fi
if ! "${build[@]}"; then
    echo 'All figures unmeasured: release build failed.'
    exit 1
fi
PYTHONDONTWRITEBYTECODE=1 python3 measure_app_runner.py "$out/yard-app" "$seed"
