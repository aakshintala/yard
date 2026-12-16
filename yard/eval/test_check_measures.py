"""Tests of check_measures.py. Run: python3 -m unittest discover -s eval (from yard/)."""
import importlib.util
import io
import json
import os
import sqlite3
import tempfile
import unittest
from contextlib import redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("check_measures", os.path.join(HERE, "check_measures.py"))
cm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cm)

DAY = 86400 * 1000
NOW = 100 * DAY

SCOPED_LOG = """local-check: chose lib conductor::
local-check: repo-checks ok 4s
local-check: clippy ok 60s
local-check: build ok 120s
test conductor::drive::tests::a_check_passes ... ok
test conductor::drive::tests::a_receipt_is_kept ... ok
local-check: lib-tests ok 30s
local-check: total ok 214s base c0
"""
ALL_LOG = """local-check: chose all
local-check: build ok 100s
local-check: tests ok 400s
local-check: total ok 500s base c0
"""


class Store:
    def __init__(self, tmp):
        self.tmp = tmp
        self.path = os.path.join(tmp, "yard.db")
        self.db = sqlite3.connect(self.path)
        self.db.executescript(
            """
            CREATE TABLE runs (id INTEGER PRIMARY KEY, ticket_id INTEGER, host TEXT, started_at INTEGER);
            CREATE TABLE jobs (id INTEGER PRIMARY KEY, run_id INTEGER, kind TEXT, state TEXT, log TEXT,
              started_at INTEGER, ended_at INTEGER);
            CREATE TABLE events (seq INTEGER PRIMARY KEY, ticket_id INTEGER, name TEXT, payload TEXT, at INTEGER);
            """
        )
        self.seq = 0

    def job(self, id, host, log_text, secs, at=NOW - DAY, kind="check"):
        log = os.path.join(self.tmp, "job-%d.log" % id)
        if log_text is not None:
            with open(log, "w") as f:
                f.write(log_text)
        self.db.execute("INSERT OR IGNORE INTO runs VALUES (?, 1, ?, ?)", [id, host, at])
        self.db.execute(
            "INSERT INTO jobs VALUES (?, ?, ?, 'succeeded', ?, ?, ?)", [id, id, kind, log, at, at + secs * 1000]
        )

    def event(self, name, payload, at=NOW - DAY):
        self.seq += 1
        self.db.execute("INSERT INTO events VALUES (?, 1, ?, ?, ?)", [self.seq, name, json.dumps(payload), at])

    def run(self, *args):
        self.db.commit()
        out = io.StringIO()
        with redirect_stdout(out):
            cm.main(["--db", self.path, "--now-ms", str(NOW)] + list(args))
        return json.loads(out.getvalue())


