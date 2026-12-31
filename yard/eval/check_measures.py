#!/usr/bin/env python3
"""The local check's measures, from a copy of yard's store (ci-throughput.md section 7).

  check_measures.py --db yard.db [--days 7] [--log-root DIR]

Measure 5, the scoped tests' miss rate per unique head: of the heads a local
check passed, those whose CI then failed a test for good (`cache.suspect`,
which already leaves out flakes and Mac-only failures), split by whether the
check chose the failed test. A test was chosen when the passing check's log
ran it (a libtest line `test <name> ... `) or chose every test
(`local-check: chose all`). A head whose log cannot be read counts as unknown.

Measure 6, the whole local check's time per host, and its parts: every check
job's wall time (`ended_at - started_at`), and the `local-check: <part> ok|failed
<N>s` and `local-check: total ...` lines the tracked lane check writes to its log.
Historical logs in the same format remain readable.

A job's log is the path the store holds; --log-root reads each from that
directory by its file name instead, for a store copied off its host. Prints
JSON. Standard library only.
"""
import argparse
import json
import os
import re
import sqlite3
import statistics
import sys
import time

PART = re.compile(r"^local-check: (\S+) (ok|failed) (\d+)s")
CHOSE_ALL = "local-check: chose all"
APP_TESTS = ("live_tests::",)


def _read_log(path, log_root):
    if not path:
        return None
    if log_root:
        path = os.path.join(log_root, os.path.basename(path))
    try:
        with open(path, errors="replace") as f:
            return f.read()
    except OSError:
        return None


def _spread(values):
    if not values:
        return None
    return {"n": len(values), "median": statistics.median(values), "max": max(values)}


def _events(db, name, since_ms):
    rows = db.execute(
        "SELECT ticket_id, payload FROM events WHERE name = ? AND at >= ? ORDER BY seq", [name, since_ms]
    )
    for ticket, payload in rows:
        try:
            yield ticket, json.loads(payload)
        except ValueError:
            continue


def chosen(log, test):
    """Whether the check whose log is `log` chose `test`."""
    if re.search(r"^test %s \.\.\. " % re.escape(test), log, re.M):
        return True
    # `all` is every test of yard's crates; the app is its own workspace,
    # run only by its own parts, so `all` says nothing of its live tests.
    return CHOSE_ALL in log.splitlines() and not test.startswith(APP_TESTS)


def miss_rate(db, since_ms, log_root=None):
    """Measure 5."""
    passed = set()
    for _, payload in _events(db, "check.done", since_ms):
        if payload.get("commit"):
            passed.add(payload["commit"])
    # One head is one commit: tickets that check the same commit are one.
    heads = {}
    for ticket, payload in _events(db, "cache.suspect", since_ms):
        commit, job, tests = payload.get("commit"), payload.get("job"), payload.get("tests") or []
        head = heads.get(commit)
        if head is None:
            head = heads[commit] = {"ticket": ticket, "commit": commit, "job": job, "tests": [], "logs": []}
        head["tests"] += [t for t in tests if t not in head["tests"]]
        row = db.execute("SELECT log FROM jobs WHERE id = ?", [job]).fetchone()
        log = _read_log(row[0] if row else None, log_root)
        if log is not None:
            head["logs"].append(log)
    for head in heads.values():
        logs = head.pop("logs")
        if not logs:
            head["unknown"] = True
        else:
            head["chosen"] = [t for t in head["tests"] if any(chosen(log, t) for log in logs)]
            head["missed"] = [t for t in head["tests"] if t not in head["chosen"]]
    heads = list(heads.values())
    known = [h for h in heads if "unknown" not in h]
    missed = [h for h in known if h["missed"]]
    return {
        "heads_passed": len(passed),
        "heads_failed_ci": len(heads),
        "heads_caught_by_choice": len([h for h in known if not h["missed"]]),
        "heads_missed": len(missed),
        "heads_unknown": len(heads) - len(known),
        "miss_rate": round(len(missed) / len(known), 3) if known else None,
        "heads": heads,
    }


def check_time(db, since_ms, log_root=None):
    """Measure 6."""
    rows = db.execute(
        """SELECT runs.host, jobs.started_at, jobs.ended_at, jobs.log FROM jobs
           JOIN runs ON runs.id = jobs.run_id
           WHERE jobs.kind = 'check' AND jobs.ended_at IS NOT NULL AND jobs.started_at >= ?
           ORDER BY jobs.id""",
        [since_ms],
    )
    hosts = {}
    for host, started, ended, path in rows:
        h = hosts.setdefault(host, {"wall": [], "total": [], "parts": {}})
        h["wall"].append((ended - started) / 1000.0)
        log = _read_log(path, log_root)
        for line in (log or "").splitlines():
            m = PART.match(line)
            if not m:
                continue
            name, secs = m.group(1), int(m.group(3))
            if name == "total":
                h["total"].append(secs)
            else:
                h["parts"].setdefault(name, []).append(secs)
    return {
        host: {
            "check_secs": _spread(h["wall"]),
            "local_check_total_secs": _spread(h["total"]),
            "parts_secs": {name: _spread(v) for name, v in sorted(h["parts"].items())},
        }
        for host, h in sorted(hosts.items())
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--db", required=True, help="a copy of yard's store")
    ap.add_argument("--days", type=float, default=7, help="the window, back from --now-ms; 0 for all")
    ap.add_argument("--now-ms", type=int, help="the window's end, ms since the epoch (default now)")
    ap.add_argument("--log-root", help="read each job's log from this directory, by file name")
    args = ap.parse_args(argv)
    now = args.now_ms if args.now_ms is not None else int(time.time() * 1000)
    since = 0 if args.days <= 0 else now - int(args.days * 86400 * 1000)
    db = sqlite3.connect("file:%s?mode=ro" % args.db, uri=True)
    out = {
        "scoped_miss_rate": miss_rate(db, since, args.log_root),
        "check_time": check_time(db, since, args.log_root),
    }
    json.dump(out, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
