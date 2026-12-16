"""Tests of verdict_measures.py. Run: python3 -m unittest discover -s eval (from yard/)."""
import importlib.util
import io
import json
import os
import sqlite3
import tempfile
import unittest
from contextlib import redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("verdict_measures", os.path.join(HERE, "verdict_measures.py"))
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)

DAY = 86400 * 1000
NOW = 100 * DAY


class Store:
    def __init__(self, tmp):
        self.path = os.path.join(tmp, "yard.db")
        self.db = sqlite3.connect(self.path)
        self.db.executescript(
            """
            CREATE TABLE tickets (id INTEGER PRIMARY KEY, repo TEXT);
            CREATE TABLE events (seq INTEGER PRIMARY KEY, ticket_id INTEGER, name TEXT, payload TEXT, at INTEGER);
            INSERT INTO tickets VALUES (1, 'r'), (2, 'r'), (3, 'other'), (4, 'r');
            """
        )
        self.seq = 0

    def event(self, ticket, name, payload, at):
        self.seq += 1
        self.db.execute("INSERT INTO events VALUES (?, ?, ?, ?, ?)", [self.seq, ticket, name, json.dumps(payload), at])

    def run(self, *args):
        self.db.commit()
        out = io.StringIO()
        with redirect_stdout(out):
            vm.main(["--db", self.path, "--now-ms", str(NOW)] + list(args))
        return json.loads(out.getvalue())


def failing(tests, other):
    return {"tests": tests, "other": other}


class Report(unittest.TestCase):
    def test_a_week_is_counted_and_set_against_the_four_before(self):
        week = NOW - 2 * DAY
        earlier = NOW - 10 * DAY
        with tempfile.TemporaryDirectory() as tmp:
            s = Store(tmp)
            # A merged ticket: a forgiven head, 1.5 runner-hours over two runs.
            s.event(1, "verdict.posted", {"head": "h0", "state": "pending", "runs": [[1, 1]]}, week)
            s.event(1, "verdict.posted", {
                "head": "h1", "state": "success", "forgiven": ["a", "b"], "main_commit": "m",
                "main_failing": [{}], "main_red": True, "runs": [[1, 1], [2, 1]],
                "runner_seconds": [[1, 1, 3600], [2, 1, 1800]], "failures": failing([{}, {}], []),
            }, week)
            s.event(1, "merge.done", {"pr": 1}, week + 1)
            # Main red only on a build job; the PR failed clippy.
            s.event(2, "verdict.posted", {
                "head": "h2", "state": "failure", "main_commit": "m", "main_failing": [], "main_red": True,
                "runs": [[3, 1]], "failures": failing([], ["clippy ended failure"]),
            }, week)
            # Green main; a head that never read main; and another repo's.
            s.event(2, "verdict.posted", {
                "head": "h3", "state": "failure", "main_commit": "m", "main_failing": [], "main_red": False,
                "runs": [[4, 1]], "failures": failing([{}], ["build ended failure"]),
            }, week)
            s.event(2, "verdict.posted", {
                "head": "h4", "state": "failure", "runs": [[5, 1]], "failures": failing([{}], []),
            }, week)
            s.event(3, "verdict.posted", {
                "head": "h5", "state": "failure", "main_commit": "m", "main_red": True,
                "failures": failing([], ["x"]),
            }, week)
            s.event(1, "verdict.masked", {"test": "a", "pr": 1}, week + 2)
            # The week before: one merge on 1 run of 7200s.
            s.event(4, "verdict.posted", {
                "head": "h6", "state": "success", "runs": [[6, 1]], "runner_seconds": [[6, 1, 7200]],
                "failures": failing([], []),
            }, earlier)
            s.event(4, "merge.done", {"pr": 2}, earlier + 1)
            out = s.run("--repo", "r")
        w, b = out["week"], out["before"]
        self.assertEqual(w["failed_while_red"], 2)
        self.assertEqual(w["forgiven_only"], 1)
        self.assertEqual(w["other_job"], 1)
        self.assertEqual(w["failed_while_green"], 1)
        self.assertEqual(w["other_job_green"], 1)
        self.assertEqual((w["merged"], w["runs"], w["forgiven"], w["masked"]), (1, 2, 2, 1))
        self.assertEqual(w["runner_hours"], 1.5)
        self.assertEqual(w["runner_hours_per_merged"], 1.5)
        self.assertEqual(w["runs_per_merged"], 2)
        self.assertEqual((b["merged"], b["runs"], b["runner_hours"]), (1, 1, 2.0))
        self.assertEqual(b["weeks"], 4)

    def test_a_week_with_no_merge_has_no_per_ticket_figure(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Store(tmp).run()
        self.assertIsNone(out["week"]["runner_hours_per_merged"])
        self.assertEqual(out["week"]["merged"], 0)


if __name__ == "__main__":
    unittest.main()
