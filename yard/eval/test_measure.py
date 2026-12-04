"""Tests of measure.py. Run: python3 -m unittest discover -s eval (from yard/)."""
import getpass
import importlib.util
import io
import json
import os
import re
import socket
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("measure", os.path.join(HERE, "measure.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
CFG = m.load_config(os.path.join(HERE, "config"))
PRICES = {"m": {"input": 1.0, "output": 1.0, "cache_read": 1.0, "cache_write": 1.0}}


def cfg():
    c = json.loads(json.dumps(CFG))
    c["prices"] = PRICES
    return c


def write_session(path, turns):
    """turns: (iso time, prompt, [(tool input text, tool result text)], input tokens, output tokens)."""
    with open(path, "w") as f:
        for n, (at, prompt, calls, tin, tout) in enumerate(turns):
            f.write(json.dumps({"type": "user", "timestamp": at, "message": {"content": prompt}}) + "\n")
            content = [{"type": "tool_use", "id": "c%d-%d" % (n, i), "input": {"command": c}} for i, (c, _) in enumerate(calls)]
            usage = {"input_tokens": tin, "output_tokens": tout, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
            # Two blocks of one message repeat its usage; it counts once.
            for block in content or [{"type": "text", "text": "ok"}]:
                f.write(json.dumps({"type": "assistant", "timestamp": at, "message": {"id": "msg%d" % n, "model": "m", "usage": usage, "content": [block]}}) + "\n")
            for i, (_, out) in enumerate(calls):
                f.write(json.dumps({"type": "user", "timestamp": at, "message": {"content": [{"type": "tool_result", "tool_use_id": "c%d-%d" % (n, i), "content": out}]}}) + "\n")


class SharedTurn(unittest.TestCase):
    def test_input_splits_evenly_and_output_by_calls(self):
        got = m.split_shared(6.0, 3.0, {"01", "02", "03"}, {"01": 2, "02": 1})
        self.assertAlmostEqual(got["01"], 2.0 + 2.0)
        self.assertAlmostEqual(got["02"], 2.0 + 1.0)
        self.assertAlmostEqual(got["03"], 2.0)

    def test_output_splits_evenly_when_no_call_names_a_ticket(self):
        got = m.split_shared(4.0, 2.0, {"01", "02"}, {})
        self.assertEqual(got, {"01": 3.0, "02": 3.0})


def tick(at, cost, named=None, live=("01", "02")):
    return {"at": at, "cost": cost, "side_in": cost / 2, "side_out": cost / 2, "named": named or {},
            "live": set(live), "live_count": len(live), "wrapper_tokens": 0, "tokens": cost * 1e6, "wrapper_cost": 0}


class FixedShare(unittest.TestCase):
    # No-op ticks cost 1, 1 and 3: F is 1.
    TICKS = [tick(10, 1.0), tick(20, 1.0), tick(30, 3.0), tick(40, 4.0, {"01": 1}), tick(50, 0.5)]

    def test_shares(self):
        s = m.share(cfg(), "01", self.TICKS, (0, 100))
        self.assertEqual(s["F"], 1.0)
        # Fixed part of each tick over 2 live lanes: 1, 1, 1 (F), 1 (F), 0.5 (cost below F).
        self.assertAlmostEqual(s["measured"], (1 + 1 + 1 + 1 + 0.5) / 2)
        # The no-op tick that cost 3 splits its excess 2 over the 2 live lanes; the tick that
        # acted on ticket 01 gives it all of its excess 3.
        self.assertAlmostEqual(s["excess"], 1.0 + 3.0)
        other = m.share(cfg(), "02", self.TICKS, (0, 100))
        self.assertAlmostEqual(other["excess"], 1.0)

    def test_life_bounds_the_ticks(self):
        self.assertEqual(m.share(cfg(), "01", self.TICKS, (15, 35))["ticks"], 2)

    def test_scaled_share_uses_the_real_scheduler_on_the_same_days(self):
        real = [tick(5, 2.0, live=("01",) * 12), tick(6, 2.0, live=("01",) * 12), tick(10 ** 7, 99.0)]
        s = m.share(cfg(), "01", self.TICKS, (0, 100), real)
        self.assertAlmostEqual(s["scaled"], 5 * 2.0 / 12)

    def test_wrapper_output_over_a_twentieth_gives_F_without_it(self):
        ticks = [dict(t) for t in self.TICKS]
        for t in ticks:
            t["wrapper_tokens"] = t["tokens"] / 10
            t["wrapper_cost"] = 0.25
        s = m.share(cfg(), "01", ticks, (0, 100))
        self.assertEqual(s["F_without_wrapper"], 0.75)
        self.assertNotIn("F_without_wrapper", m.share(cfg(), "01", self.TICKS, (0, 100)))

    def test_ticks_read_from_a_transcript(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "s.jsonl")
            write_session(path, [
                ("2026-12-01T00:00:00Z", "tick", [("eval-lanecheck pairs", "07 LIVE eval-07-x\n08 LIVE eval-08-y\nsummary")], 1_000_000, 0),
                ("2026-12-01T00:01:00Z", "tick", [("eval-lanecheck pairs", "07 LIVE eval-07-x"), ("lanecheck steer fiber-7.state", "")], 2_000_000, 1_000_000),
                ("2026-12-01T00:02:00Z", "report from pair 07", [], 5_000_000, 0),
            ])
            got = m.ticks(cfg(), m.read_session(path), CFG["scheduler"]["wrapper_command"])
        self.assertEqual([t["cost"] for t in got], [1.0, 3.0])
        self.assertEqual([t["live_count"] for t in got], [2, 1])
        self.assertEqual([t["named"] for t in got], [{}, {"07": 1}])
        self.assertGreater(got[0]["wrapper_tokens"], 0)


class OldRow(unittest.TestCase):
    def test_cost_joins_jobs_by_worktree_and_splits_shared_turns(self):
        with tempfile.TemporaryDirectory() as d:
            root = os.path.join(d, "root")
            tree = os.path.join(root, "eval-07-fix")
            run = os.path.join(d, "run")
            os.makedirs(tree)
            os.makedirs(run)
            with open(os.path.join(run, "fiber-7.state"), "w") as f:
                f.write("worktree=%s\nfix_round.1.start=a\nfix_round.1.head=b\nfix_round.2.start=c\n" % tree)
            with open(os.path.join(run, "fiber-7.journal"), "w") as f:
                f.write("2026-12-01T00:00:00Z tkt-start state\n2026-12-01T01:00:00Z tkt-ship MERGED sha=x\n")
            ledger = os.path.join(d, "ledger.jsonl")
            usage = {"inputTokens": 1_000_000, "outputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0}
            with open(ledger, "w") as f:
                for cwd in (tree, os.path.join(tree, "sub"), os.path.join(d, "real-repo-tree")):
                    f.write(json.dumps({"cwd": cwd, "model": "m", "usage": usage, "finishedAtMs": 1}) + "\n")
            sched = os.path.join(d, "sched.jsonl")
            write_session(sched, [
                ("2026-12-01T00:10:00Z", "report from pair 07", [], 1_000_000, 0),
                ("2026-12-01T00:20:00Z", "two reports", [("pr 07 eval-07-a", ""), ("eval-08-b", "")], 2_000_000, 0),
                ("2026-12-01T00:30:00Z", "tick", [("eval-lanecheck p", "07 LIVE")], 1_000_000, 0),
            ])
            path = os.path.join(d, "config")
            with open(path, "w") as f:
                json.dump(cfg(), f)
            out = io.StringIO()
            with redirect_stdout(out):
                m.main(["--config", path, "row", "--arm", "old", "--ticket", "7", "--run", run, "--ledger", ledger,
                        "--eval-root", root, "--scheduler", sched])
        row = json.loads(out.getvalue())["fields"]
        self.assertEqual(row["outcome"], "merged")
        self.assertEqual(row["fix_rounds"], 2)
        self.assertEqual(row["files_outside_plan"], "not applicable")
        # 2 jobs under the worktree, 1 caused turn, half of a shared turn, the tick's F.
        self.assertAlmostEqual(row["cost_usd"], 2 + 1 + 1 + 1)
        self.assertAlmostEqual(row["cost_estimated_usd"], 1.0)
        self.assertAlmostEqual(row["cost_split_share"], 0.2)
        self.assertEqual(row["wall_seconds"], 3600)


class YardRow(unittest.TestCase):
    def test_reads_the_db(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "yard.db")
            db = sqlite3.connect(path)
            db.executescript("""
                CREATE TABLE tickets (id INTEGER PRIMARY KEY, github_issue INTEGER, repo TEXT, state TEXT);
                CREATE TABLE runs (id INTEGER PRIMARY KEY, ticket_id INTEGER, started_at INTEGER);
                CREATE TABLE jobs (id INTEGER PRIMARY KEY, run_id INTEGER, model TEXT, input_tokens INTEGER,
                  output_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER, cost_usd REAL, cost_estimated INTEGER);
                CREATE TABLE events (seq INTEGER PRIMARY KEY, ticket_id INTEGER, name TEXT, payload TEXT, at INTEGER);
                CREATE TABLE posts (id INTEGER PRIMARY KEY, kind TEXT, ticket INTEGER, sender TEXT);
                INSERT INTO tickets VALUES (3, 7, 'o/fiber-eval-07-yard', 'closed');
                INSERT INTO runs VALUES (1, 3, 1000);
                INSERT INTO jobs VALUES (1, 1, 'm', 1000000, 1000000, 0, 0, 9.0, 0), (2, 1, 'x', NULL, NULL, NULL, NULL, 0.5, 1);
                INSERT INTO events VALUES (1, 3, 'fix.done', '{}', 2000), (2, 3, 'unparked', '{}', 3000),
                  (3, 3, 'merge.done', '{}', 61000);
                INSERT INTO posts VALUES (1, 'note', 3, 'flywheel'), (2, 'note', 3, 'yardd');
            """)
            db.commit()
            log = os.path.join(d, "log.jsonl")
            with open(log, "w") as f:
                f.write(json.dumps({"id": 1, "arm": "old", "ticket": "07", "match": None, "cost_usd": 0.25, "answer": "a", "question": "q",
                                    "asked_at": "2026-12-01T00:00:00Z", "answered_at": "2026-12-01T00:00:10Z"}) + "\n")
                f.write(json.dumps({"id": 2, "arm": "yard", "ticket": "07", "match": 1, "cost_usd": 0.01, "answer": "a", "question": "q",
                                    "asked_at": "2026-12-01T00:00:00Z", "answered_at": "2026-12-01T00:00:20Z"}) + "\n")
            cpath = os.path.join(d, "config")
            with open(cpath, "w") as f:
                json.dump(cfg(), f)
            out = io.StringIO()
            with redirect_stdout(out):
                m.main(["--config", cpath, "row", "--arm", "yard", "--ticket", "07", "--db", path, "--log", log])
        row = json.loads(out.getvalue())
        f = row["fields"]
        self.assertEqual((f["outcome"], f["fix_rounds"], f["hands"], f["rulings_asked"]), ("merged", 1, 2, 1))
        # A replay is charged the fresh answer's cost.
        self.assertEqual(f["ruling_cost_usd"], 0.25)
        self.assertAlmostEqual(f["cost_usd"], 2 + 0.5 + 0.25)
        self.assertAlmostEqual(f["cost_estimated_usd"], 0.5)
        self.assertEqual(f["wall_seconds"], 60 - 20)
        for field in ("role_wakes", "ci_green_first_push", "mutants", "new_test_fails_at_base", "files_outside_plan"):
            self.assertIn(field, row["unfilled"])


def git(repo, *args):
    subprocess.run(["git", "-C", repo, "-c", "user.name=n", "-c", "user.email=n@example.com", *args],
                   check=True, capture_output=True)


class BlindStrip(unittest.TestCase):
    CODE = "fn main() {}\n"
    ARMS = {
        "yard": "// Fixes #7, from t-123 on eval-07-yard-fix in o/fiber-eval-07-yard (PR #8), noted by yardd\n"
                "// Co-Authored-By: Claude Opus <noreply@example.com>\n// Co-authored with Claude Code.\n",
        "old": "// Fixes #7, from fiber-7.state on eval-07-fix/7-x in o/fiber-eval-07-old (PR 9), noted by flywheel\n"
               "// Signed-off-by: someone\n// Generated with Claude Code 🤖\n",
    }
    REMOVE = ["t-123", "eval-07", "fiber-eval-07", "PR #8", "PR 9", "yardd", "flywheel", "fiber-7.state",
              "Co-Authored-By", "Signed-off-by", "Co-authored with", "Generated with", "🤖", "#7"]

    def test_a_diff_from_each_arm_is_not_told_apart(self):
        got = {}
        with tempfile.TemporaryDirectory() as d:
            for arm, marks in self.ARMS.items():
                repo = os.path.join(d, arm)
                os.makedirs(repo)
                git(repo, "init", "-q")
                with open(os.path.join(repo, "a.rs"), "w") as f:
                    f.write(self.CODE)
                git(repo, "add", ".")
                git(repo, "commit", "-qm", "base")
                with open(os.path.join(repo, "a.rs"), "w") as f:
                    f.write(marks + self.CODE + "fn fixed() {}\n")
                git(repo, "commit", "-qam", "squash (#8)\n\nCo-Authored-By: x")
                issue = os.path.join(d, arm + ".md")
                with open(issue, "w") as f:
                    f.write("Issue #7: fix it\n")
                out = os.path.join(d, arm + "-out")
                with redirect_stdout(io.StringIO()):
                    m.main(["judge-input", "--issue", issue, "--repo-dir", repo, "--commit", "HEAD", "--out", out,
                            "--name", "session-" + arm])
                with open(os.path.join(out, "diff.patch")) as f:
                    diff = re.sub(r"^index .*$", "", f.read(), flags=re.M)
                with open(os.path.join(out, "issue.md")) as f:
                    got[arm] = (f.read(), diff)
                with open(os.path.join(out, "rubric.md"), "rb") as f, open(os.path.join(HERE, "rubric.md"), "rb") as g:
                    self.assertEqual(f.read(), g.read(), "the judge gets the rubric word for word")
        self.assertEqual(got["yard"], got["old"])
        for text in got["yard"]:
            for s in self.REMOVE:
                self.assertNotIn(s, text)

    def test_session_names_given_are_removed(self):
        self.assertEqual(m.strip(CFG, "ask lane-alpha now", ["lane-alpha"]), "ask [removed] now")
        self.assertEqual(m.strip(CFG, "merged (#9) via /pull/9; 🤖"), "merged [removed] via [removed]; [removed]")


class Ask(unittest.TestCase):
    def run_ask(self, d, arm, question, reply):
        role = os.path.join(d, "role.py")
        with open(role, "w") as f:
            f.write("import sys, json\nopen(%r, 'w').write(sys.stdin.read())\nprint(%r)\n"
                    % (os.path.join(d, "seen"), json.dumps(reply)))
        c = cfg()
        c["ruling"]["command"] = [sys.executable, "-I", role]
        path = os.path.join(d, "config")
        with open(path, "w") as f:
            json.dump(c, f)
        qpath = os.path.join(d, "q")
        with open(qpath, "w") as f:
            f.write(question)
        out = io.StringIO()
        with redirect_stdout(out):
            m.main(["--config", path, "ask", "--arm", arm, "--ticket", "7", "--log", os.path.join(d, "log"),
                    "--question", qpath, "--name", "sess-9"])
        with open(os.path.join(d, "seen")) as f:
            return out.getvalue().strip(), f.read()

    def test_fresh_then_match(self):
        with tempfile.TemporaryDirectory() as d:
            answer, seen = self.run_ask(d, "yard", "yardd on eval-07-yard-x (sess-9): may the test sleep?",
                                        {"match": None, "answer": "No.", "cost_usd": 0.5})
            self.assertEqual(answer, "No.")
            for s in ("yard", "eval-07", "sess-9"):
                self.assertNotIn(s, seen)
            answer, seen = self.run_ask(d, "old", "flywheel asks on eval-07-fix: can the test sleep?",
                                        {"match": 1, "answer": "Something else", "cost_usd": 0.2})
            self.assertEqual(answer, "No.", "a match returns the logged answer word for word")
            for s in ("flywheel", "eval-07", '"arm"', '"ticket"'):
                self.assertNotIn(s, seen)
            with open(os.path.join(d, "log")) as f:
                log = [json.loads(line) for line in f]
        self.assertEqual([(e["arm"], e["match"], e["answer"]) for e in log], [("yard", None, "No."), ("old", 1, "No.")])
        self.assertEqual(log[0]["cost_usd"], 0.5)
        self.assertEqual(m.ruling_facts(log, "old", "07")[:2], (1, 0.5))

    def test_a_wrapped_reply_is_unwrapped(self):
        got = m._reply(json.dumps({"result": '```json\n{"match": null, "answer": "Yes."}\n```', "total_cost_usd": 0.3}))
        self.assertEqual(got, {"match": None, "answer": "Yes.", "cost_usd": 0.3})


class NoHostNames(unittest.TestCase):
    def test_nothing_names_a_home_path_host_or_user(self):
        bad = [re.compile(r"/(?:Users|home)/"), re.compile(r"(?<!\w)~/\w")]
        words = {getpass.getuser(), socket.gethostname().split(".")[0]} - {"root", "runner", "localhost", ""}
        for name in os.listdir(HERE):
            path = os.path.join(HERE, name)
            if not os.path.isfile(path):
                continue
            with open(path, encoding="utf-8") as f:
                text = f.read()
            for pattern in bad:
                self.assertIsNone(pattern.search(text), name)
            for word in words:
                self.assertNotIn(word, text, name)


class NewTest(unittest.TestCase):
    def test_runs_each_added_test_at_the_base(self):
        with tempfile.TemporaryDirectory() as d:
            repo = os.path.join(d, "r")
            os.makedirs(repo)
            git(repo, "init", "-q")
            for name, body in (("lib.txt", "old\n"), ("t_test.py", "def test_kept(): pass\n")):
                with open(os.path.join(repo, name), "w") as f:
                    f.write(body)
            git(repo, "add", ".")
            git(repo, "commit", "-qm", "base")
            with open(os.path.join(repo, "lib.txt"), "w") as f:
                f.write("new\n")
            with open(os.path.join(repo, "t_test.py"), "w") as f:
                f.write("def test_kept(): pass\ndef test_new(): pass\n")
            git(repo, "commit", "-qam", "change")
            c = cfg()
            c["new_test"] = {"command": "grep -q new lib.txt {test}", "test_files": r"_test\.py$",
                             "test_name": r"def (test_\w+)", "none_selected": "no tests ran"}
            got = m.new_tests(c, repo, "HEAD~1", "HEAD")
            self.assertEqual(got, ({"test_new": "fails"}, None))
            c["new_test"]["command"] = "true"
            self.assertEqual(m.new_tests(c, repo, "HEAD~1", "HEAD")[1], "the test command cannot select one test")
            self.assertEqual(m.new_tests(c, repo, "HEAD", "HEAD")[1], "the diff adds no test")


if __name__ == "__main__":
    unittest.main()
