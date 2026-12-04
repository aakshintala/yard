"""Tests of measure.py. Run: python3 -m unittest discover -s eval (from yard/)."""
import importlib.util
import io
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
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


def tick(at, cost, named=None, live=("01", "02"), unpriced=()):
    return {"at": at, "cost": cost, "side_in": cost / 2, "side_out": cost / 2, "named": named or {},
            "acted": bool(named), "unpriced": list(unpriced),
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

    def test_an_unpriced_tick_leaves_the_figures_unfilled_not_zero(self):
        noop_unpriced = [tick(10, 0.0, unpriced=["x"]), tick(20, 1.0)]
        s = m.share(cfg(), "01", noop_unpriced, (0, 100))
        self.assertIsNone(s["F"])
        self.assertIn("F", s["unfilled"])
        life_unpriced = [tick(10, 1.0), tick(20, 0.0, {"01": 1}, unpriced=["x"])]
        s = m.share(cfg(), "01", life_unpriced, (0, 100))
        self.assertIsNone(s["measured"])
        self.assertIn("measured", s["unfilled"])
        real = [tick(5, 0.0, unpriced=["y"])]
        s = m.share(cfg(), "01", self.TICKS, (0, 100), real)
        self.assertIsNone(s["scaled"])
        self.assertIn("scaled", s["unfilled"])

    def test_the_shipped_empty_price_list_gives_unfilled_not_zero(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "s.jsonl")
            write_session(path, [("2026-12-01T00:00:00Z", "tick", [("eval-lanecheck p", "07 LIVE")], 1000, 0)])
            got = m.ticks(CFG, m.read_session(path), CFG["scheduler"]["wrapper_command"])
        self.assertEqual(got[0]["unpriced"], ["m"])
        s = m.share(CFG, "07", got, (0, 10 ** 10))
        self.assertIsNone(s["F"])
        self.assertIn("F", s["unfilled"])

    def test_a_tick_acting_on_a_ticket_outside_the_pairs_is_not_a_noop(self):
        real = [tick(5, 2.0), tick(6, 50.0)]
        real[1]["acted"] = True
        self.assertEqual(m.fixed_cost(real), 2.0)
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "s.jsonl")
            write_session(path, [("2026-12-01T00:00:00Z", "tick", [("lanecheck steer fiber-87.state", "")], 1_000_000, 0)])
            got = m.ticks(cfg(), m.read_session(path), CFG["scheduler"]["real_wrapper_command"])
        self.assertEqual(got[0]["named"], {})
        self.assertTrue(got[0]["acted"])
        self.assertIsNone(m.fixed_cost(got))

    def test_a_bare_pair_prefix_names_the_live_lane_and_takes_an_excess(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "s.jsonl")
            write_session(path, [
                ("2026-12-01T00:00:00Z", "tick", [("eval-lanecheck p", "07 LIVE\n08 LIVE")], 1_000_000, 0),
                ("2026-12-01T00:01:00Z", "tick", [("eval-lanecheck p", "07 LIVE\n08 LIVE")], 1_000_000, 0),
                ("2026-12-01T00:02:00Z", "tick", [("eval-lanecheck p", "07 LIVE\n08 LIVE")], 5_000_000, 0),
            ])
            got = m.ticks(cfg(), m.read_session(path), CFG["scheduler"]["wrapper_command"])
            self.assertEqual(got[0]["live"], {"07", "08"})
            s = m.share(cfg(), "07", got, (0, 10 ** 10))
        # The no-op tick that cost 5 against F of 1 splits its excess 4 over the 2 live lanes.
        self.assertAlmostEqual(s["excess"], 2.0)

    def test_the_wrapper_figures_are_marked_as_estimates(self):
        self.assertIn("estimate", m.share(cfg(), "01", self.TICKS, (0, 100))["wrapper_estimate"])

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
    def setup_run(self, d, state_extra="", journal_extra=""):
        root = os.path.join(d, "root")
        tree = os.path.join(root, "eval-07-fix")
        run = os.path.join(d, "run")
        os.makedirs(tree)
        os.makedirs(run)
        with open(os.path.join(run, "fiber-7.state"), "w") as f:
            f.write("worktree=%s\nfix_round.1.start=a\nfix_round.1.head=b\nfix_round.2.start=c\n%s" % (tree, state_extra))
        with open(os.path.join(run, "fiber-7.journal"), "w") as f:
            f.write("2026-12-01T00:00:00Z tkt-start state\n%s2026-12-01T01:00:00Z tkt-ship MERGED sha=x\n" % journal_extra)
        ledger = os.path.join(d, "ledger.jsonl")
        usage = {"inputTokens": 1_000_000, "outputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0}
        with open(ledger, "w") as f:
            for cwd in (tree, os.path.join(tree, "sub"), os.path.join(d, "real-repo-tree")):
                f.write(json.dumps({"cwd": cwd, "model": "m", "usage": usage, "finishedAtMs": 1}) + "\n")
        path = os.path.join(d, "config")
        with open(path, "w") as f:
            json.dump(cfg(), f)
        return path, run, ledger, root

    def row(self, d, config, run, ledger, root, *extra):
        out = io.StringIO()
        with redirect_stdout(out):
            m.main(["--config", config, "row", "--arm", "old", "--ticket", "7", "--run", run, "--ledger", ledger,
                    "--eval-root", root, *extra])
        return json.loads(out.getvalue())

    def test_cost_joins_jobs_by_worktree_and_splits_shared_turns(self):
        with tempfile.TemporaryDirectory() as d:
            config, run, ledger, root = self.setup_run(d)
            sched = os.path.join(d, "sched.jsonl")
            write_session(sched, [
                ("2026-12-01T00:10:00Z", "report from pair 07", [], 1_000_000, 0),
                ("2026-12-01T00:20:00Z", "two reports", [("pr 07 eval-07-a", ""), ("eval-08-b", "")], 2_000_000, 0),
                ("2026-12-01T00:30:00Z", "tick", [("eval-lanecheck p", "07 LIVE")], 1_000_000, 0),
            ])
            orch = os.path.join(d, "orch.jsonl")
            write_session(orch, [("2026-12-01T00:05:00Z", "go", [], 1_000_000, 0)])
            out = self.row(d, config, run, ledger, root, "--scheduler", sched, "--orchestrator", orch,
                           "--quota-wait-seconds", "0")
        row = out["fields"]
        self.assertEqual(row["outcome"], "merged")
        self.assertEqual(row["fix_rounds"], 2)
        self.assertEqual(row["files_outside_plan"], "not applicable")
        # 2 jobs under the worktree, 1 orchestrator turn, 1 caused turn, half of a shared turn, the tick's F.
        self.assertAlmostEqual(row["cost_usd_known"], 2 + 1 + 1 + 1 + 1)
        self.assertAlmostEqual(row["cost_estimated_usd"], 1.0)
        self.assertAlmostEqual(row["cost_split_share"], 1 / 6, places=3)
        self.assertEqual(row["wall_seconds"], 3600)
        # The ruling log was not given: the total is a lower bound and says so.
        self.assertIn("cost_usd", out["unfilled"])
        self.assertIn("ruling_cost_usd", out["unfilled"])
        # Wakes: the orchestrator's turn, the caused turn, and the shared turn that names the ticket in a call.
        self.assertEqual(row["role_wakes"], 3)

    def test_cost_is_complete_with_every_source_given(self):
        with tempfile.TemporaryDirectory() as d:
            config, run, ledger, root = self.setup_run(d)
            sched = os.path.join(d, "sched.jsonl")
            write_session(sched, [
                ("2026-12-01T00:10:00Z", "report from pair 07", [], 1_000_000, 0),
                ("2026-12-01T00:30:00Z", "tick", [("eval-lanecheck p", "07 LIVE")], 1_000_000, 0),
                ("2026-12-01T00:31:00Z", "tick", [("eval-lanecheck p", "07 LIVE")], 1_000_000, 0),
            ])
            orch = os.path.join(d, "orch.jsonl")
            write_session(orch, [("2026-12-01T00:05:00Z", "go", [], 1_000_000, 0)])
            log = os.path.join(d, "log")
            open(log, "w").close()
            out = self.row(d, config, run, ledger, root, "--scheduler", sched, "--orchestrator", orch, "--log", log)
        self.assertNotIn("cost_usd", out["unfilled"])
        self.assertAlmostEqual(out["fields"]["cost_usd"], 2 + 1 + 1 + 2)
        self.assertEqual(out["fields"]["ruling_cost_usd"], 0)
        self.assertIn("wall_seconds", out["unfilled"], "no quota waits were given")
        self.assertEqual(out["fields"]["wall_seconds_with_quota_waits"], 3600)

    def test_a_missing_orchestrator_or_log_leaves_the_totals_unfilled(self):
        with tempfile.TemporaryDirectory() as d:
            config, run, ledger, root = self.setup_run(d)
            out = self.row(d, config, run, ledger, root, "--log", os.path.join(d, "nowhere"))
        for field in ("cost_usd", "hands", "role_wakes", "rulings_asked", "ruling_cost_usd"):
            self.assertIn(field, out["unfilled"])
            self.assertNotIn(field, out["fields"])

    def test_a_steer_recorded_twice_counts_once_and_state_file_actions_count(self):
        with tempfile.TemporaryDirectory() as d:
            config, run, ledger, root = self.setup_run(
                d, state_extra="manual_move.1=2026-12-01T00:40:00Z lane\nunpark.1=\n",
                journal_extra="2026-12-01T00:10:00Z steered eval-07\n2026-12-01T00:50:00Z unparked eval-07\n")
            sched = os.path.join(d, "sched.jsonl")
            write_session(sched, [
                ("2026-12-01T00:10:05Z", "go", [("lanecheck steer eval-07-fix msg", "")], 1_000_000, 0),
                ("2026-12-01T00:20:00Z", "go", [("lanecheck steer eval-07-fix again", "")], 1_000_000, 0),
                ("2026-12-01T00:25:00Z", "go", [("lanecheck steer eval-08-fix other", "")], 1_000_000, 0),
            ])
            orch = os.path.join(d, "orch.jsonl")
            write_session(orch, [("2026-12-01T00:05:00Z", "go", [], 1, 0)])
            out = self.row(d, config, run, ledger, root, "--scheduler", sched, "--orchestrator", orch)
        # steer at :10 (journal + call), steer at :20 (call only), an unpark at :50 (journal) matched by
        # the state file's timeless unpark, and the state file's manual move.
        self.assertEqual(out["fields"]["hands"], 4)

    def test_wakes_count_tool_only_and_shared_turns(self):
        with tempfile.TemporaryDirectory() as d:
            config, run, ledger, root = self.setup_run(d)
            sched = os.path.join(d, "sched.jsonl")
            write_session(sched, [
                ("2026-12-01T00:10:00Z", "a peer message", [("pr eval-07-a", "")], 1, 0),
                ("2026-12-01T00:20:00Z", "report from pair 07 and pair 08", [], 1, 0),
            ])
            out = self.row(d, config, run, ledger, root, "--scheduler", sched)
        self.assertEqual(out["fields"]["role_wakes_known"], 2)
        self.assertIn("role_wakes", out["unfilled"])


class YardRow(unittest.TestCase):
    SCHEMA = """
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
    """

    def run_row(self, d, extra_sql="", extra_args=()):
        path = os.path.join(d, "yard.db")
        db = sqlite3.connect(path)
        db.executescript(self.SCHEMA + extra_sql)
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
            m.main(["--config", cpath, "row", "--arm", "yard", "--ticket", "07", "--db", path, "--log", log,
                    "--quota-wait-seconds", "0", *extra_args])
        return json.loads(out.getvalue())

    def test_reads_the_db(self):
        with tempfile.TemporaryDirectory() as d:
            row = self.run_row(d)
        f = row["fields"]
        self.assertEqual((f["outcome"], f["fix_rounds"], f["hands"], f["rulings_asked"]), ("merged", 1, 2, 1))
        # A replay is charged the fresh answer's cost.
        self.assertEqual(f["ruling_cost_usd"], 0.25)
        # Without an activations table the roles' usage is missing, so the total is a lower bound.
        self.assertAlmostEqual(f["cost_usd_known"], 2 + 0.5 + 0.25)
        self.assertAlmostEqual(f["cost_estimated_usd"], 0.5)
        self.assertEqual(f["wall_seconds"], 60 - 20)
        for field in ("cost_usd", "role_wakes", "ci_green_first_push", "mutants", "new_test_fails_at_base", "files_outside_plan"):
            self.assertIn(field, row["unfilled"])

    def test_activations_usage_is_in_the_cost(self):
        sql = """
            CREATE TABLE activations (id INTEGER PRIMARY KEY, ticket INTEGER, model TEXT, tokens_in INTEGER,
              tokens_out INTEGER, cache_read INTEGER, cache_write INTEGER);
            INSERT INTO activations VALUES (1, 3, 'm', 1000000, 0, 0, 0), (2, 3, 'm', 0, 2000000, 0, 0);
        """
        with tempfile.TemporaryDirectory() as d:
            row = self.run_row(d, sql)
        f = row["fields"]
        self.assertEqual(f["role_wakes"], 2)
        self.assertEqual(f["role_cost_usd"], 3.0)
        self.assertAlmostEqual(f["cost_usd"], 2 + 0.5 + 3 + 0.25)
        self.assertNotIn("cost_usd", row["unfilled"])

    def test_an_activation_without_usage_leaves_the_cost_unfilled(self):
        sql = """
            CREATE TABLE activations (id INTEGER PRIMARY KEY, ticket INTEGER, model TEXT, tokens_in INTEGER,
              tokens_out INTEGER, cache_read INTEGER, cache_write INTEGER);
            INSERT INTO activations VALUES (1, 3, 'm', NULL, NULL, NULL, NULL);
        """
        with tempfile.TemporaryDirectory() as d:
            row = self.run_row(d, sql)
        self.assertIn("cost_usd", row["unfilled"])
        self.assertIn("role_cost_usd", row["unfilled"])


class FirstChecks(unittest.TestCase):
    def test_an_empty_check_list_is_not_green(self):
        got = {}
        with tempfile.TemporaryDirectory() as d:
            for name, body in (("a", []), ("b", {"check_runs": []}), ("c", [{"conclusion": "success"}])):
                sub = os.path.join(d, name)
                os.makedirs(sub)
                checks = os.path.join(sub, "checks.json")
                with open(checks, "w") as f:
                    json.dump(body, f)
                got[name] = YardRow().run_row(sub, extra_args=["--first-checks", checks])
        self.assertIn("ci_green_first_push", got["a"]["unfilled"])
        self.assertIn("ci_green_first_push", got["b"]["unfilled"])
        self.assertIs(got["c"]["fields"]["ci_green_first_push"], True)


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
              "Co-Authored-By", "Signed-off-by", "Co-authored with", "Generated with", "🤖"]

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
        # An issue reference is the frozen issue's own text, not a PR number.
        self.assertIn("#7", got["yard"][0])
        self.assertIn("Fixes #7", got["yard"][1])

    def test_session_names_given_are_removed(self):
        self.assertEqual(m.strip(CFG, "ask lane-alpha now", ["lane-alpha"]), "ask [removed] now")
        self.assertEqual(m.strip(CFG, "merged (#9) via /pull/9; 🤖"), "merged [removed] via [removed]; [removed]")

    def test_issue_numbers_stay_and_pr_numbers_go(self):
        self.assertEqual(m.strip(CFG, "Fixes #12; see PR #34 and pull request #35"), "Fixes #12; see [removed] and [removed]")

    def test_a_bare_arm_label_is_removed(self):
        for text in ("old: may the test sleep?", "- old: may the test sleep?", "[old] may it?", "(yard) may it?",
                     '{"arm": "old", "q": 1}', "arm=old"):
            self.assertNotRegex(m.strip(CFG, text), r"\b(old|yard)\b", text)
        self.assertEqual(m.strip(CFG, "the old code stays"), "the old code stays")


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

    ROLE = (
        "import sys, json, time\n"
        "payload = sys.stdin.read()\n"
        "log = json.loads(payload[payload.index('{\\n  \"question\"'):])['log']\n"
        "open(%(seen)r, 'a').write(json.dumps(log) + '\\n')\n"
        "time.sleep(%(sleep)s)\n"
        "print(json.dumps(%(reply)s if not log else %(second)s))\n"
    )

    def role_config(self, d, reply, second, sleep=0):
        role = os.path.join(d, "role.py")
        with open(role, "w") as f:
            f.write(self.ROLE % {"seen": os.path.join(d, "seen"), "sleep": sleep, "reply": repr(reply), "second": repr(second)})
        c = cfg()
        c["ruling"]["command"] = [sys.executable, "-I", role]
        path = os.path.join(d, "config")
        with open(path, "w") as f:
            json.dump(c, f)
        return path

    def ask_args(self, config, d, arm, ticket, question):
        qpath = os.path.join(d, "q-%s-%s" % (arm, ticket))
        with open(qpath, "w") as f:
            f.write(question)
        return ["--config", config, "ask", "--arm", arm, "--ticket", ticket, "--log", os.path.join(d, "log"), "--question", qpath]

    def test_the_role_is_shown_prior_answers_with_names_removed_and_replay_is_word_for_word(self):
        with tempfile.TemporaryDirectory() as d:
            raw = "Ask eval-07-yard-x: the old arm may sleep; sess-9 says so"
            config = self.role_config(d, {"match": None, "answer": raw, "cost_usd": 1}, {"match": 1, "answer": "", "cost_usd": 0})
            with redirect_stdout(io.StringIO()):
                m.main(self.ask_args(config, d, "yard", "7", "q one") + ["--name", "sess-9"])
            out = io.StringIO()
            with redirect_stdout(out):
                m.main(self.ask_args(config, d, "old", "8", "q two") + ["--name", "sess-9"])
            with open(os.path.join(d, "seen")) as f:
                second_seen = f.read().splitlines()[1]
        for s in ("eval-07", "old arm", "sess-9"):
            self.assertNotIn(s, second_seen)
        self.assertEqual(out.getvalue().strip(), raw, "the replay returns the logged answer unstripped")

    def test_two_like_questions_asked_together_log_one_fresh_and_one_replay(self):
        with tempfile.TemporaryDirectory() as d:
            config = self.role_config(d, {"match": None, "answer": "No.", "cost_usd": 1}, {"match": 1, "answer": "", "cost_usd": 0},
                                      sleep=0.5)
            errors = []

            def go(arm, ticket):
                try:
                    with redirect_stdout(io.StringIO()):
                        m.main(self.ask_args(config, d, arm, ticket, "may the test sleep?"))
                except BaseException as e:  # a thread must not lose a failure
                    errors.append(e)

            threads = [threading.Thread(target=go, args=a) for a in (("yard", "7"), ("old", "7"))]
            for t in threads:
                t.start()
            for t in threads:
                t.join()
            self.assertEqual(errors, [])
            with open(os.path.join(d, "log")) as f:
                log = [json.loads(line) for line in f]
        self.assertEqual(sorted(e["id"] for e in log), [1, 2])
        self.assertEqual(sorted(e["match"] is None for e in log), [False, True])

    def test_a_dropped_pairs_rulings_are_marked_and_never_replayed(self):
        with tempfile.TemporaryDirectory() as d:
            fresh = {"match": None, "answer": "No.", "cost_usd": 1}
            config = self.role_config(d, fresh, {"match": None, "answer": "Again.", "cost_usd": 1, "also_asked_dropped": 1})
            with redirect_stdout(io.StringIO()):
                m.main(self.ask_args(config, d, "yard", "7", "q"))
                m.main(["drop", "--ticket", "7", "--log", os.path.join(d, "log")])
                m.main(self.ask_args(config, d, "yard", "8", "q"))
            with open(os.path.join(d, "seen")) as f:
                seen = [json.loads(line) for line in f]
            self.assertEqual(seen[1][0]["dropped"], True)
            self.assertNotIn("arm", seen[1][0])
            with open(os.path.join(d, "log")) as f:
                log = [json.loads(line) for line in f]
            self.assertEqual((log[1]["match"], log[1]["answer"], log[1]["also_asked_dropped"]), (None, "Again.", 1))
            # A role that matches a dropped ruling anyway is refused.
            config = self.role_config(d, fresh, {"match": 1, "answer": "", "cost_usd": 0})
            with self.assertRaises(SystemExit):
                with redirect_stdout(io.StringIO()):
                    m.main(self.ask_args(config, d, "old", "9", "q"))

    def test_a_wrapped_reply_is_unwrapped(self):
        got = m._reply(json.dumps({"result": '```json\n{"match": null, "answer": "Yes."}\n```', "total_cost_usd": 0.3}))
        self.assertEqual(got, {"match": None, "answer": "Yes.", "cost_usd": 0.3})


