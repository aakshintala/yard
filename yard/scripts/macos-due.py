#!/usr/bin/env python3
"""Whether a run of .github/workflows/yard-macos.yml must test its commit.

Writes `due=true` or `due=false` to `GITHUB_OUTPUT`. It is `false` only for a
timed run of a commit that `check-macos` has passed on (`mac_check.verdict`). When GitHub cannot be read, the tests run.
"""

import json
import os
import subprocess
import sys

sys.dont_write_bytecode = True
from mac_check import verdict  # noqa: E402


def passed(repo, commit):
    """Whether `check-macos` has passed on `commit`, and not failed."""
    path = f"repos/{repo}/commits/{commit}/check-runs?check_name=check-macos&filter=all&per_page=100"
    pages = json.loads(subprocess.check_output(["gh", "api", "--paginate", "--slurp", path], timeout=60))
    return verdict([run for page in pages for run in page["check_runs"]]) is True


def main():
    env = os.environ
    due = True
    if env["EVENT"] == "schedule":
        try:
            due = not passed(env["GITHUB_REPOSITORY"], env["GITHUB_SHA"])
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError) as error:
            print(f"::warning::cannot read the commit's check runs, so the tests run: {error}")
    print(f"check-macos due: {due}")
    with open(env["GITHUB_OUTPUT"], "a") as output:
        output.write(f"due={str(due).lower()}\n")


if __name__ == "__main__":
    main()
