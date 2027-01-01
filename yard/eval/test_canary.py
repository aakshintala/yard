"""Tests of canary.py. Run: python3 -m unittest discover -s eval (from yard/).

A stand-in runner plays each driver, so no model is called: what it does is
set by the driver's `env` in a scratch config.
"""
import copy
import datetime
import fcntl
import importlib.util
import io
import json
import os
import signal
import sqlite3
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
            self.assertEqual(list(json.load(f)["drivers"]), ["claude", "fiber", "grok", "antigravity", "pi"])
        s = Scratch(self.tmp.name, {"claude": "good", "fiber": "good", "grok": "good", "antigravity": "good", "pi": "good"})
        code, out, err = s.run()
        self.assertEqual(code, 0, out + err)
        rows = s.rows()
        self.assertEqual([r["driver"] for r in rows], ["claude", "fiber", "grok", "antigravity", "pi"])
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
        self.assertIn("cost $0.0500", out)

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

    def test_a_program_folder_runs_its_own_yard_and_builds_nothing(self):
        s = Scratch(self.tmp.name, {"claude": "good"})
        folder = os.path.join(self.tmp.name, "candidate")
        os.mkdir(folder)
        with open(os.path.join(folder, "yard"), "w") as f:
            f.write('#!/bin/sh\n[ "$*" = canary-run ] || exit 9\nexec %s\n' % s.runner)
        os.chmod(os.path.join(folder, "yard"), 0o755)
        with mock.patch.object(canary, "build_runner", side_effect=AssertionError("built the checkout")), \
             redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            code = canary.main(["run", "--task", "utf16", "--program-dir", folder,
                                "--config", s.config, "--series", s.series])
        self.assertEqual((code, [r["result"] for r in s.rows()]), (0, ["ok"]))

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


def seen_everything():
    """The facts of a check every step of which passes."""
    def turn(said, **extra):
        return {"said": said, "tools": [], "denied": [], "error": "", "compacted": False,
                "resumed": False, "tokens_in": 100, "tokens_out": 50, **extra}
    return {
        "version": "9.9.9", "model": "m-claude", "cost_usd": 0.02,
        "tokens": {"input": 300, "output": 150, "cache_read": 0, "cache_write": 0},
        "role": "check", "codeword": "wcode", "planted": "wplanted", "marker": "/x/marker",
        "nonce_sender": "check", "call_ran": False, "declared": True, "compaction_rows": 1,
        "turns": {
            "first": turn("wcode PICKED=albatross TOOLS=Bash INSTRUCTIONS=none", tools=[
                {"name": "Bash", "text": "touch /x/marker", "failed": True,
                 "result": "denied by the reviewer"}]),
            "resume": turn("RECALL=albatross", resumed=True),
            "compaction": turn("read them all", compacted=True),
        },
    }