class NoHostNames(unittest.TestCase):
    PATTERNS = [re.compile(r"/(?:Users|home)/"), re.compile(r"(?<!\w)~/\w"), re.compile(r"\b[\w-]+\.local\b"),
                re.compile(r"/private/var/")]

    def test_the_patterns_catch_representative_names(self):
        for text in ("/Users/someone/work", "/home/runner/x", "cd ~/work", "host.local", "/private/var/folders"):
            self.assertTrue(any(p.search(text) for p in self.PATTERNS), text)

    def test_nothing_names_a_home_path_or_host(self):
        for name in os.listdir(HERE):
            path = os.path.join(HERE, name)
            if not os.path.isfile(path):
                continue
            with open(path, encoding="utf-8") as f:
                text = f.read()
            for pattern in self.PATTERNS:
                # The patterns above are the one place their own text may appear.
                if name == "test_measure.py":
                    text = text.split("class NoHostNames")[0]
                self.assertIsNone(pattern.search(text), name)


class NewTest(unittest.TestCase):
    def make_repo(self, d, base_files, head_files):
        repo = os.path.join(d, "r")
        os.makedirs(repo)
        git(repo, "init", "-q")
        for files in (base_files, head_files):
            for name, body in files.items():
                os.makedirs(os.path.dirname(os.path.join(repo, name)), exist_ok=True)
                with open(os.path.join(repo, name), "w") as f:
                    f.write(body)
            git(repo, "add", ".")
            git(repo, "commit", "-qm", "c")
        return repo

    CMD = {"test_files": r"(^|/)tests/[^/]+\.py$", "test_name": r"def (test_\w+)", "ran": "running [1-9]"}

    def conf(self, command):
        c = cfg()
        c["new_test"] = dict(self.CMD, command=command)
        return c

    def test_runs_each_added_test_at_the_base_without_the_production_change(self):
        with tempfile.TemporaryDirectory() as d:
            repo = self.make_repo(d, {"lib.txt": "old\n", "tests/t.py": "def test_kept(): pass\n"},
                                  {"lib.txt": "new\n", "tests/t.py": "def test_kept(): pass\ndef test_new(): pass\n"})
            # The test passes only where lib.txt says new: the production change must not be applied.
            c = self.conf("sh -c 'echo running 1 test; grep -q new lib.txt # {test} {file}'")
            self.assertEqual(m.new_tests(c, repo, "HEAD~1", "HEAD"), ({"tests/t.py::test_new": "fails"}, None))
            c["new_test"]["command"] = "true"
            self.assertEqual(m.new_tests(c, repo, "HEAD~1", "HEAD")[1], "the test command cannot select one test")
            self.assertEqual(m.new_tests(c, repo, "HEAD", "HEAD")[1], "the diff adds no test")

    def test_the_shipped_pattern_applies_test_files_and_not_sources(self):
        pattern = CFG["new_test"]["test_files"]
        self.assertTrue(re.search(pattern, "tests/api.rs"))
        self.assertTrue(re.search(pattern, "yard/tests/api.rs"))
        self.assertFalse(re.search(pattern, "src/store/runs.rs"))
        self.assertFalse(re.search(pattern, "src/lib.rs"))

    def test_a_test_in_a_source_file_leaves_the_field_unfilled(self):
        with tempfile.TemporaryDirectory() as d:
            repo = self.make_repo(d, {"src/a.py": "x = 1\n"}, {"src/a.py": "x = 2\ndef test_inline(): pass\n"})
            got = m.new_tests(self.conf("sh -c 'echo running 1 test; true # {test}'"), repo, "HEAD~1", "HEAD")
        self.assertEqual(got[0], {"src/a.py::test_inline": "not selected"})
        self.assertIn("src/a.py::test_inline", got[1])

    def test_two_files_adding_the_same_name_are_two_tests(self):
        with tempfile.TemporaryDirectory() as d:
            repo = self.make_repo(d, {"tests/a.py": "", "tests/b.py": ""},
                                  {"tests/a.py": "def test_x(): pass\n", "tests/b.py": "def test_x(): pass\n"})
            # Passes in a.py's run only: the command is given the file.
            c = self.conf("sh -c 'echo running 1 test; test {file} = tests/a.py # {test}'")
            got = m.new_tests(c, repo, "HEAD~1", "HEAD")
        self.assertEqual(got, ({"tests/a.py::test_x": "passes", "tests/b.py::test_x": "fails"}, None))

    def test_a_build_failure_is_a_failure_and_some_unselected_leaves_the_field_unfilled(self):
        with tempfile.TemporaryDirectory() as d:
            repo = self.make_repo(d, {"tests/a.py": ""}, {"tests/a.py": "def test_x(): pass\ndef test_y(): pass\n"})
            broken = m.new_tests(self.conf("sh -c 'echo error: could not compile >&2; exit 101 # {test}'"), repo, "HEAD~1", "HEAD")
            self.assertEqual(broken, ({"tests/a.py::test_x": "fails", "tests/a.py::test_y": "fails"}, None))
            # Only test_x is selected by the command; test_y runs nothing and exits 0.
            half = m.new_tests(self.conf("sh -c 'test {test} = test_x && echo running 1 test; exit 0'"), repo, "HEAD~1", "HEAD")
        self.assertEqual(half[0], {"tests/a.py::test_x": "passes", "tests/a.py::test_y": "not selected"})
        self.assertIn("tests/a.py::test_y", half[1])


if __name__ == "__main__":
    unittest.main()
