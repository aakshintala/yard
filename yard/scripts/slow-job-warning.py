#!/usr/bin/env python3
"""Warns when a CI job is near its time limit (t-1530).

The last step of `check` and `check-macos` in .github/workflows/yard.yml runs
this. Past 80% of the job's `timeout-minutes`, it prints a GitHub warning with
the job's time and the ten slowest tests of nextest's JUnit report, so growth
is seen before the limit cancels a job. It never fails the job.
"""

import argparse
import time
import xml.etree.ElementTree as ElementTree

SHARE = 0.8
SLOWEST = 10


def slowest(path):
    """The report's slowest tests, a line each; why none, when there is none."""
    try:
        root = ElementTree.parse(path).getroot()
        tests = [
            (float(case.get("time", "0")), f"{suite.get('name')} {case.get('name')}")
            for suite in root.iter("testsuite")
            for case in suite.iter("testcase")
        ]
    except (OSError, ValueError, ElementTree.ParseError):
        return ["no test report: the tests did not finish"]
    tests.sort(reverse=True)
    return [f"{seconds:.0f}s {name}" for seconds, name in tests[:SLOWEST]] or [
        "no test ran"
    ]


def clock(seconds):
    return f"{int(seconds) // 60}m{int(seconds) % 60:02d}s"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--started", type=int, required=True, help="epoch seconds")
    parser.add_argument("--limit-minutes", type=int, required=True)
    parser.add_argument("--junit", required=True)
    args = parser.parse_args()
    took = time.time() - args.started
    if took <= SHARE * args.limit_minutes * 60:
        print(f"the job took {clock(took)} of its {args.limit_minutes} minutes")
        return
    lines = [
        f"the job took {clock(took)}, over 80% of its {args.limit_minutes}-minute limit.",
        "Slowest tests:",
        *slowest(args.junit),
    ]
    # A workflow command is one line: GitHub reads %0A as a line break.
    message = "%0A".join(line.replace("%", "%25") for line in lines)
    print(f"::warning title=Slow job::{message}")


if __name__ == "__main__":
    main()
