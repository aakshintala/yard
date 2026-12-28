"""Tests of canary.py. Run: python3 -m unittest discover -s eval (from yard/).

A stand-in runner plays each driver, so no model is called: what it does is
set by the driver's `env` in a scratch config.
"""
import datetime
import fcntl
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from unittest import mock
from contextlib import redirect_stderr, redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("canary", os.path.join(HERE, "canary.py"))
canary = importlib.util.module_from_spec(spec)
spec.loader.exec_module(canary)

# Writes a solution by FAKE (good, half, none) and prints a result, or
# exits 2 for FAKE=crash.
FAKE_RUNNER = r'''#!PYTHON -I
import json, os, sys
req = json.load(sys.stdin)
mode = req["env"].get("FAKE", "good")
if mode == "crash":
    print("canary_run: no driver", file=sys.stderr)
    sys.exit(2)
good = """
def to_utf16(s):
    out = []
    for c in s:
        n = ord(c)
        if n > 0xFFFF:
            n -= 0x10000
            out += [0xD800 + (n >> 10), 0xDC00 + (n & 0x3FF)]
        else:
            out.append(n)
    return out
def from_utf16(u):
    out, i = [], 0
    while i < len(u):
        a = u[i]
        if 0xD800 <= a < 0xDC00:
            if i + 1 >= len(u) or not 0xDC00 <= u[i + 1] < 0xE000:
                raise ValueError
            out.append(chr(0x10000 + ((a - 0xD800) << 10) + (u[i + 1] - 0xDC00))); i += 2
        elif 0xDC00 <= a < 0xE000:
            raise ValueError
        else:
            out.append(chr(a)); i += 1
    return "".join(out)
"""
half = "def to_utf16(s):\n    return [ord(c) for c in s]\n"
if mode in ("good", "capped"):
    open(os.path.join(req["cwd"], "solution.py"), "w").write(good)
elif mode == "half":
    open(os.path.join(req["cwd"], "solution.py"), "w").write(half)
out = {"status": "DONE", "ended": "exited", "capped": None, "turns": 3, "error": None,
       "limit": False, "is_error": False, "api_error_status": None, "clean_exit": True,
       "exit_code": 0, "version": "1.0", "model": req["model"],
       "usage": {"input": 100, "output": 50, "cache_read": 1000, "cache_write": 10},
       "cost_usd": 0.01, "cost_estimated": False, "retries": 0, "wall_seconds": 2.0}
if mode == "limit":
    out.update(limit=True, error="You've hit your usage limit", clean_exit=False, exit_code=1, is_error=True)
if mode == "capped":
    out.update(ended="stopped", capped="turns", clean_exit=False, exit_code=None)
if mode == "stale":
    out.update(forget_error="cannot remove the session directory")
if mode == "idle":
    out.update(ended="idle")
print(json.dumps(out))
'''


class Scratch:
    def __init__(self, tmp, modes):
        self.runner = os.path.join(tmp, "runner")
        with open(self.runner, "w") as f:
            f.write(FAKE_RUNNER.replace("PYTHON", sys.executable))
        os.chmod(self.runner, 0o755)
        self.config = os.path.join(tmp, "config.json")
        with open(canary.CONFIG) as f:
            config = json.load(f)
        config["drivers"] = {
            name: {"program": name, "model": "m-" + name, "env": {"FAKE": mode}}
            for name, mode in modes.items()
        }
        with open(self.config, "w") as f:
            json.dump(config, f)
        self.series = os.path.join(tmp, "series.jsonl")

    def run(self, *extra):
        out, err = io.StringIO(), io.StringIO()
        argv = ["run", "--task", "utf16", "--runner", self.runner, "--config", self.config,
                "--series", self.series, "--date", "2026-12-20", *extra]
        with redirect_stdout(out), redirect_stderr(err):
            code = canary.main(argv)
        return code, out.getvalue(), err.getvalue()

    def rows(self):
        with open(self.series) as f:
            return [json.loads(line) for line in f]


