#!/usr/bin/env python3
"""Run isolated ordinary-app copies and collect the Mac footprint method's snapshots."""

import os
from pathlib import Path
import re
import statistics
import shutil
import subprocess
import sys
import tempfile
import time

from measure_app_report import figures, summary

TIMINGS = ["startup.first_frame", "startup.home_content"]
for screen in ("home", "channel", "thread", "direct", "system"):
    for visit in ("first", "again"):
        for point in ("first_frame", "content"):
            TIMINGS.append(f"{screen}.{visit}.{point}")
for screen in ("channel", "thread"):
    for stat in ("median_ms", "p95_ms", "slowest_ms", "over_16_7"):
        TIMINGS.append(f"{screen}.scroll.{stat}")


def command(args, timeout=90):
    try:
        result = subprocess.run(args, capture_output=True, text=True, timeout=timeout, check=False)
        return result.stdout if result.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def wait_for(process, path, text, timeout=45):
    """A missing callback or state confirmation is unavailable, including a locked screen."""
    end = time.monotonic() + timeout
    while time.monotonic() < end and process.poll() is None:
        if text in path.read_text(errors="replace"):
            return True
        time.sleep(0.25)
    return False


def sample(pid):
    """Step 3 outputs; absent tools or failed commands are explicitly unavailable."""
    results = {}
    for name, args in (
        ("footprint", ["footprint", "-p", str(pid)]),
        ("vmmap", ["vmmap", "--summary", str(pid)]),
        ("heap", ["heap", "-s", str(pid)]),
        ("ps", ["ps", "-o", "rss,%cpu,time", "-p", str(pid)]),
        ("top", ["top", "-l", "31", "-s", "2", "-pid", str(pid),
                 "-stats", "pid,cpu,power,idlew,mem,threads"]),
    ):
        results[name] = command(args)
    return results


def resource_values(outputs, pid):
    """Parse only complete, labelled snapshots; do not turn failed samples into zero."""
    values = {"footprint_kib": None, "cpu_percent": None, "energy_impact": None}
    footprint = outputs.get("footprint") or ""
    found = re.findall(r"^\s*phys_footprint:\s*(\d+(?:\.\d+)?)\s+(B|KB|MB|GB)\s*$", footprint, re.M)
    if len(found) == 1:
        number, unit = found[0]
        values["footprint_kib"] = float(number) * {"B": 1 / 1024, "KB": 1, "MB": 1024, "GB": 1024**2}[unit]
    top = outputs.get("top") or ""
    rows = []
    pattern = re.compile(r"^\s*" + re.escape(str(pid)) + r"\s+(\d+(?:\.\d+)?)\s+(\d+(?:\.\d+)?)\s+")
    for line in top.splitlines():
        match = pattern.match(line)
        if match:
            rows.append((float(match[1]), float(match[2])))
    if len(rows) == 31:
        values["cpu_percent"] = statistics.mean(row[0] for row in rows[1:])
        values["energy_impact"] = statistics.mean(row[1] for row in rows[1:])
    return values


def timing_lines(text):
    """Keep per-run scroll failures alongside the timing figures."""
    return [line for line in text.splitlines()
            if line.startswith(("yard-app-measure ", "yard-app-scroll-unmeasured "))]


def missing_scroll_lines(text):
    """Name unavailable scrolls even if the app stopped before its driver reported."""
    lines = timing_lines(text)
    parsed = figures(text, TIMINGS)
    missing = []
    for label in ("channel", "thread"):
        if any(line.startswith(f"yard-app-scroll-unmeasured {label}:") for line in lines):
            continue
        names = [f"{label}.scroll.{stat}" for stat in ("median_ms", "p95_ms", "slowest_ms", "over_16_7")]
        if any(parsed[name] is None for name in names):
            missing.append(f"yard-app-scroll-unmeasured {label}: missing or invalid scroll output; run may not have finished")
    return missing


