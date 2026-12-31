#!/usr/bin/env python3
"""The daily harness canary (docs/design/eval.md, "The daily harness canary").

  canary.py run [--driver NAME ...] [--task NAME | --full] [--date YYYY-MM-DD]
                [--turns N] [--max-tokens N] [--deadline-secs N]
                [--series FILE] [--config FILE] [--runner PROGRAM] [--keep]
                [--program-dir DIR] [--lock FILE]
  canary.py role DRIVER [--program FILE] [--deadline-secs N] [--config FILE]
                [--runner PROGRAM] [--program-dir DIR] [--total-secs N]
                [--max-tokens N]
  canary.py report [--days N] [--series FILE] [--config FILE] [--baseline NAME]

`run` gives one small coding task to each driver of yard's harness crate
(claude, fiber, grok, antigravity, pi), one real session per driver, grades the file the
session wrote against the task's hidden cases, and appends one row per
driver to the series file (JSON lines). The day's task rotates by date;
`--full` runs all three. Without `--runner` it builds the harness crate's
`canary_run` example with cargo and runs that; `--program-dir` names a folder
whose `yard` runs the session instead, with nothing built. A lock beside the series file
keeps two runs from overlapping.

Each row's `result` is `ok`, `fail` (the harness broke: no result, an error,
a watchdog, or nothing graded passed) or `unavailable` (a usage limit, a
rate limit or a provider outage). `run` prints one line per driver and exits
1 when any driver failed, naming each; an unavailable driver does not fail
the run. Exit 2 is bad input, 3 another run holding the lock.

`role` is the activation check (role_check.py): whether a role's session
works on one tool, step by step, as JSON. `--total-secs` and `--max-tokens`
limit all its activations together, and `--program-dir` gives the `yard` and
`yardd` to check in place of a build of this checkout.

`report` prints, per task and driver over the last --days days: the latest
score, the score's mean and the latest's delta from it, the latest main
tokens, their mean and delta, and tokens relative to the baseline driver on
the same task. It exits 1 when a driver has no row for a task another
driver ran in the window, naming each pair. Standard library only.
"""
import argparse
import datetime
import fcntl
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import role_check  # noqa: E402  (beside this file; -I leaves it off the path)

HERE = os.path.dirname(os.path.abspath(__file__))
TASKS_DIR = os.path.join(HERE, "canary")
CONFIG = os.path.join(TASKS_DIR, "config.json")

# Read as an outage or a refusal for quota, never as a broken harness.
UNAVAILABLE_TEXT = re.compile(
    r"rate.?limit|quota|usage limit|overloaded|temporarily unavailable|capacity", re.I
)

# Run with -I in the session's directory: loads solution.py and runs each
# case, printing {"passed": n, "total": m, "failed": [...]}.
GRADER = r"""
import importlib.util, json, sys
work, cases = sys.argv[1], json.load(open(sys.argv[2]))
def arg(a):
    return float(a["float"]) if isinstance(a, dict) and "float" in a else a
passed, failed = 0, []
try:
    spec = importlib.util.spec_from_file_location("solution", work + "/solution.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
except BaseException as e:
    print(json.dumps({"passed": 0, "total": len(cases), "failed": ["import: %s" % type(e).__name__]}))
    sys.exit(0)
for i, case in enumerate(cases):
    try:
        got = getattr(mod, case["call"])(*[arg(a) for a in case["args"]])
        ok = "raises" not in case and got == case["want"] and type(got) is type(case["want"])
    except Exception as e:
        ok = type(e).__name__ == case.get("raises")
    if ok:
        passed += 1
    else:
        failed.append(i)
print(json.dumps({"passed": passed, "total": len(cases), "failed": failed}))
"""


def default_series():
    state = os.environ.get("XDG_STATE_HOME") or os.path.join(os.path.expanduser("~"), ".local", "state")
    return os.path.join(state, "yard-canary", "series.jsonl")


