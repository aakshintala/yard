#!/bin/bash
# Run from a logged-in Mac screen. Writes only the requested report and Cargo build output.
# No installation, signing credentials, app preferences or ordinary Yard session is used.
set -euo pipefail
if [ "$#" -ne 1 ]; then
    echo 'Usage: bash app/measure-viewer-mac.sh <report-file>' >&2
    exit 2
fi
# Resolve the destination before changing directory; require its parent to exist.
report="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
cd "$(dirname "$0")"
exec >"$report" 2>&1
printf 'Page viewer release measurement\n'
printf 'Device: '; sysctl -n hw.model
sw_vers
printf 'Commit: '; git rev-parse HEAD
printf '\n'
ulimit -n 61440
if ! /usr/local/bin/yard slot run -- sh -c 'cargo build --locked --release --features page-viewer --bin yard-app && target=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '\''import json,sys; print(json.load(sys.stdin)["target_directory"])'\'') && mkdir -p target/page-viewer-measure && cp "$target/release/yard-app" target/page-viewer-measure/yard-app'; then
    echo 'All figures unavailable: release build failed (see above).'
    exit 1
fi
# The slot may build in a shared target directory; its command copies the result here.
python3 - "$(pwd)/target/page-viewer-measure/yard-app" <<'PY'
import os
import subprocess
import sys
import time

binary = sys.argv[1]
print('\nMethod: separate release viewer processes, sampled after 15 seconds each.', flush=True)
print('RSS is process resident memory, not a presented-page or GPU allocation measure.', flush=True)
print('First draw written.json: unmeasured; no reliable presentation observer.', flush=True)
print('First draw spending.json: unmeasured; no reliable presentation observer.', flush=True)
print('Slowest frame scrolling ten pages: unmeasured; no frame-presentation trace.', flush=True)
print('100 ms and no-dropped-frame targets: not established.', flush=True)


def run(count, start=0):
    env = os.environ.copy()
    env['YARD_PAGE_COUNT'] = str(count)
    env['YARD_PAGE_START'] = str(start)
    # The explicit viewer route returns before ordinary preferences, sign-in or end logging.
    process = subprocess.Popen([binary, '--show-page-samples'], env=env,
                               stdout=sys.stdout, stderr=sys.stderr)
    try:
        time.sleep(15)
        if process.poll() is not None:
            print(f'count={count}, sample={start}: unavailable; viewer exited {process.returncode}', flush=True)
            return None
        result = subprocess.run(['ps', '-o', 'rss=', '-p', str(process.pid)],
                                capture_output=True, text=True, check=True)
        rss = int(result.stdout.strip())
        print(f'count={count}, sample={start}: RSS {rss} KiB; presentation not verified', flush=True)
        return rss
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f'count={count}, sample={start}: unavailable: {error}', flush=True)
        return None
    finally:
        # Stop only this script's inspection process, never the owner's running app.
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


try:
    # Open each bundled sample independently as well as the zero/ten-page comparison.
    run(1, 0)
    run(1, 1)
    empty = run(0)
    ten = run(10)
    if empty is not None and ten is not None:
        print(f'Ten minus zero RSS: {ten - empty} KiB (not proof of presented pages).')
    else:
        print('Ten minus zero RSS: unavailable; one or both processes could not be sampled.')
    print('30 MB presented-page memory target: not established.')
except OSError as error:
    print(f'Viewer launch unavailable: {error}')
    sys.exit(1)
PY
