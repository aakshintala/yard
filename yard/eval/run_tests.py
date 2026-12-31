#!/usr/bin/env python3
"""Run each eval test file in its own process, with bounded parallelism."""
import concurrent.futures
import os
from pathlib import Path
import re
import subprocess
import sys
import time


def run_file(path):
    start = time.monotonic()
    try:
        result = subprocess.run(
            [sys.executable, "-m", "unittest", "discover", "-s", str(path.parent),
             "-p", path.name], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace",
        )
    except OSError as error:
        return path.name, 0, time.monotonic() - start, False, str(error)
    match = re.search(r"^Ran (\d+) tests? in [\d.]+s$", result.stdout, re.MULTILINE)
    count = int(match.group(1)) if match else 0
    return path.name, count, time.monotonic() - start, result.returncode == 0 and count > 0, result.stdout


def main():
    directory = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent
    files = sorted(directory.glob("test_*.py"))
    if not files:
        print("No test files found in %s; total: 0 tests" % directory, file=sys.stderr)
        return 1
    # Respect a Linux affinity restriction when one exists; macOS has no such API.
    try:
        cores = len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        cores = os.cpu_count() or 1
    total = 0
    failed = False
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(4, cores))) as pool:
        for name, count, seconds, ok, output in pool.map(run_file, files):
            total += count
            print("%s: %s, %d tests, %.2fs" % (name, "ok" if ok else "FAILED", count, seconds), flush=True)
            if not ok:
                failed = True
                print("--- %s output ---\n%s\n--- end %s ---" % (name, output, name), flush=True)
    print("Total: %d tests" % total)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
