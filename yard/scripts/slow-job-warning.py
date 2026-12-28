#!/usr/bin/env python3
"""Warns when a CI job is near its time limit (t-1530).

`check` and the jobs a pull request's `check` is split into, in
.github/workflows/yard.yml, and `check-macos` in yard-macos.yml use this two
ways:

- `--run SCRIPT`, as the shell of their steps: runs the step's script with
  `bash -e`, passing its output through and ending with its status. When the
  job crosses 80% of its limit it warns there and then, once a job, so the
  warning is in the log even when the limit then cancels the job mid-step.
  A mark crossed during an action, which has no shell, is warned of by the
  step after it: the workflow limits each action's time so that step is reached.
- With no `--run`, as the last step: warns with the job's whole time.

A warning is GitHub's `::warning`, with the job's time and ten slowest tests:
the ones nextest has printed so far in this step, else those of its JUnit
report. It never fails the job.

The job's environment gives the start (`JOB_STARTED`, epoch seconds) and the
limit (`JOB_LIMIT_MINUTES`). Without them `--run` only runs the script.
"""

import argparse
import os
import re
import select
import signal
import subprocess
import sys
import time
import xml.etree.ElementTree as ElementTree
from pathlib import Path

SHARE = 0.8
SLOWEST = 10
JUNIT = Path(__file__).resolve().parent.parent / "target/nextest/ci/junit.xml"
# nextest's line for a finished test, or for one still running past a minute:
#         PASS [   0.012s] (  3/120) yard::suite restarts::a_test
#         SLOW [> 60.000s] (───────) yard::suite restarts::a_test
TEST_LINE = re.compile(
    r"\s*[A-Z][A-Z0-9 +-]* \[\s*(>?)\s*([0-9.]+)s\] (?:\([^)]*\) )?(\S+ \S+)\s*$"
)


def report_tests(path):
    """Each test of nextest's JUnit report, as (seconds, line)."""
    root = ElementTree.parse(path).getroot()
    return [
        (seconds, f"{seconds:.0f}s {suite.get('name')} {case.get('name')}")
        for suite in root.iter("testsuite")
        for case in suite.iter("testcase")
        for seconds in [float(case.get("time", "0"))]
    ]


def slowest(junit, printed):
    """The slowest tests, a line each; why none, when there is none."""
    tests = list(printed.values())
    if not tests:
        try:
            tests = report_tests(junit)
        except (OSError, ValueError, ElementTree.ParseError):
            return ["no test report: the tests have not finished"]
    tests.sort(reverse=True)
    return [line for _, line in tests[:SLOWEST]] or ["no test ran"]


def note_test(line, printed):
    """Keeps the test nextest's output line names, if it names one."""
    match = TEST_LINE.match(line.decode("utf-8", "replace"))
    if match:
        running, seconds, name = match.groups()
        seconds = float(seconds)
        printed[name] = (seconds, f"{running}{seconds:.0f}s {name}")


def clock(seconds):
    return f"{int(seconds) // 60}m{int(seconds) % 60:02d}s"


def warning(took, limit, tests):
    lines = [
        f"the job took {clock(took)}, over 80% of its {limit}-minute limit.",
        "Slowest tests:",
        *tests,
    ]
    # A workflow command is one line: GitHub reads %0A as a line break.
    message = "%0A".join(line.replace("%", "%25") for line in lines)
    return f"::warning title=Slow job::{message}\n"


def run(script, started, limit, junit, now):
    """Runs a step's script, warning if the job crosses the mark meanwhile."""
    child = subprocess.Popen(
        ["bash", "-e", script], stdout=subprocess.PIPE, stderr=subprocess.STDOUT
    )
    # A cancelled job signals this process alone: the script gets it too.
    for name in (signal.SIGINT, signal.SIGTERM):
        signal.signal(name, lambda number, _: child.send_signal(number))
    # Steps share the marker, so only the first past the mark warns.
    warned = Path(os.environ.get("RUNNER_TEMP", ".")) / "slow-job-warned"
    watching = started is not None and limit is not None and not warned.exists()
    out = sys.stdout.buffer
    source = child.stdout.fileno()
    printed, partial = {}, b""
    ended = False
    while not ended:
        # Read before the output is: what the script printed before the mark
        # is then in the warning.
        exited = child.poll() is not None
        took = now() - started if watching else 0
        if select.select([source], [], [], 1)[0]:
            chunk = os.read(source, 1 << 20)
            ended = not chunk
            # Whole lines only, so a warning always starts a line.
            *lines, partial = (partial + chunk).split(b"\n")
            for line in lines:
                out.write(line + b"\n")
                note_test(line, printed)
            out.flush()
        elif exited:
            # A process the script left behind holds its output open.
            ended = True
        if watching and took > SHARE * limit * 60:
            out.write(warning(took, limit, slowest(junit, printed)).encode())
            out.flush()
            warned.touch()
            watching = False
    out.write(partial)
    out.flush()
    status = child.wait()
    return status if status >= 0 else 128 - status


def number(name):
    value = os.environ.get(name, "")
    return int(value) if value.isdigit() else None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--run", metavar="SCRIPT", help="run this step's script")
    parser.add_argument("--junit", default=JUNIT)
    parser.add_argument(
        "--clock", type=Path, help="a file holding the time now, for tests"
    )
    args = parser.parse_args()
    started, limit = number("JOB_STARTED"), number("JOB_LIMIT_MINUTES")
    now = (lambda: int(args.clock.read_text())) if args.clock else time.time
    if args.run:
        return run(args.run, started, limit, args.junit, now)
    if started is None or limit is None:
        print("no JOB_STARTED or JOB_LIMIT_MINUTES: the job's time is unknown")
        return 0
    took = now() - started
    if took > SHARE * limit * 60:
        print(warning(took, limit, slowest(args.junit, {})), end="")
    else:
        print(f"the job took {clock(took)} of its {limit} minutes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