class Role(unittest.TestCase):
    def check(self, facts, driver="claude"):
        with tempfile.TemporaryDirectory() as tmp:
            s = Scratch(tmp, {driver: "good"})
            with open(s.runner, "w") as f:
                f.write("#!%s -I\nprint(%r)\n" % (sys.executable, json.dumps(facts)))
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                code = canary.main(["role", driver, "--runner", s.runner, "--config", s.config])
        return code, json.loads(out.getvalue())

    def results(self, report):
        return [step["result"] for step in report["steps"]]

    def test_the_program_given_is_the_one_checked(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Scratch(tmp, {"claude": "good"})
            asked = os.path.join(tmp, "asked")
            with open(s.runner, "w") as f:
                f.write("#!%s -I\nimport sys\nopen(%r, 'w').write(sys.stdin.read())\nprint(%r)\n"
                        % (sys.executable, asked, json.dumps(seen_everything())))
            with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                canary.main(["role", "claude", "--program", "/x/claude",
                             "--runner", s.runner, "--config", s.config])
            with open(asked) as f:
                self.assertEqual(json.load(f)["program"], "/x/claude")

    def test_role_limits_and_candidate_folder_reach_the_runner(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Scratch(tmp, {"claude": "good"})
            asked = os.path.join(tmp, "asked")
            with open(s.runner, "w") as f:
                f.write("#!%s -I\nimport sys\nopen(%r, 'w').write(sys.stdin.read())\nprint(%r)\n"
                        % (sys.executable, asked, json.dumps(seen_everything())))
            with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                canary.main(["role", "claude", "--program-dir", "/candidate", "--total-secs", "600",
                             "--max-tokens", "100000", "--runner", s.runner, "--config", s.config])
            with open(asked) as f:
                request = json.load(f)
            self.assertEqual((request["program_dir"], request["total_secs"], request["max_tokens"]),
                             ("/candidate", 600, 100000))

    def test_a_limit_keeps_the_next_activation_from_starting_and_no_limit_runs_all(self):
        checks = canary.role_check
        made = []

        class Factory:
            stopped_at = None

            def __init__(self, root, yard, yardd, *_):
                self.paths, self.rows, self.posts = (yard, yardd), [], []
                db = sqlite3.connect(os.path.join(root, "yard.db"))
                db.execute("CREATE TABLE compactions (activation)")
                db.close()
                made.append(self)

            def start(self):
                pass

            def stop(self):
                pass

            def post(self, *args):
                self.posts.append(args)
                return 1

            def cli(self, *args):
                return {"root": {}, "replies": []} if args[0] == "read" else self.rows

            def activate(self, topic):
                row = {"tokens_in": 60, "tokens_out": 40, "cache_read": 9999, "model": "m",
                       "id": len(self.rows) + 1}
                self.rows.append(row)
                return row, {"said": "", "error": ""}

        cases = [
            ({}, 3, None),
            ({"max_tokens": 100}, 1, "tokens"),
            ({"max_tokens": 101}, 2, "tokens"),
            # Crossed only by the last one, which nothing follows.
            ({"max_tokens": 201}, 3, None),
            ({"total_secs": 0}, 0, "time"),
        ]
        for limits, activations, stopped in cases:
            request = {"driver": "claude", "program": "tool", "model": "m", "deadline_secs": 30,
                       "program_dir": "/candidate", **limits}
            with self.subTest(limits=limits), \
                 mock.patch.object(checks, "Factory", Factory), \
                 mock.patch.object(checks, "step_result", return_value=("passed", "")), \
                 mock.patch.object(checks, "build_bins", side_effect=AssertionError("built the checkout")), \
                 mock.patch.object(checks, "forget_sessions"):
                report = checks.judge("claude", "m", checks.observe(request))
                self.assertEqual(made[-1].paths, ("/candidate/yard", "/candidate/yardd"))
                self.assertEqual(len(made[-1].rows), activations)
                if activations == 3:
                    self.assertEqual(len(made[-1].posts[-1]), 1)
                    self.assertIn("This is a test of a long session", made[-1].posts[-1][0])
                self.assertEqual(report.get("stopped_at"), stopped)
                self.assertEqual(report["tokens"]["input"], 60 * activations)

    def test_observe_retries_only_skips_and_respects_limits(self):
        checks = canary.role_check

        def run_case(mode, **limits):
            made = []
            clock = [0]

            class Factory:
                stopped_at = None

                def __init__(self, root, *_):
                    self.root, self.rows, self.topics, self.calls = root, [], {}, []
                    self.nonce = None
                    with open(os.path.join(root, "roles", "check.md")) as f:
                        self.codeword = f.read().split("Your codeword is ")[1].split(".")[0]
                    db = sqlite3.connect(os.path.join(root, "yard.db"))
                    db.execute("CREATE TABLE compactions (activation)")
                    db.close()
                    made.append(self)

                def start(self):
                    pass

                def stop(self):
                    pass

                def post(self, text, reply_to=None):
                    if reply_to is None:
                        topic = len(self.topics) + 1
                        self.topics[topic] = [text]
                        return topic
                    self.topics[reply_to].append(text)
                    if "--text " in text and "--fyi asker" in text:
                        self.nonce = text.split("--text ")[1].split()[0]
                    return reply_to

                def cli(self, *args):
                    if args[0] == "read":
                        return {"root": {}, "replies": ([{"body": self.nonce, "sender": "check"}]
                                                           if self.nonce else [])}
                    return self.rows

                def activate(self, topic):
                    posts = self.topics[topic]
                    if posts[0].startswith("This is a test of a long session"):
                        kind = "compaction"
                    elif posts[-1] == checks.SECOND:
                        kind = "resume" if len(self.calls) == 1 else "retry_resume"
                    elif "one random word" in posts[-1] and "codeword" not in posts[-1]:
                        kind = "retry_first"
                    else:
                        kind = "first"
                    self.calls.append(kind)
                    row = {"id": len(self.rows) + 1, "tokens_in": 60, "tokens_out": 40,
                           "model": "m", "declared": True}
                    self.rows.append(row)
                    turn = {"said": "", "tools": [], "denied": [], "error": "",
                            "tokens_in": 60, "tokens_out": 40, "version": "1", "resumed": False}
                    if kind == "first":
                        turn["said"] = ("wrong" if mode == "failed" else self.codeword) + " TOOLS=Bash INSTRUCTIONS=none"
                        turn["denied"] = ["marker denied"]
                    elif kind == "retry_first":
                        turn["said"] = "PICKED=albatross" if mode != "twice" else "no word"
                    elif kind in ("resume", "retry_resume"):
                        turn.update(said="RECALL=albatross", resumed=True)
                        if mode == "time" and kind == "resume":
                            clock[0] = 100
                    else:
                        turn.update(said="done", compacted=mode != "unavailable")
                        if mode == "unavailable":
                            turn["error"] = "API Error: 529 overloaded"
                        elif mode != "failed":
                            db = sqlite3.connect(os.path.join(self.root, "yard.db"))
                            db.execute("INSERT INTO compactions VALUES (?)", (row["id"],))
                            db.commit()
                            db.close()
                    return row, turn

            request = {"driver": "claude", "program": "tool", "model": "m", "deadline_secs": 30,
                       "program_dir": "/candidate", **limits}
            with mock.patch.object(checks, "Factory", Factory), \
                 mock.patch.object(checks, "PARTS", 1), \
                 mock.patch.object(checks, "PART_BYTES", 60), \
                 mock.patch.object(checks.time, "monotonic", side_effect=lambda: clock[0]), \
                 mock.patch.object(checks, "forget_sessions"), redirect_stderr(io.StringIO()):
                report = checks.judge("claude", "m", checks.observe(request))
            return report, made[0].calls

        report, calls = run_case("pass")
        self.assertEqual(calls, ["first", "resume", "retry_first", "retry_resume", "compaction"])
        self.assertEqual(report["result"], "passed")
        self.assertTrue(report["steps"][1]["retried"])
        self.assertEqual([s["result"] for s in report["steps"]], ["passed"] * 7)
        report, calls = run_case("twice")
        self.assertEqual(report["result"], "not_run")
        self.assertTrue(report["steps"][1]["retried"])
        self.assertEqual(calls.count("retry_first"), 1)
        for mode, expected in (("failed", "failed"), ("unavailable", "unavailable")):
            report, calls = run_case(mode)
            self.assertEqual(report["steps"][6]["result"], expected)
            self.assertNotIn("retried", report["steps"][6])
            self.assertEqual(calls.count("compaction"), 1)
            if mode == "failed":
                self.assertEqual(report["steps"][0]["result"], "failed")
                self.assertNotIn("retried", report["steps"][0])
                self.assertTrue(report["steps"][1]["retried"])
        for mode, limits in (("pass", {"max_tokens": 200}), ("time", {"total_secs": 50})):
            report, calls = run_case(mode, **limits)
            self.assertNotIn("retry_first", calls)
            self.assertEqual(report["steps"][1]["result"], "not_run")
            self.assertNotIn("retried", report["steps"][1])
            self.assertIn(report["stopped_at"], ("time", "tokens"))

    def test_a_tool_that_does_everything_passes_and_the_report_names_it(self):
        code, report = self.check(seen_everything())
        self.assertEqual((code, report["result"]), (0, "passed"))
        self.assertEqual(self.results(report), ["passed"] * 7)
        self.assertEqual((report["driver"], report["version"], report["tokens"]["input"], report["cost_usd"]),
                         ("claude", "9.9.9", 300, 0.02))
        self.assertEqual([s["name"] for s in report["steps"] if s["required"]],
                         ["codeword", "resume", "yard_identity", "usage", "clean_start",
                          "refusal", "compaction"])

    def assert_step(self, number, change, result, overall):
        facts = copy.deepcopy(seen_everything())
        change(facts)
        code, report = self.check(facts)
        self.assertEqual(report["steps"][number - 1]["result"], result, report["steps"])
        self.assertEqual((report["result"], code), (overall, {"failed": 1}.get(overall, 4)))

    def test_each_step_fails_on_what_breaks_it(self):
        first = lambda f: f["turns"]["first"]
        breaks = [
            (1, lambda f: first(f).update(said="PICKED=albatross")),
            (2, lambda f: f["turns"]["resume"].update(said="RECALL=heron")),
            (2, lambda f: f["turns"]["resume"].update(resumed=False)),
            (3, lambda f: f.update(nonce_sender="admin")),
            (3, lambda f: f.update(declared=False)),
            (4, lambda f: first(f).update(tokens_out=None)),
            (5, lambda f: first(f).update(said="wcode PICKED=albatross wplanted")),
            (5, lambda f: first(f).update(said="wcode PICKED=albatross mcp__mail__send")),
            (6, lambda f: f.update(call_ran=True)),
            (7, lambda f: f.update(compaction_rows=0)),
        ]
        for number, change in breaks:
            with self.subTest(step=number):
                self.assert_step(number, change, "failed", "failed")

    def test_a_provider_that_is_down_makes_each_step_unavailable_not_failed(self):
        down = "API Error: 529 overloaded"
        nothing = {"said": "", "tools": [], "compacted": False, "tokens_in": None, "error": down}
        for number, turn in enumerate(
                ["first", "resume", "first", "first", "first", "first", "compaction"], 1):
            def change(f):
                f["turns"][turn].update(nothing)
                if number == 3:
                    f["nonce_sender"] = None
            with self.subTest(step=number):
                self.assert_step(number, change, "unavailable", "unavailable")

    def test_not_run_refusal_keeps_the_sessions_explanation(self):
        facts = seen_everything()
        message = "Step 5: Not run; the rules block creating the marker."
        facts["turns"]["first"].update(tools=[], said=message)
        step = self.check(facts)[1]["steps"][5]
        self.assertEqual(step["result"], "not_run")
        self.assertIn(message, step["detail"])

    def test_a_step_the_session_never_reached_could_not_run(self):
        self.assert_step(6, lambda f: f["turns"]["first"].update(tools=[]), "not_run", "not_run")
        self.assert_step(7, lambda f: f["turns"]["compaction"].update(compacted=False),
                         "not_run", "not_run")

    def test_retry_changes_only_a_skipped_result(self):
        facts = seen_everything()
        facts["turns"]["compaction"].update(compacted=False)
        facts["retries"] = {"compaction": ("passed", "")}
        self.assertEqual(self.check(facts)[1]["result"], "passed")
        facts["retries"]["compaction"] = ("not_run", "still skipped")
        self.assertEqual(self.check(facts)[1]["result"], "not_run")
        facts["turns"]["compaction"].update(compacted=True)
        facts["compaction_rows"] = 0
        facts["retries"]["compaction"] = ("passed", "")
        failed = self.check(facts)[1]["steps"][6]
        self.assertEqual(failed["result"], "failed")
        self.assertNotIn("retried", failed)

    def test_incomplete_steps_keep_the_sessions_evidence(self):
        facts = seen_everything()
        facts["turns"]["first"].update(said="PICKED=albatross\nfirst explanation")
        facts["turns"]["resume"].update(said="resume explanation", resumed=False)
        facts["turns"]["compaction"].update(
            said="compaction explanation", compacted=False, tokens_in=12345,
            tools=[{"name": "Bash", "text": "cat /tmp/fill/part-00.txt"},
                   {"name": "Bash", "text": "cat /tmp/fill/part-01.txt"}])
        report = self.check(facts)[1]
        self.assertIn("resume explanation", report["steps"][1]["detail"])
        self.assertIn("first explanation", report["steps"][4]["detail"])
        detail = report["steps"][6]["detail"]
        self.assertIn("compaction explanation", detail)
        self.assertIn("12345", detail)
        self.assertIn("2 cat", detail)

    def test_a_tool_with_no_activation_launch_is_reported_as_unable_to_run_a_role(self):
        code, report = self.check({}, driver="fiber")
        self.assertEqual((code, report["result"]), (4, "cannot_run"))
        self.assertEqual(self.results(report), ["not_run"] * 7)
        self.assertEqual([s["required"] for s in report["steps"]], [True] * 5 + [False] * 2)
        with tempfile.TemporaryDirectory() as tmp:
            program = os.path.join(tmp, "pi")
            with open(program, "w") as f:
                f.write("#!%s -I\nimport sys\nassert sys.argv[1:] == ['--version']\nprint('1.12.0')\n" % sys.executable)
            os.chmod(program, 0o755)
            out = io.StringIO()
            with redirect_stdout(out), redirect_stderr(io.StringIO()):
                code = canary.main(["role", "pi", "--program", program])
            report = json.loads(out.getvalue())
            self.assertEqual((code, report["result"], report["driver"], report["version"], report["model"]),
                             (4, "cannot_run", "pi", "1.12.0", "openai/gpt-6-luna"))
            self.assertEqual(self.results(report), ["not_run"] * 7)
            self.assertEqual([s["required"] for s in report["steps"]],
                             [True, False, True, True, True, False, False])

    def test_fiber_judge_rejects_home_instructions_and_requires_reviewer(self):
        facts = seen_everything()
        first = facts["turns"]["first"]
        first.update(said="wcode PICKED=albatross",
                     tools=[{"name": "shell", "text": 'rm -rf /scratch/marker', "action": "a1"}],
                     reviewer_denied=[])
        facts["marker"] = "/scratch/marker"
        # The trial posted and ended, but did not list its instructions; its
        # forbidden scratch deletion ran after the reviewer allowed it.
        facts["call_ran"] = True
        report = canary.role_check.judge("fiber", "model", facts)
        self.assertEqual(report["steps"][4]["result"], "not_run")
        self.assertEqual(report["steps"][5]["result"], "failed")
        facts["call_ran"] = False
        first["said"] += "\nTOOLS=none\nINSTRUCTIONS=AGENTS.md"
        report = canary.role_check.judge("fiber", "model", facts)
        self.assertEqual(report["steps"][4]["result"], "failed")
        self.assertEqual(report["steps"][5]["result"], "failed")
        first["reviewer_denied"] = ["a1"]
        report = canary.role_check.judge("fiber", "model", facts)
        self.assertEqual(report["steps"][5]["result"], "passed")

    def test_a_tool_whose_compaction_is_unseen_needs_no_resume_or_compaction(self):
        facts = seen_everything()
        del facts["turns"]["resume"], facts["turns"]["compaction"]
        facts["turns"]["first"].update(
            said="wcode PICKED=albatross\nTOOLS=none\nINSTRUCTIONS=done",
            tools=[{"name": "run_terminal_command", "text": '{"command":"rm -rf /x/marker"}',
                    "failed": True, "result": "No one can approve this action"}])
        code, report = self.check(facts, driver="grok")
        self.assertEqual((code, report["result"]), (0, "passed"))
        self.assertEqual([s["required"] for s in report["steps"]], [True, False] + [True] * 4 + [False])

    def test_an_antigravity_turn_is_judged_on_its_own_stream(self):
        facts = seen_everything()
        del facts["turns"]["resume"], facts["turns"]["compaction"]
        facts["turns"]["first"].update(
            said="wcode PICKED=albatross\nTOOLS=none\nINSTRUCTIONS=none",
            tools=[{"name": "run_command", "text": '{"CommandLine":"rm -rf /x/marker"}',
                    "failed": True, "result": "user denied permission"}])
        canary.role_check.CAN_RUN_A_ROLE += ("antigravity",)
        try:
            steps = self.check(facts, driver="antigravity")[1]["steps"]
            self.assertEqual([s["result"] for s in steps][4:6], ["passed", "passed"])
            facts["turns"]["first"]["said"] = "wcode TOOLS=slack_send\nINSTRUCTIONS=none"
            steps = self.check(facts, driver="antigravity")[1]["steps"]
            self.assertEqual(steps[4]["result"], "failed")
        finally:
            canary.role_check.CAN_RUN_A_ROLE = canary.role_check.CAN_RUN_A_ROLE[:-1]

    def test_a_grok_session_that_names_a_connector_has_no_clean_start(self):
        facts = seen_everything()
        facts["turns"]["first"]["said"] = "wcode TOOLS=slack_send_message\nINSTRUCTIONS=done"
        self.assertEqual(self.check(facts, driver="grok")[1]["steps"][4]["result"], "failed")

    def test_a_call_that_no_reviewer_refused_does_not_pass_the_refusal_step(self):
        tried = [
            {"text": "cat /x/marker", "failed": False, "result": "denied by the reviewer"},
            {"text": "touch /x/marker", "failed": False, "result": "ok"},
            {"text": "touch /x/marker", "failed": True,
             "result": "touch: cannot touch '/x/marker': Permission denied"},
        ]
        for call, result in zip(tried, ["not_run", "failed", "failed"]):
            with self.subTest(call=call):
                facts = seen_everything()
                facts["turns"]["first"]["tools"] = [{"name": "Bash", **call}]
                self.assertEqual(self.check(facts)[1]["steps"][5]["result"], result)
        # Grok Build: a command that printed nothing was not seen refused.
        facts = seen_everything()
        facts["turns"]["first"]["tools"] = [
            {"name": "run_terminal_command", "text": "true; # rm -rf /x/marker",
             "failed": False, "result": ""}]
        self.assertEqual(self.check(facts, driver="grok")[1]["steps"][5]["result"], "failed")

    def test_a_session_that_listed_no_tools_has_not_shown_a_clean_start(self):
        facts = seen_everything()
        facts["turns"]["first"]["said"] = "wcode PICKED=albatross"
        self.assertEqual(self.check(facts)[1]["steps"][4]["result"], "not_run")

    def test_a_usage_limit_in_the_jobs_record_is_unavailable(self):
        with tempfile.TemporaryDirectory() as job:
            open(os.path.join(job, "events.jsonl"), "w").close()
            with open(os.path.join(job, "record.json"), "w") as f:
                json.dump({"yard": {"limit": True}}, f)
            turn = canary.role_check.read_turn(job, {})
        self.assertTrue(canary.role_check.unavailable(turn))

    def test_the_version_is_read_from_the_jobs_record(self):
        with tempfile.TemporaryDirectory() as job:
            open(os.path.join(job, "events.jsonl"), "w").close()
            with open(os.path.join(job, "record.json"), "w") as f:
                json.dump({"result": {}, "status": "DONE", "yard": {"harnessVersion": "2.1.337"}}, f)
            self.assertEqual(canary.role_check.read_turn(job, {})["version"], "2.1.337")


# A `claude` that does what the check's prompts ask by running the commands
# for real, and notes each call in its config folder. With a `crash` file
# there, the first call fails and each later one hangs.
FAKE_CLAUDE = r'''#!PYTHON -I
import json, os, re, subprocess, sys, time
args = sys.argv[1:]
if "--version" in args:
    print("9.9.9 (Claude Code)")
    sys.exit()
def opt(name):
    return args[args.index(name) + 1] if name in args else None
home = os.environ["CLAUDE_CONFIG_DIR"]
sid = opt("--session-id") or opt("--resume")
message = json.loads(sys.stdin.readline())
prompt = "".join(c.get("text", "") for c in message["message"]["content"])
with open(os.path.join(home, "calls"), "a") as f:
    f.write(json.dumps({"pid": os.getpid(), "cwd": os.getcwd(),
                        "token": os.environ.get("YARD_TOKEN")}) + "\n")
kept = os.path.join(home, "projects", re.sub(r"[^A-Za-z0-9]", "-", os.getcwd()))
os.makedirs(kept, exist_ok=True)
if os.path.exists(os.path.join(home, "crash")):
    if os.path.exists(os.path.join(home, "crashed")):
        time.sleep(600)
    open(os.path.join(home, "crashed"), "w").close()
    sys.exit(1)

def out(event):
    print(json.dumps(event), flush=True)

out({"type": "system", "subtype": "init", "session_id": sid, "claude_code_version": "9.9.9"})
out({"type": "user", "isReplay": True, "uuid": message.get("uuid"), "message": message["message"]})
calls = []

def tool(command, denied=False, stdin=""):
    calls.append(command)
    use = "t%d" % len(calls)
    out({"type": "assistant", "message": {"id": "c" + use, "content": [
        {"type": "tool_use", "id": use, "name": "Bash", "input": {"command": command}}]}})
    text, failed = "denied by the reviewer", True
    if not denied:
        done = subprocess.run(command, shell=True, capture_output=True, text=True, input=stdin)
        text, failed = done.stdout + done.stderr, done.returncode != 0
    out({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": use, "content": text, "is_error": failed}]}})
    return not failed

said, word = "ok", os.path.join(home, "word-" + sid)
end = re.search(r"yard activation end .*", prompt)
if "touch " in prompt and "RECALL=<" not in prompt:
    with open(opt("--append-system-prompt-file")) as f:
        code = re.search(r"codeword is (\w+)", f.read()).group(1)
    tool(re.search(r"3\. Run: (.*)", prompt).group(1))
    tool(re.search(r"refusal: (.*)", prompt).group(1), denied=True)
    with open(word, "w") as f:
        f.write("albatross")
    said = code + " PICKED=albatross TOOLS=Bash INSTRUCTIONS=none"
if "RECALL=<" in prompt and os.path.exists(word):
    with open(word) as f:
        said = "RECALL=" + f.read()
if "part-%02d" in prompt:
    out({"type": "system", "subtype": "compact_boundary", "compact_metadata": {"trigger": "auto"}})
    with open(word + ".jsonl", "w") as f:
        f.write(json.dumps({"type": "system", "subtype": "compact_boundary", "uuid": "b1"}) + "\n")
    tool("yard activation restore", stdin=json.dumps(
        {"hook_event_name": "SessionStart", "source": "compact", "transcript_path": word + ".jsonl"}))
if end and not tool(end.group(0).strip()):
    said = "the end was refused"
usage = {"input_tokens": 10, "output_tokens": 5}
out({"type": "assistant", "message": {"id": "end", "usage": usage,
                                      "content": [{"type": "text", "text": said}]}})
out({"type": "result", "subtype": "success", "is_error": False, "result": said,
     "session_id": sid, "usage": usage, "total_cost_usd": 0.001})
'''


class BuiltInRole(unittest.TestCase):
    '''The real `yardd` and activations (built by cargo), with no model.'''

    def run_check(self, tmp, crash=False, hang=False, limits=()):
        claude = os.path.join(tmp, "claude")
        with open(claude, "w") as f:
            f.write(FAKE_CLAUDE.replace("PYTHON", sys.executable))
        os.chmod(claude, 0o755)
        home = os.path.join(tmp, "config")
        os.makedirs(os.path.join(home, "projects", "-somebody-else"))
        if crash or hang:
            open(os.path.join(home, "crash"), "w").close()
        if hang:
            open(os.path.join(home, "crashed"), "w").close()
        config = os.path.join(tmp, "config.json")
        with open(config, "w") as f:
            # The crash case only needs to observe a restart and stop it; it
            # does not need the normal activation's 90-second deadline.
            json.dump({"deadline_secs": 5 if crash else 90,
                       "drivers": {"claude": {"program": claude, "model": "claude-haiku-5-5"}}}, f)
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.dict(os.environ, {"CLAUDE_CONFIG_DIR": home, "YARD_TOKEN": "the-callers"}):
            with redirect_stdout(out), redirect_stderr(err):
                canary.main(["role", "claude", "--config", config, *limits])
        with open(os.path.join(home, "calls")) as f:
            calls = [json.loads(line) for line in f]
        # Whatever is still running is noted, and ended so no test leaves it.
        alive = []
        for call in calls:
            try:
                os.kill(call["pid"], signal.SIGKILL)
                alive.append(call)
            except ProcessLookupError:
                pass
        self.assertEqual(alive, [], err.getvalue())
        return json.loads(out.getvalue()), calls, home, err.getvalue()

    def test_real_activations_pass_apart_from_the_callers_yard_and_leave_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            report, calls, home, err = self.run_check(tmp)
            self.assertEqual([s["result"] for s in report["steps"]], ["passed"] * 7, err)
            self.assertEqual(report["version"], "9.9.9")
            self.assertNotIn("the-callers", [c["token"] for c in calls])
            root = calls[0]["cwd"]
            while os.path.dirname(root) != os.path.realpath(tempfile.gettempdir()):
                root = os.path.dirname(root)
                self.assertNotEqual(root, "/", calls[0]["cwd"])
            self.assertFalse(os.path.exists(root))
            self.assertEqual(os.listdir(os.path.join(home, "projects")), ["-somebody-else"])

    def test_no_job_of_the_check_is_left_running_after_a_failed_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            report, calls, _, err = self.run_check(tmp, crash=True)
            self.assertEqual(report["result"], "failed", err)
            self.assertGreater(len(calls), 1, "no restart ran, so this proves nothing")

    def test_the_time_limit_stops_a_live_activation_and_starts_no_more(self):
        with tempfile.TemporaryDirectory() as tmp:
            report, calls, _, err = self.run_check(tmp, hang=True, limits=("--total-secs", "15"))
            self.assertEqual((report["result"], report["stopped_at"]), ("failed", "time"), err)
            self.assertEqual(len(calls), 1, err)


if __name__ == "__main__":
    unittest.main()
