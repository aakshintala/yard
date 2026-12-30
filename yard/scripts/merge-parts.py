#!/usr/bin/env python3
"""Joins the test reports of a split CI run into one (t-2306).

The suite runs in parts, each on a machine of its own (`tests` in
.github/workflows/yard.yml). This reads what they uploaded, under PARTS: the
full test list `build` made (`binaries.json`) and each part's `junit.xml`. It
writes both to OUT, as one job running the whole suite would have, for yardd's
`yard/ci` verdict (docs/design/ci-throughput.md, section 1, "The split").

Each of the COUNT parts must have left its `junit.xml` and `outcome`, the
part's `job.status` and run attempt as its last steps saw them, and a part that
did not succeed must have a failed test in its own report: else another part's
known failure would be all yardd reads, and forgive the broken part. A failed
part's report from an attempt before ATTEMPT is stale, since a rerun of the
failed jobs ran that part again. Each such part is named, nothing is written
and the script exits 1, which fails yardd's verdict on the missing artifact. So
does a missing list.

With every part's report there, every test the list says runs must have exactly
one result. One with none, one with two and a result the list does not have are
each a problem: the script prints it and exits 1. A failing exit alone would not
reach yardd's verdict, which reads the report, so each is also written into the
list as a binary with a test to run and no result, which the verdict fails by
name.

A failed test is no problem here: its own part is already red. Its name is
also printed in libtest's format so the counted join's log names failures.

Usage: merge-parts.py PARTS OUT COUNT ATTEMPT [PREFIX]
PREFIX defaults to yard-part; app.yml supplies app-part.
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


def read_part(folder, attempt):
    """The part's report, or why its results cannot be trusted."""
    try:
        report = ElementTree.parse(folder / "junit.xml").getroot()
        status, ran = (folder / "outcome").read_text().split()
    except FileNotFoundError as error:
        return None, f"uploaded no {Path(error.filename).name}"
    except (OSError, ValueError, ElementTree.ParseError) as error:
        return None, f"left a report that cannot be read: {error}"
    if status == "success":
        return report, None
    if ran != attempt:
        return None, f"has only the report of attempt {ran}, which ended {status}"
    failed = any(
        case.find("failure") is not None or case.find("error") is not None
        for case in report.iter("testcase")
    )
    if status != "failure" or not failed:
        return None, f"ended {status} with no failed test that explains it"
    return report, None


def main():
    if len(sys.argv) not in (5, 6):
        print("usage: merge-parts.py PARTS OUT COUNT ATTEMPT [PREFIX]", file=sys.stderr)
        return 2
    parts, out = Path(sys.argv[1]), Path(sys.argv[2])
    part_count, attempt = int(sys.argv[3]), sys.argv[4]
    prefix = sys.argv[5] if len(sys.argv) == 6 else "yard-part"
    part_job, build_job = ("app-tests", "app-build") if prefix == "app-part" else ("tests", "build")
    # Searched for, not looked up: the download gives each artifact a folder of
    # its own, but a lone one none.
    lists = sorted(parts.rglob("binaries.json"))
    if len(lists) != 1:
        print(f"merge-parts: error: {len(lists)} test lists, not one: `{build_job}` failed")
        return 1
    listing = json.loads(lists[0].read_text())
    expected = expected_tests(listing)

    problems, reports = [], []
    broken = False
    for number in range(1, part_count + 1):
        report, why = read_part(parts / f"{prefix}-{number}", attempt)
        if why:
            print(f"merge-parts: error: {part_job} ({number}) {why}")
            broken = True
        else:
            reports.append(report)
            for case in report.iter("testcase"):
                if case.find("failure") is not None or case.find("error") is not None:
                    print(f"test {case.get('name')} ... FAILED")
    if broken:
        return 1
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
    print(f"merge-parts: {sum(results.values())} results from {part_count} parts, {len(expected)} tests listed")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
