#!/usr/bin/env python3
"""Joins the test reports of a split CI run into one (t-2306).

A pull request's suite runs in parts, each on a machine of its own (`tests` in
.github/workflows/yard.yml). This reads what they uploaded, under PARTS: the
full test list `build` made (`binaries.json`) and each part's `junit.xml`. It
writes both to OUT, as one job running the whole suite would have, for yardd's
`yard/ci` verdict (docs/design/ci-throughput.md, section 1, "The split").

Every test the list says runs must have exactly one result. One with none (its
part was cancelled, or uploaded nothing), one with two, a result the list does
not have and a report that cannot be read are each a problem: the script prints
it and exits 1. A failing exit alone would not reach yardd's verdict, which
reads the report, so each problem is also written into the list as a binary
with a test to run and no result, which the verdict fails by name.

With no list there is nothing to hold the results against: it writes nothing
and exits 1, and the verdict fails on the missing artifact.

A failed test is no problem here: its own part is already red.

Usage: merge-parts.py PARTS OUT
"""

import json
import sys
import xml.etree.ElementTree as ElementTree
from collections import Counter
from pathlib import Path

COUNTS = ("tests", "failures", "errors", "disabled", "skipped")


def expected_tests(listing):
    """Every (binary, test) the list says the run's filter leaves in."""
    return {
        (suite.get("binary-id", key), name)
        for key, suite in listing["rust-suites"].items()
        for name, case in suite["testcases"].items()
        if case["filter-match"]["status"] == "matches"
    }


def merge(reports):
    """One report of `reports`, with one suite per binary."""
    merged = ElementTree.Element("testsuites", name="nextest-run")
    suites = {}
    for report in reports:
        for suite in report.iter("testsuite"):
            name = suite.get("name")
            if name not in suites:
                suites[name] = ElementTree.SubElement(merged, "testsuite", name=name)
            suites[name].extend(suite.findall("testcase"))
            for count in COUNTS:
                if suite.get(count) is not None:
                    total = int(suites[name].get(count, "0")) + int(suite.get(count))
                    suites[name].set(count, str(total))
    return merged


def main():
    if len(sys.argv) != 3:
        print("usage: merge-parts.py PARTS OUT", file=sys.stderr)
        return 2
    parts, out = Path(sys.argv[1]), Path(sys.argv[2])
    # Searched for, not looked up: the download gives each artifact a folder of
    # its own, but a lone one none.
    lists = sorted(parts.rglob("binaries.json"))
    if len(lists) != 1:
        print(f"merge-parts: error: {len(lists)} test lists, not one: `build` failed")
        return 1
    listing = json.loads(lists[0].read_text())
    expected = expected_tests(listing)

    problems, reports = [], []
    paths = sorted(parts.rglob("junit.xml"))
    for path in paths:
        try:
            reports.append(ElementTree.parse(path).getroot())
        except (OSError, ElementTree.ParseError) as error:
            problems.append(f"{path.relative_to(parts)} cannot be read: {error}")
    merged = merge(reports)
    results = Counter(
        (suite.get("name"), case.get("name"))
        for suite in merged
        for case in suite
    )
    missing = Counter(binary for binary, _ in expected - results.keys())
    for binary, count in sorted(missing.items()):
        example = min(test for b, test in expected - results.keys() if b == binary)
        problems.append(f"{count} test(s) of {binary} in no part's report, {example} first")
    for (binary, test), count in sorted(results.items()):
        if (binary, test) not in expected:
            problems.append(f"{binary} {test} ran and is not in the test list")
        elif count > 1:
            problems.append(f"{binary} {test} has {count} results")

    for problem in problems:
        print(f"merge-parts: error: {problem}")
        listing["rust-suites"][f"merge-parts: {problem}"] = {
            "testcases": {"every test has one result": {"filter-match": {"status": "matches"}}}
        }
    out.mkdir(parents=True, exist_ok=True)
    ElementTree.ElementTree(merged).write(
        out / "junit.xml", encoding="UTF-8", xml_declaration=True
    )
    (out / "binaries.json").write_text(json.dumps(listing))
    print(f"merge-parts: {results.total()} results from {len(paths)} parts, {len(expected)} tests listed")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