def lock_path():
    """One lock for every run on the host, whatever its series file."""
    return os.path.join(os.path.dirname(default_series()), "run.lock")


def load_config(path):
    with open(path) as f:
        return json.load(f)


def day_task(tasks, date):
    """The task of `date`: the tasks in turn, by day number."""
    return tasks[date.toordinal() % len(tasks)]


def build_runner():
    """Build the harness crate's canary_run example; its program's path."""
    out = subprocess.run(
        ["cargo", "build", "-q", "-p", "harness", "--example", "canary_run",
         "--message-format=json-render-diagnostics"],
        cwd=os.path.dirname(HERE), stdout=subprocess.PIPE, text=True,
    )
    if out.returncode != 0:
        raise RuntimeError("cargo build of canary_run exited %d" % out.returncode)
    for line in out.stdout.splitlines():
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if msg.get("reason") == "compiler-artifact" and msg.get("executable") \
                and msg.get("target", {}).get("name") == "canary_run":
            return msg["executable"]
    raise RuntimeError("cargo build named no canary_run program")


def grade(work, task):
    cases = os.path.join(TASKS_DIR, task, "cases.json")
    try:
        out = subprocess.run(
            [sys.executable, "-I", "-c", GRADER, work, cases],
            cwd=work, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=60,
        )
        return json.loads(out.stdout)
    except (subprocess.TimeoutExpired, ValueError):
        with open(cases) as f:
            total = len(json.load(f))
        return {"passed": 0, "total": total, "failed": ["grader timed out or printed no result"]}


def classify(out, graded):
    """`ok`, `fail` or `unavailable`, and why when not ok."""
    if out is None:
        return "fail", "the runner gave no result"
    error = out.get("error") or ""
    status = out.get("api_error_status")
    if out.get("limit") or status == 429 or (status or 0) >= 500 or (
        error and UNAVAILABLE_TEXT.search(error)
    ):
        return "unavailable", error or "provider status %s" % status
    ended = out.get("ended")
    if ended in ("idle", "tool_idle", "timed_out"):
        return "fail", "the run ended by the %s watchdog" % ended
    if ended == "stopped" and not out.get("capped"):
        return "fail", "the run was stopped"
    if ended == "exited" and (out.get("is_error") or not out.get("clean_exit") or error):
        return "fail", error or "the harness exited %s" % out.get("exit_code")
    if out.get("forget_error"):
        return "fail", "the session was not deleted: %s" % out["forget_error"]
    if graded["passed"] == 0:
        return "fail", "no graded case passed"
    return "ok", ""


def run_one(runner, name, driver, task, caps, keep):
    """One driver's session on `task`, by the command `runner`: its series row."""
    with open(os.path.join(TASKS_DIR, task, "task.md")) as f:
        prompt = f.read()
    work = tempfile.mkdtemp(prefix="yard-canary-%s-" % name)
    request = {
        "driver": name, "program": driver["program"], "model": driver["model"],
        "cwd": work, "prompt": prompt, "env": driver.get("env", {}), **caps,
    }
    if driver.get("effort"):
        request["effort"] = driver["effort"]
    started = time.monotonic()
    out, why = None, ""
    try:
        proc = subprocess.run(
            runner, input=json.dumps(request), stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True, timeout=caps["deadline_secs"] + 120,
        )
        if proc.returncode == 0:
            out = json.loads(proc.stdout)
        else:
            why = (proc.stderr.strip().splitlines() or ["exit %d" % proc.returncode])[-1]
    except (OSError, ValueError, subprocess.TimeoutExpired) as e:
        why = str(e)
    graded = grade(work, task)
    result, reason = classify(out, graded)
    reason = reason if out is not None or not why else "%s: %s" % (reason, why)
    if keep or result == "fail":
        print("  %s kept its directory: %s" % (name, work), file=sys.stderr)
    else:
        shutil.rmtree(work, ignore_errors=True)
    o = out or {}
    usage = o.get("usage") or {}
    tokens = {k: usage.get(k, 0) for k in ("input", "output", "cache_read", "cache_write")}
    return {
        "host": socket.gethostname(),
        "driver": name,
        "version": o.get("version"),
        "task": task,
        "model": driver["model"],
        "model_reported": o.get("model"),
        "result": result,
        "reason": reason,
        "score": None if result == "unavailable" else graded["passed"],
        "cases": graded["total"],
        "main_tokens": sum(tokens.values()),
        **tokens,
        "cost_usd": o.get("cost_usd"),
        "cost_estimated": o.get("cost_estimated", False),
        "wall_seconds": round(o.get("wall_seconds", time.monotonic() - started), 1),
        "turns": o.get("turns"),
        "capped": o.get("capped"),
        "failed_attempts": o.get("retries", 0),
        "exit_code": o.get("exit_code"),
    }


