#!/usr/bin/env python3
"""Whether `check-macos` passed on a commit (deploy/INSTALL.md, section 1).

`mac_check.py <owner/name> <commit>...` prints the first commit this host may
take, and exits 1 when there is none: a Mac takes only a commit `check-macos`
passed on, any other host every commit it has not failed on.
`scripts/macos-due.py` reads the same verdict.
"""

import json
import platform
import subprocess
import sys


def verdict(runs):
    """`True` passed, `False` failed, `None` neither.

    `runs` is every `check-macos` check run of a commit (`filter=all`). Each
    check suite, one workflow run, counts by its newest attempt that was not
    skipped: a run that skipped the tests says nothing about them.
    """
    newest = {}
    for run in runs:
        if run["name"] == "check-macos" and run["conclusion"] != "skipped":
            suite = run["check_suite"]["id"]
            if suite not in newest or run["id"] > newest[suite]["id"]:
                newest[suite] = run
    ended = [run["conclusion"] for run in newest.values()]
    if any(end not in (None, "success", "neutral") for end in ended):
        return False
    return True if "success" in ended else None


def check_runs(repo, commit):
    """Every `check-macos` check run of `commit`, from every page."""
    runs, page, last = [], 1, False
    while not last:
        url = (f"https://api.github.com/repos/{repo}/commits/{commit}/check-runs"
               f"?check_name=check-macos&filter=all&per_page=100&page={page}")
        answer = json.loads(subprocess.check_output(["curl", "-fsSL", url], timeout=60))
        runs += answer["check_runs"]
        page, last = page + 1, len(answer["check_runs"]) < 100
    return runs


def main(repo, *commits):
    mac = platform.system() == "Darwin"
    for commit in commits:
        passed = verdict(check_runs(repo, commit))
        if passed or (passed is None and not mac):
            print(commit)
            return
        state = "failed" if passed is False else "not passed"
        print(f"check-macos has {state} on {commit}", file=sys.stderr)
    sys.exit("no commit this host may take: `gh workflow run yard-macos.yml --repo "
             f"{repo} --ref main` tests main's newest commit")


if __name__ == "__main__":
    main(*sys.argv[1:])
