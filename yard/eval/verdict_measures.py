#!/usr/bin/env python3
"""The CI verdict's weekly report: measures 1, 2 and 4 of ci-throughput.md section 7.

  verdict_measures.py --db yard.db [--repo NAME] [--days 7] [--before-weeks 4] [--now-ms MS]

Reads a copy of yard's store and prints JSON for the last --days and for the
--before-weeks weeks before it, each with the same fields, so the week can be
read against the four before:

  failed_while_red / failed_while_green  heads (once each, by their last decided
      verdict) that failed with main read red or green
  forgiven_only    of the red ones, heads that failed only tests main fails (they passed)
  other_job        of the red / green ones, heads with a failure on a build, clippy,
      fmt or other job, which is never forgiven
  merged, runs, runner_hours, runs_per_merged, runner_hours_per_merged
  forgiven         tests forgiven by the last verdict of each merged ticket
  masked           `verdict.masked` events

Mirrors Store::verdict_measures (src/store/verdicts.rs), which has the
definitions. Standard library only.
"""
import argparse
import json
import sqlite3
import sys
import time

DAY = 86400 * 1000


def _events(db, name, repo, since, until):
    sql = (
        "SELECT e.ticket_id, e.seq, e.payload FROM events e JOIN tickets t ON t.id = e.ticket_id "
        "WHERE e.name = ? AND e.at >= ? AND e.at < ?"
    )
    args = [name, since, until]
    if repo:
        sql += " AND t.repo = ?"
        args.append(repo)
    for ticket, seq, payload in db.execute(sql + " ORDER BY e.seq", args):
        try:
            yield ticket, seq, json.loads(payload)
        except ValueError:
            continue


def _nonempty(value):
    return bool(value)


def measures(db, repo, since, until):
    out = dict.fromkeys(
        ["failed_while_red", "forgiven_only", "other_job", "failed_while_green", "other_job_green"], 0
    )
    heads = {}
    for _, _, p in _events(db, "verdict.posted", repo, since, until):
        if p.get("state") != "pending" and isinstance(p.get("head"), str):
            heads[p["head"]] = p
    for p in heads.values():
        failures = p.get("failures") or {}
        other = _nonempty(failures.get("other"))
        failed = _nonempty(failures.get("tests")) or other
        if not failed or p.get("main_commit") is None:
            continue
        red = p["main_red"] if isinstance(p.get("main_red"), bool) else _nonempty(p.get("main_failing"))
        if red:
            out["failed_while_red"] += 1
            if other:
                out["other_job"] += 1
            elif p.get("state") == "success":
                out["forgiven_only"] += 1
        else:
            out["failed_while_green"] += 1
            if other:
                out["other_job_green"] += 1
    merged = runs_n = seconds_n = forgiven = 0
    for ticket, merged_at, _ in _events(db, "merge.done", repo, since, until):
        merged += 1
        runs, seconds, last = set(), {}, None
        rows = db.execute(
            "SELECT payload FROM events WHERE ticket_id = ? AND name = 'verdict.posted' AND seq < ? ORDER BY seq",
            [ticket, merged_at],
        )
        for (payload,) in rows:
            try:
                p = json.loads(payload)
            except ValueError:
                continue
            runs.update(json.dumps(r) for r in p.get("runs") or [])
            for entry in p.get("runner_seconds") or []:
                seconds[(entry[0], entry[1])] = entry[2]
            last = p
        runs_n += len(runs)
        seconds_n += sum(seconds.values())
        if last and last.get("state") == "success":
            forgiven += len(last.get("forgiven") or [])
    out.update(merged=merged, runs=runs_n, runner_hours=round(seconds_n / 3600, 3), forgiven=forgiven)
    out["masked"] = sum(1 for _ in _events(db, "verdict.masked", repo, since, until))
    out["runs_per_merged"] = round(runs_n / merged, 3) if merged else None
    out["runner_hours_per_merged"] = round(seconds_n / 3600 / merged, 3) if merged else None
    return out


def report(db, repo, now, days, before_weeks):
    since = now - int(days * DAY)
    before_since = since - int(before_weeks * 7 * DAY)
    return {
        "window": {"since": since, "until": now},
        "week": measures(db, repo, since, now),
        "before": {"weeks": before_weeks, "since": before_since, "until": since, **measures(db, repo, before_since, since)},
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--db", required=True, help="a copy of yard's store")
    ap.add_argument("--repo", help="one repo's tickets (default all)")
    ap.add_argument("--days", type=float, default=7, help="the report's window, back from --now-ms")
    ap.add_argument("--before-weeks", type=int, default=4, help="the weeks before the window to compare with")
    ap.add_argument("--now-ms", type=int, help="the window's end, ms since the epoch (default now)")
    args = ap.parse_args(argv)
    now = args.now_ms if args.now_ms is not None else int(time.time() * 1000)
    db = sqlite3.connect("file:%s?mode=ro" % args.db, uri=True)
    json.dump(report(db, args.repo, now, args.days, args.before_weeks), sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