def cmd_run(args):
    config = load_config(args.config)
    drivers = config["drivers"]
    names = args.driver or list(drivers)
    unknown = [n for n in names if n not in drivers]
    tasks = config["tasks"]
    if unknown or (args.task and args.task not in tasks):
        print("canary: unknown %s" % ", ".join(unknown or [args.task]), file=sys.stderr)
        return 2
    turns = args.turns if args.turns is not None else config["turns"]
    if not 1 <= turns <= 60:
        print("canary: --turns is 1 to 60", file=sys.stderr)
        return 2
    caps = {
        "max_turns": turns,
        "max_tokens": args.max_tokens or config["max_tokens"],
        "deadline_secs": args.deadline_secs or config["deadline_secs"],
    }
    date = datetime.date.fromisoformat(args.date) if args.date else datetime.datetime.now(datetime.timezone.utc).date()
    run_tasks = tasks if args.full else [args.task or day_task(tasks, date)]
    os.makedirs(os.path.dirname(os.path.abspath(args.series)), exist_ok=True)
    lock_file = os.path.abspath(args.lock)
    os.makedirs(os.path.dirname(lock_file), exist_ok=True)
    lock = open(lock_file, "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("canary: another run holds %s" % lock_file, file=sys.stderr)
        return 3
    if args.program_dir:
        runner = [os.path.join(args.program_dir, "yard"), "canary-run"]
    elif args.runner:
        runner = [args.runner]
    else:
        try:
            runner = [build_runner()]
        except (OSError, RuntimeError) as e:
            print("canary: %s" % e, file=sys.stderr)
            return 2
    failed, cost = [], 0.0
    for task in run_tasks:
        for name in names:
            row = run_one(runner, name, drivers[name], task, caps, args.keep)
            row = {"date": date.isoformat(), **row}
            with open(args.series, "a") as f:
                f.write(json.dumps(row, sort_keys=True) + "\n")
            cost += row["cost_usd"] or 0.0
            shown = "-" if row["score"] is None else row["score"]
            print("%-7s %-14s %-11s %2s/%-2d tokens %-9d $%.4f%s %5.0fs %s" % (
                name, task, row["result"], shown, row["cases"], row["main_tokens"],
                row["cost_usd"] or 0.0, "~" if row["cost_estimated"] else " ",
                row["wall_seconds"], row["reason"]))
            if row["result"] == "fail":
                failed.append("%s on %s: %s" % (name, task, row["reason"]))
    print("cost $%.4f" % cost)
    for line in failed:
        print("FAILED: %s" % line, file=sys.stderr)
    return 1 if failed else 0


def mean(xs):
    return sum(xs) / len(xs) if xs else 0.0


def report(rows, today, days, drivers, baseline):
    """The report's lines and the pairs with no row."""
    since = today - datetime.timedelta(days=days - 1)
    window = [r for r in rows if since.isoformat() <= r["date"] <= today.isoformat()]
    tasks = sorted({r["task"] for r in window})
    lines = ["%-14s %-7s %-11s %6s %6s %6s %10s %10s %10s %6s" % (
        "task", "driver", "latest", "score", "mean", "delta", "tokens", "mean", "delta", "vs " + baseline)]
    missing = []
    for task in tasks:
        latest = {}
        for name in drivers:
            pair = sorted((r for r in window if r["task"] == task and r["driver"] == name),
                          key=lambda r: r["date"])
            if pair:
                latest[name] = pair
            else:
                missing.append("%s on %s" % (name, task))
        base = latest.get(baseline, [None])[-1]
        for name, pair in latest.items():
            last = pair[-1]
            graded = [r for r in pair if r["result"] != "unavailable"]
            scores = [r["score"] / r["cases"] for r in graded if r["cases"] and r["score"] is not None]
            tokens = [r["main_tokens"] for r in graded]
            gone = last["result"] == "unavailable"
            score = last["score"] / last["cases"] if last["cases"] and not gone else 0.0
            rel = "-"
            if base and base["main_tokens"] and last["main_tokens"] and last["result"] != "unavailable":
                rel = "%.2fx" % (last["main_tokens"] / base["main_tokens"])
            if gone:
                lines.append("%-14s %-7s %-11s %6s %5.0f%% %6s %10s %10.0f %10s %6s" % (
                    task, name, last["result"], "-", 100 * mean(scores), "-",
                    "-", mean(tokens), "-", rel))
                continue
            lines.append("%-14s %-7s %-11s %5.0f%% %5.0f%% %+5.0f%% %10d %10.0f %+10.0f %6s" % (
                task, name, last["result"], 100 * score, 100 * mean(scores),
                100 * (score - mean(scores)), last["main_tokens"], mean(tokens),
                last["main_tokens"] - mean(tokens), rel))
    return lines, missing


def cmd_report(args):
    config = load_config(args.config)
    rows = []
    try:
        with open(args.series) as f:
            rows = [json.loads(line) for line in f if line.strip()]
    except FileNotFoundError:
        pass
    today = datetime.date.fromisoformat(args.today) if args.today else datetime.datetime.now(datetime.timezone.utc).date()
    lines, missing = report(rows, today, args.days, list(config["drivers"]), args.baseline or config["baseline"])
    print("\n".join(lines))
    if len(lines) == 1:
        print("canary: no rows in the last %d days" % args.days, file=sys.stderr)
        return 1
    for pair in missing:
        print("NO ROW: %s" % pair, file=sys.stderr)
    return 1 if missing else 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--driver", action="append")
    g = r.add_mutually_exclusive_group()
    g.add_argument("--task")
    g.add_argument("--full", action="store_true")
    r.add_argument("--date")
    r.add_argument("--turns", type=int)
    r.add_argument("--max-tokens", type=int)
    r.add_argument("--deadline-secs", type=int)
    w = r.add_mutually_exclusive_group()
    w.add_argument("--runner")
    w.add_argument("--program-dir", help="a folder whose `yard` runs the session")
    r.add_argument("--lock", default=lock_path(),
                   help="the host's one lock file, for a caller that gives this run another HOME")
    r.add_argument("--keep", action="store_true")
    a = sub.add_parser("role")
    a.add_argument("driver")
    a.add_argument("--deadline-secs", type=int)
    a.add_argument("--total-secs", type=int)
    a.add_argument("--max-tokens", type=int)
    a.add_argument("--program-dir")
    a.add_argument("--runner")
    a.add_argument("--program", help="the tool's program, over the config's")
    a.add_argument("--config", default=CONFIG)
    q = sub.add_parser("report")
    q.add_argument("--days", type=int, default=14)
    q.add_argument("--baseline")
    q.add_argument("--today")
    for s in (r, q):
        s.add_argument("--series", default=default_series())
        s.add_argument("--config", default=CONFIG)
    args = p.parse_args(argv)
    if args.cmd == "role":
        return role_check.command(args, load_config(args.config))
    return cmd_run(args) if args.cmd == "run" else cmd_report(args)


if __name__ == "__main__":
    sys.exit(main())