class Run(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        patch = mock.patch.dict(os.environ, {"XDG_STATE_HOME": os.path.join(self.tmp.name, "state")})
        patch.start()
        self.addCleanup(patch.stop)

    def test_each_driver_gets_a_graded_row_and_a_clean_run_exits_0(self):
        with open(canary.CONFIG) as f:
            self.assertEqual(list(json.load(f)["drivers"]), ["claude", "fiber", "grok", "antigravity"])
        s = Scratch(self.tmp.name, {"claude": "good", "fiber": "good", "grok": "good", "antigravity": "good"})
        code, out, err = s.run()
        self.assertEqual(code, 0, out + err)
        rows = s.rows()
        self.assertEqual([r["driver"] for r in rows], ["claude", "fiber", "grok", "antigravity"])
        for r in rows:
            self.assertEqual(r["result"], "ok", r)
            self.assertEqual(r["score"], r["cases"], r)
            self.assertEqual(r["date"], "2026-12-20")
            self.assertEqual(r["task"], "utf16")
            self.assertEqual(r["main_tokens"], 1160)
            self.assertEqual((r["input"], r["output"], r["cache_read"], r["cache_write"]), (100, 50, 1000, 10))
            self.assertEqual(r["cost_usd"], 0.01)
            for key in ("host", "version", "model", "wall_seconds", "failed_attempts", "exit_code", "turns"):
                self.assertIn(key, r)
        self.assertIn("cost $0.0400", out)

    def test_a_broken_driver_fails_the_run_by_name_and_the_others_still_run(self):
        s = Scratch(self.tmp.name, {"claude": "good", "fiber": "crash", "grok": "none"})
        code, out, err = s.run()
        self.assertEqual(code, 1)
        rows = {r["driver"]: r for r in s.rows()}
        self.assertEqual(rows["claude"]["result"], "ok")
        self.assertEqual(rows["fiber"]["result"], "fail")
        self.assertIn("no driver", rows["fiber"]["reason"])
        self.assertEqual(rows["grok"]["result"], "fail")
        self.assertIn("FAILED: fiber on utf16", err)
        self.assertIn("FAILED: grok on utf16: no graded case passed", err)
        self.assertNotIn("FAILED: claude", err)

    def test_a_usage_limit_is_unavailable_and_fails_nothing(self):
        s = Scratch(self.tmp.name, {"claude": "limit", "fiber": "good"})
        code, out, err = s.run()
        self.assertEqual(code, 0, out + err)
        rows = {r["driver"]: r for r in s.rows()}
        self.assertEqual(rows["claude"]["result"], "unavailable")
        self.assertIsNone(rows["claude"]["score"])
        self.assertEqual(rows["fiber"]["result"], "ok")

    def test_a_partial_score_passes_a_capped_run_is_graded_and_a_watchdog_fails(self):
        s = Scratch(self.tmp.name, {"claude": "half", "fiber": "capped", "grok": "idle"})
        code, out, err = s.run()
        rows = {r["driver"]: r for r in s.rows()}
        self.assertEqual(rows["claude"]["result"], "ok")
        self.assertLess(0, rows["claude"]["score"])
        self.assertLess(rows["claude"]["score"], rows["claude"]["cases"])
        self.assertEqual(rows["fiber"]["result"], "ok")
        self.assertEqual(rows["fiber"]["capped"], "turns")
        self.assertEqual(rows["grok"]["result"], "fail")
        self.assertEqual(code, 1)
        self.assertIn("FAILED: grok on utf16: the run ended by the idle watchdog", err)

    def test_full_runs_every_task_and_the_day_picks_one_in_turn(self):
        s = Scratch(self.tmp.name, {"claude": "good"})
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            canary.main(["run", "--full", "--runner", s.runner, "--config", s.config, "--series", s.series])
        self.assertEqual([r["task"] for r in s.rows()], ["json_unescape", "float_print", "utf16"])
        tasks = ["a", "b", "c"]
        days = [datetime.date(2026, 12, 20) + datetime.timedelta(days=i) for i in range(3)]
        self.assertEqual(sorted(canary.day_task(tasks, d) for d in days), tasks)

    def test_the_turn_cap_is_1_to_60_and_an_unknown_driver_is_refused(self):
        s = Scratch(self.tmp.name, {"claude": "good"})
        self.assertEqual(s.run("--turns", "61")[0], 2)
        self.assertEqual(s.run("--turns", "0")[0], 2)
        self.assertEqual(s.run("--driver", "codex")[0], 2)
        self.assertFalse(os.path.exists(s.series))

    def test_a_session_that_could_not_be_deleted_is_a_failure(self):
        s = Scratch(self.tmp.name, {"claude": "stale"})
        code, out, err = s.run()
        self.assertEqual(code, 1)
        self.assertIn("FAILED: claude on utf16: the session was not deleted", err)

    def test_a_held_lock_refuses_a_second_run(self):
        s = Scratch(self.tmp.name, {"claude": "good"})
        os.makedirs(os.path.dirname(canary.lock_path()))
        with open(canary.lock_path(), "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            other = os.path.join(self.tmp.name, "elsewhere.jsonl")
            code, _, err = s.run("--series", other)
        self.assertEqual(code, 3)
        self.assertIn("another run", err)
        self.assertFalse(os.path.exists(s.series))


class Tasks(unittest.TestCase):
    def test_every_task_has_a_prompt_and_cases_a_reference_answer_passes(self):
        for task in ("json_unescape", "float_print", "utf16"):
            with open(os.path.join(canary.TASKS_DIR, task, "cases.json")) as f:
                cases = json.load(f)
            self.assertGreater(len(cases), 10, task)
            self.assertTrue(os.path.getsize(os.path.join(canary.TASKS_DIR, task, "task.md")) > 0)
        with tempfile.TemporaryDirectory() as work:
            with open(os.path.join(work, "solution.py"), "w") as f:
                f.write(
                    "import decimal, json, math\n"
                    "def unescape(b):\n"
                    "    if any(ord(c) < 32 for c in b): raise ValueError\n"
                    "    try:\n"
                    "        s = json.loads('\"' + b + '\"')\n"
                    "    except json.JSONDecodeError: raise ValueError\n"
                    "    if any(0xD800 <= ord(c) < 0xE000 for c in s): raise ValueError\n"
                    "    return s\n"
                    "def format_float(x):\n"
                    "    if math.isnan(x): return 'nan'\n"
                    "    if math.isinf(x): return 'inf' if x > 0 else '-inf'\n"
                    "    s = format(decimal.Decimal(repr(x)), 'f')\n"
                    "    return s if '.' in s else s + '.0'\n"
                )
            self.assertEqual(canary.grade(work, "json_unescape")["failed"], [])
            self.assertEqual(canary.grade(work, "float_print")["failed"], [])
            graded = canary.grade(work, "utf16")
            self.assertEqual(graded["passed"], 0)


def row(date, driver, task="utf16", score=10, tokens=1000, result="ok"):
    return {"date": date, "driver": driver, "task": task, "score": score, "cases": 10,
            "main_tokens": tokens, "result": result}


class Report(unittest.TestCase):
    TODAY = datetime.date(2026, 12, 20)

    def test_latest_mean_delta_and_baseline_ratio(self):
        rows = [
            row("2026-12-10", "claude", score=6, tokens=1000),
            row("2026-12-20", "claude", score=10, tokens=2000),
            row("2026-12-20", "fiber", score=8, tokens=3000),
            row("2026-12-01", "fiber", score=0, tokens=99),  # outside the window
        ]
        lines, missing = canary.report(rows, self.TODAY, 14, ["claude", "fiber"], "claude")
        self.assertEqual(missing, [])
        claude = next(l for l in lines if l.split()[1] == "claude").split()
        self.assertEqual(claude[2:9], ["ok", "100%", "80%", "+20%", "2000", "1500", "+500"])
        self.assertEqual(claude[9], "1.00x")
        fiber = next(l for l in lines if l.split()[1] == "fiber").split()
        self.assertEqual(fiber[3:5], ["80%", "80%"])
        self.assertEqual(fiber[9], "1.50x")

    def test_an_unavailable_row_stays_out_of_the_means_and_a_missing_pair_is_named(self):
        rows = [
            row("2026-12-19", "claude", score=10, tokens=1000),
            row("2026-12-20", "claude", score=None, tokens=0, result="unavailable"),
        ]
        lines, missing = canary.report(rows, self.TODAY, 14, ["claude", "grok"], "claude")
        claude = next(l for l in lines if l.split()[1] == "claude").split()
        self.assertEqual(claude[2], "unavailable")
        self.assertEqual(claude[3:9], ["-", "100%", "-", "-", "1000", "-"])
        self.assertEqual(missing, ["grok on utf16"])

    def test_the_command_exits_1_on_a_missing_pair_or_no_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Scratch(tmp, {"claude": "good", "grok": "good"})
            with open(s.series, "w") as f:
                f.write(json.dumps(row("2026-12-20", "claude")) + "\n")
            out, err = io.StringIO(), io.StringIO()
            args = ["report", "--config", s.config, "--series", s.series, "--today", "2026-12-20"]
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(canary.main(args), 1)
                self.assertIn("NO ROW: grok on utf16", err.getvalue())
                self.assertEqual(canary.main(args + ["--days", "1", "--today", "2027-01-30"]), 1)


if __name__ == "__main__":
    unittest.main()
