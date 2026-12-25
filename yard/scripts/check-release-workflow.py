#!/usr/bin/env python3
"""Guard the independently scheduled main-only release jobs (t-1351).

This intentionally accepts one spelling of the job-level condition, so a
changed condition must be reviewed here too. It is not a general YAML parser.
"""
import re
import sys
from pathlib import Path

CONDITION = "if: github.event_name == 'push' && github.ref == 'refs/heads/main'"


def errors(text):
    lines = text.splitlines()
    try:
        start = lines.index("jobs:") + 1
    except ValueError:
        return ["missing jobs mapping"]
    jobs = {}
    current = None
    for line in lines[start:]:
        if line and not line[0].isspace() and not line.startswith("#"):
            break
        match = re.fullmatch(r"  ([A-Za-z0-9_-]+):\s*(?:#.*)?", line)
        if match:
            current = match.group(1)
            jobs.setdefault(current, []).append([])
        elif current is not None:
            jobs[current][-1].append(line)
    problems = []
    for name in ("release-linux", "release-linux-arm64", "release-macos"):
        blocks = jobs.get(name, [])
        if len(blocks) != 1:
            problems.append(f"expected exactly one {name} job")
            continue
        properties = [line.strip() for line in blocks[0] if re.match(r"^    [^ #]", line)]
        conditions = [line for line in properties if line.startswith("if:")]
        names = [line for line in properties if line.startswith("name:")]
        if conditions != [CONDITION]:
            problems.append(f"{name} must have the push-to-main job condition")
        if names and names != [f"name: {name}"]:
            problems.append(f"{name} must keep its Actions UI name")
    return problems


def main():
    path = Path(sys.argv[1])
    try:
        problems = errors(path.read_text())
    except OSError as error:
        problems = [str(error)]
    for problem in problems:
        print(f"{path}:1: {problem}")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
