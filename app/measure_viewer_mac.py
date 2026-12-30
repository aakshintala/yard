#!/usr/bin/env python3
"""Collect inspection-only viewer frame logs and RSS, without ordinary app access."""
import json
import math
import os
import subprocess
import sys

PREFIX = "yard-page-measure "


def figure(output, event):
    """Missing, malformed or conflicting signals are never a successful measurement."""
    values = []
    for line in output.splitlines():
        if not line.startswith(PREFIX):
            continue
        try:
            value = json.loads(line[len(PREFIX):])
            if not isinstance(value, dict):
                return None
            if value.get("event") != event:
                continue
            ms = value.get("ms")
            if (value.get("signal") != "frame_drawn"
                    or not isinstance(ms, (float, int)) or isinstance(ms, bool)
                    or not math.isfinite(ms) or ms < 0):
                return None
            if event == "scroll" and (type(value.get("intervals")) is not int
                                      or value["intervals"] <= 0):
                return None
            values.append(ms)
        except (ValueError, TypeError, OverflowError):
            return None
    return values[0] if len(values) == 1 else None


def report(label, ms, target):
    if ms is None:
        print(f"{label}: unmeasured; missing or invalid frame_drawn log.")
    else:
        print(f"{label}: {ms:.3f} ms; target {target:.3f} ms: "
              f"{'hit' if ms <= target else 'miss'} (submission-side callback).")


def run(binary, count, start=0):
    env = os.environ.copy()
    env.update(YARD_PAGE_COUNT=str(count), YARD_PAGE_START=str(start), YARD_PAGE_MEASURE="1")
    process = subprocess.Popen([binary, "--show-page-samples"], env=env,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    rss = None
    output = ""
    try:
        # Drain logs while waiting, so a full pipe cannot stall the frame callbacks.
        try:
            output, _ = process.communicate(timeout=15)
        except subprocess.TimeoutExpired:
            pass
        if process.poll() is not None:
            print(f"count={count}, sample={start}: viewer exited {process.returncode}")
        else:
            result = subprocess.run(["ps", "-o", "rss=", "-p", str(process.pid)],
                                    capture_output=True, text=True, check=True)
            rss = int(result.stdout.strip())
            print(f"count={count}, sample={start}: RSS {rss} KiB")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"count={count}, sample={start}: RSS unavailable: {error}")
    finally:
        # Stop only this run's viewer, never the owner's existing app.
        if process.poll() is None:
            process.terminate()
        try:
            output, _ = process.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            output, _ = process.communicate()
    print(output, end="" if output.endswith("\n") else "\n", flush=True)
    return rss, output


def main(binary):
    print("\nMethod: separate release viewer processes, RSS sampled after 15 seconds each.", flush=True)
    print("First draw includes source loading, validation, view creation, layout and draw/submission")
    print("up to Rune on_frame_drawn, excluding process launch and GPU prewarm. Not scanout time.")
    print("Scroll: ten alternating samples, top to bottom, half a viewport per drawn frame;")
    print("60 Hz poll requests. Slowest successive drawn-callback interval includes scheduling.")
    print("The 16.667 ms comparison is a 60 Hz budget, not proof of zero physical dropped frames.")
    print("RSS is process resident memory, not a GPU allocation measure.", flush=True)
    for start, name in enumerate(("written.json", "spending.json")):
        _, output = run(binary, 1, start)
        report(f"First draw {name}", figure(output, "first_draw"), 100.0)
    empty, empty_output = run(binary, 0)
    ten, ten_output = run(binary, 10)
    report("Slowest frame scrolling ten pages", figure(ten_output, "scroll"), 1000 / 60)
    if (empty is not None and ten is not None
            and figure(empty_output, "first_draw") is not None
            and figure(ten_output, "scroll") is not None):
        delta = ten - empty
        print(f"Ten minus zero RSS: {delta} KiB; 30 MB (decimal) target: "
              f"{'hit' if 0 <= delta * 1024 <= 30_000_000 else 'miss'}.")
        print("Draw/submission callbacks observed; on-screen presentation not verified.")
    else:
        print("Ten minus zero RSS target: unmeasured; missing RSS or completed draw/scroll logs.")


if __name__ == "__main__":
    try:
        main(sys.argv[1])
    except (OSError, IndexError) as error:
        print(f"Viewer measurement unavailable: {error}")
        sys.exit(1)