def measure(binary, seed, state, index):
    with tempfile.TemporaryDirectory(prefix="yard-app-measure-") as folder:
        root = Path(folder)
        data = root / "data"
        data.mkdir()
        if seed:
            shutil.copyfile(seed, data / "prefs.json")
        log = root / "app.log"
        args = [binary, "--data-dir", str(data), "--measure-app"]
        if state != "open":
            args += ["--measure-state", state]
        print(f"\n--- {state} run {index} ---", flush=True)
        with log.open("w") as output:
            # The app also keeps temporary share folders under TMPDIR. Isolate those too.
            env = os.environ.copy()
            env["TMPDIR"] = str(root)
            env["RUNE_PREFS_DIR"] = str(root / "rune-prefs")
            process = subprocess.Popen(args, stdout=output, stderr=subprocess.STDOUT, env=env)
            try:
                ready = wait_for(process, log, '"figure":"startup.first_frame"')
                if ready and state == "open":
                    # Wait for navigation and scrolling to finish, but do not substitute a
                    # timer for any missing timing line. No Home usually means no console.
                    if wait_for(process, log, '"figure":"startup.home_content"', timeout=45):
                        if not wait_for(process, log, "yard-app-measure-finished", timeout=300):
                            print("Navigation/scrolling incomplete: missing figures are unmeasured.")
                    else:
                        print("Home unavailable: navigation and scrolling are unmeasured.")
                if ready and state != "open":
                    ready = wait_for(process, log, f"yard-app: measuring {state}")
                    if ready and f"yard-app: measuring {state}: unavailable" in log.read_text(errors="replace"):
                        ready = False
                if ready:
                    # Let initial reads and the transition settle, as footprint step 3 says.
                    time.sleep(60)
                    outputs = sample(process.pid) if process.poll() is None else {}
                else:
                    outputs = {}
                    print("State unmeasured: no drawn frame or state confirmation; screen may be locked.")
                for label in ("footprint", "vmmap", "heap", "ps", "top"):
                    print(f"\n{label}:\n{outputs.get(label) or 'unmeasured'}")
            finally:
                # Only this exact child, never a name lookup or a pre-existing copy.
                if process.poll() is None:
                    process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        text = log.read_text(errors="replace")
        print("\nTiming lines:")
        for line in timing_lines(text):
            print(line)
        if state == "open":
            for line in missing_scroll_lines(text):
                print(line)
        return figures(text, TIMINGS), resource_values(outputs, process.pid)


def main(binary, seed):
    print("Submission-side frame callbacks, not verified display scanout. Missing/invalid is unmeasured.", flush=True)
    print("Seed: supplied scratch preferences" if seed else "Seed: empty scratch preferences; no console configured.")
    timing_runs = []
    resources = {}
    for state in ("open", "hidden", "minimised", "scrolling"):
        resources[state] = []
        for index in range(1, 6):
            timings, result = measure(binary, seed, state, index)
            resources[state].append(result)
            if state == "open":
                timing_runs.append(timings)
    print("\nTiming summary (median and slowest of five runs; milliseconds except counts):")
    for name in TIMINGS:
        value = summary(timing_runs, name)
        if value is None:
            print(f"{name}: unmeasured")
        else:
            print(f"{name}: median {value[0]:.3f}, slowest {value[1]:.3f}")
    print("\nResources (median and slowest of five runs; CPU and energy are 30-sample means):")
    for state, runs in resources.items():
        for name in ("footprint_kib", "cpu_percent", "energy_impact"):
            value = summary(runs, name)
            result = "unmeasured" if value is None else f"median {value[0]:.3f}, slowest {value[1]:.3f}"
            print(f"{state}.{name}: {result}")
    print("Step 3 snapshots above include vmmap, heap and ps; top's first sample was discarded.")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("expected binary and seed preferences (possibly empty)")
    main(sys.argv[1], sys.argv[2])