class MissRate(unittest.TestCase):
    def test_a_ci_failure_splits_by_whether_the_check_chose_the_test(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Store(tmp)
            s.job(1, "box", SCOPED_LOG, 214)
            s.job(2, "box", SCOPED_LOG, 214)
            s.job(3, "box", ALL_LOG, 500)
            s.job(4, "box", None, 10)
            for job, commit in [(1, "a1"), (2, "b1"), (3, "c1"), (4, "d1")]:
                s.event("check.done", {"job": job, "commit": commit})
            s.event("check.done", {"job": 5, "commit": "e1"})
            # Chosen and failed in CI anyway: the check ran it.
            s.event("cache.suspect", {"commit": "a1", "job": 1, "host": "box",
                                      "tests": ["conductor::drive::tests::a_check_passes"]})
            # Missed: a test of a module the check did not choose.
            s.event("cache.suspect", {"commit": "b1", "job": 2, "host": "box",
                                      "tests": ["conductor::drive::tests::a_check_passes", "store::tests::other"]})
            # Every test chosen.
            s.event("cache.suspect", {"commit": "c1", "job": 3, "host": "box", "tests": ["store::tests::other"]})
            # Its log is gone.
            s.event("cache.suspect", {"commit": "d1", "job": 4, "host": "box", "tests": ["x"]})
            m5 = s.run()["scoped_miss_rate"]
        self.assertEqual(m5["heads_passed"], 5)
        self.assertEqual(m5["heads_failed_ci"], 4)
        self.assertEqual(m5["heads_caught_by_choice"], 2)
        self.assertEqual(m5["heads_missed"], 1)
        self.assertEqual(m5["heads_unknown"], 1)
        self.assertEqual(m5["miss_rate"], round(1 / 3, 3))
        b1 = [h for h in m5["heads"] if h["commit"] == "b1"][0]
        self.assertEqual(b1["missed"], ["store::tests::other"])
        self.assertEqual(b1["chosen"], ["conductor::drive::tests::a_check_passes"])

    def test_a_test_whose_name_is_a_prefix_of_one_run_is_not_chosen(self):
        self.assertFalse(cm.chosen(SCOPED_LOG, "conductor::drive::tests::a_check"))
        self.assertTrue(cm.chosen(ALL_LOG, "anything"))

    def test_one_commit_checked_on_two_tickets_is_one_head(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Store(tmp)
            s.job(1, "box", SCOPED_LOG, 214)
            s.job(2, "box", SCOPED_LOG, 214)
            s.event("check.done", {"job": 1, "commit": "abc"})
            s.event("check.done", {"job": 2, "commit": "abc"})
            for job in (1, 2):
                s.event("cache.suspect", {"commit": "abc", "job": job, "tests": ["store::tests::other"]})
            m5 = s.run()["scoped_miss_rate"]
        self.assertEqual(m5["heads_passed"], 1)
        self.assertEqual(m5["heads_failed_ci"], 1)
        self.assertEqual(m5["heads_missed"], 1)
        self.assertEqual(m5["miss_rate"], 1.0)

    def test_chose_all_does_not_cover_the_apps_live_tests(self):
        self.assertTrue(cm.chosen(ALL_LOG, "store::tests::other"))
        self.assertFalse(cm.chosen(ALL_LOG, "live_tests::a_board_loads"))
        ran = ALL_LOG + "test live_tests::a_board_loads ... ok\n"
        self.assertTrue(cm.chosen(ran, "live_tests::a_board_loads"))

    def test_events_before_the_window_are_left_out(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Store(tmp)
            s.job(1, "box", SCOPED_LOG, 214)
            s.event("check.done", {"job": 1, "commit": "a1"}, at=NOW - 30 * DAY)
            s.event("cache.suspect", {"commit": "a1", "job": 1, "tests": ["store::x"]}, at=NOW - 30 * DAY)
            self.assertEqual(s.run()["scoped_miss_rate"]["heads_failed_ci"], 0)
            self.assertEqual(s.run("--days", "0")["scoped_miss_rate"]["heads_missed"], 1)


class CheckTime(unittest.TestCase):
    def test_the_check_time_and_its_parts_per_host(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Store(tmp)
            s.job(1, "box", SCOPED_LOG, 220)
            s.job(2, "box", ALL_LOG, 510)
            s.job(3, "mac", ALL_LOG, 600)
            s.job(4, "box", "", 999, kind="build")
            m6 = s.run()["check_time"]
        self.assertEqual(sorted(m6), ["box", "mac"])
        box = m6["box"]
        self.assertEqual(box["check_secs"], {"n": 2, "median": 365.0, "max": 510.0})
        self.assertEqual(box["local_check_total_secs"], {"n": 2, "median": 357.0, "max": 500})
        self.assertEqual(box["parts_secs"]["build"], {"n": 2, "median": 110.0, "max": 120})
        self.assertEqual(box["parts_secs"]["clippy"], {"n": 1, "median": 60, "max": 60})
        self.assertNotIn("total", box["parts_secs"])

    def test_logs_are_read_from_the_log_root_by_name(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as copy:
            s = Store(tmp)
            s.job(1, "box", None, 220)
            with open(os.path.join(copy, "job-1.log"), "w") as f:
                f.write(SCOPED_LOG)
            self.assertIsNone(s.run()["check_time"]["box"]["local_check_total_secs"])
            m6 = s.run("--log-root", copy)["check_time"]
        self.assertEqual(m6["box"]["local_check_total_secs"]["max"], 214)


if __name__ == "__main__":
    unittest.main()
