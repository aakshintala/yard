"""Tests of draw.py. Run: python3 -m unittest discover -s eval (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("draw", os.path.join(HERE, "draw.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

CUTOFF = "2026-11-15"
PIN = "a" * 40


def issue(n, size, type_="enhancement", **over):
    """A pool issue as pool.py writes it: closed after the cutoff, its lane started, its pin."""
    i = {"number": n, "title": "Ticket %d" % n, "closed": "2026-11-20T10:00:00Z", "started": "2026-11-19T09:00:00Z", "branch": "fix-%d" % n, "fix": n + 1000, "pin": PIN, "size": size, "type": type_, "user_visible": False}
    i.update(over)
    return i


def pool(issues, left_out=()):
    return {"product": "acme/widget", "cutoff": CUTOFF, "issues": issues, "left_out": [{"issue": n, "title": "x", "rules": [{"rule": "reopened", "why": "it was reopened"}]} for n in left_out]}


def wide_pool():
    """Eight closed issues per stratum, each with its lane started, types mixed so most
    seeds stand, plus one closed on the cutoff, one the pool left out and one of no type."""
    issues, n = [], 100
    for s in m.STRATA:
        for k in range(8):
            t = m.TYPES[k % 3]
            issues.append(issue(n, s, t, user_visible=(t == "bug"), pin="%040x" % n))
            n += 1
    issues.append(issue(n, "small", "bug", user_visible=True, closed=CUTOFF + "T23:00:00Z"))
    issues.append(issue(n + 1, "small", "bug", user_visible=True))
    issues.append(issue(n + 2, "small", m.OTHER, user_visible=None))
    return pool(issues, left_out=[n + 1])


def drawn(out):
    return {v["issue"] for v in out["pairs"].values()} | {r["issue"] for rs in out["reserves"].values() for r in rs}


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = os.path.join(self.tmp.name, "run1")
        # A clone of the product: the pin and one commit after it.
        self.repo = os.path.join(self.tmp.name, "clone")
        git = lambda *a: subprocess.run(["git", "-C", self.repo, *a], capture_output=True, text=True, check=True).stdout.strip()
        os.mkdir(self.repo)
        git("init", "-q", "-b", "main")
        git("-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "before")
        self.before = git("rev-parse", "HEAD")
        git("-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "pin")
        self.pin = git("rev-parse", "HEAD")
        git("-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "the fix")
        self.later = git("rev-parse", "HEAD")
        self.lanes = os.path.join(self.tmp.name, "lanes.tsv")
        with open(self.lanes, "w") as f:
            f.write("issue\tbranch\tstarted\n777\tfiber/lane-777\t2026-11-19T09:00:00Z\n")

    def check(self):
        return self.run_cmd("check", "--dir", self.dir, "--repo-dir", self.repo, "--lanes", self.lanes)

    def run_cmd(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = m.main(list(argv))
        return code, out.getvalue(), err.getvalue()

    def make(self, p, seed=7):
        path = os.path.join(self.tmp.name, "pool.json")
        with open(path, "w") as f:
            json.dump(p, f)
        code, out, err = self.run_cmd("draw", "--pool", path, "--seed", str(seed), "--dir", self.dir)
        self.assertEqual(code, 0, err)
        return m.load_draw(self.dir)

    def real_pins(self, p):
        """The pool with every pin the clone's own pin commit, for tests that run the check."""
        for i in p["issues"]:
            i["pin"] = self.pin
        return p

    def write_texts(self, out):
        for path, e in m.frozen_texts(self.dir, out).items():
            with open(path, "w") as f:
                f.write("# %s\n\nThe frozen text.\n" % e["title"])


class Draw(Base):
    def test_the_draw_file_holds_the_sized_pool_the_seeds_the_10_by_stratum_and_checked_reserves(self):
        p = wide_pool()
        out = self.make(p)
        self.assertEqual(out["pool"], p)
        self.assertEqual(out["seeds"][-1]["result"], "stands")
        self.assertEqual(sorted(out["pairs"]), ["%02d" % n for n in range(1, 11)])
        self.assertEqual([out["pairs"]["%02d" % n]["stratum"] for n in range(1, 11)], ["small"] * 4 + ["medium"] * 4 + ["needs-plan"] * 2)
        by = {i["number"]: i for i in p["issues"]}
        # Pair numbers follow the seed's order within each stratum.
        seed = out["seeds"][-1]["seed"]
        small = [i for i in m.order(seed, [i for i in p["issues"] if i["size"] == "small" and not m.own_faults(p, i)])]
        self.assertEqual([out["pairs"]["%02d" % n]["issue"] for n in range(1, 5)], [i["number"] for i in small[:4]])
        self.assertEqual([r["issue"] for r in out["reserves"]["small"]], [i["number"] for i in small[4:6]])
        for s in m.STRATA:
            self.assertEqual(len(out["reserves"][s]), 2)
            for r in out["reserves"][s]:
                self.assertEqual(by[r["issue"]]["size"], s)
                self.assertEqual(len(r["checks"]), 2 + m.STRATA[s])
                self.assertTrue(all(r["checks"].values()), r["checks"])
        self.assertEqual(out["used"], [])

    def test_the_same_seed_gives_the_same_draw_and_left_out_issues_are_never_drawn(self):
        p = wide_pool()
        a, b = m.draw(p, 7, 100), m.draw(p, 7, 100)
        self.assertEqual(a, b)
        bad = {i["number"] for i in p["issues"] if m.own_faults(p, i)}
        self.assertEqual(bad, {124, 125})
        for seed in range(30):
            out = m.draw(p, seed, 100)
            self.assertFalse(bad & drawn(out), seed)

    def test_a_closed_pool_whose_lanes_started_fills_the_strata_by_closing_date(self):
        # Every issue's lane started, and many share files: neither stops a draw now.
        p = wide_pool()
        self.assertTrue(all(i["started"] and i["branch"] for i in p["issues"]))
        out = self.make(p)
        self.assertEqual(len(drawn(out)), 16)
        self.assertEqual(out["seeds"][-1]["skipped"], [])
        # Each pair and reserve carries its own pin from the pool, so pairs have different pins.
        by = {i["number"]: i for i in p["issues"]}
        pins = [v["pin"] for v in out["pairs"].values()]
        self.assertEqual(pins, [by[v["issue"]]["pin"] for v in out["pairs"].values()])
        self.assertEqual(len(set(pins)), 10)
        self.assertTrue(all(r["pin"] == by[r["issue"]]["pin"] for rs in out["reserves"].values() for r in rs))
        # The cutoff applies to the closing date: filed long before is fine, closed on the day is not.
        self.assertEqual(m.own_faults(p, issue(1, "small", filed="2025-01-01")), [])
        self.assertIn("closed on or before the cutoff", m.own_faults(p, issue(1, "small", closed=CUTOFF + "T23:59:59Z"))[0])

    def test_an_issue_of_no_type_counts_toward_none_and_a_bug_with_user_visible_unset_stops_the_draw(self):
        ten = [issue(n, "small", t, user_visible=True) for n, t in enumerate(["bug", "bug", "test-only", "test-only", "enhancement", m.OTHER] + [m.OTHER] * 4)]
        self.assertEqual(m.type_check(ten), "type check failed: 1 enhancement")
        p = wide_pool()
        next(i for i in p["issues"] if i["type"] == "bug")["user_visible"] = None
        with self.assertRaises(SystemExit) as e:
            self.make(p)
        self.assertIn("user_visible unset", str(e.exception))

    def test_a_failed_type_check_draws_again_with_the_seed_plus_one_and_every_seed_is_recorded(self):
        # Small holds only bugs and needs-plan only enhancements, so the draw turns on
        # how many tests medium gives: some seeds fail the type check (or leave a reserve that
        # would break it).
        issues, n = [], 100
        for k in range(6):
            issues.append(issue(n, "small", "bug", user_visible=True)); n += 1
        for t in ("test-only", "test-only", "test-only", "enhancement", "enhancement", "enhancement"):
            issues.append(issue(n, "medium", t)); n += 1
        for k in range(4):
            issues.append(issue(n, "needs-plan", "enhancement")); n += 1
        p = pool(issues)
        seed = next(s for s in range(200) if (m.draw_seed(p, s)[3] or "").startswith("type check failed") and m.draw_seed(p, s + 1)[3] is None)
        out = self.make(p, seed)
        self.assertEqual([(s["seed"], s["result"].split(":")[0]) for s in out["seeds"]], [(seed, "type check failed"), (seed + 1, "stands")])
        by = {i["number"]: i for i in issues}
        self.assertIsNone(m.type_check([by[v["issue"]] for v in out["pairs"].values()]))

    def test_the_type_check_wants_two_of_each_type_and_a_bug_a_user_sees(self):
        ten = [issue(n, "small", t) for n, t in enumerate(["bug", "bug", "test-only", "test-only", "enhancement", "enhancement"] + ["enhancement"] * 4)]
        self.assertEqual(m.type_check(ten), "type check failed: no bug whose fix a user sees")
        ten[0]["user_visible"] = True
        self.assertIsNone(m.type_check(ten))
        ten[2]["type"] = "bug"
        self.assertEqual(m.type_check(ten), "type check failed: 1 test-only")

    def test_a_short_pool_waits_and_writes_nothing(self):
        p = wide_pool()
        p["issues"] = [i for i in p["issues"] if i["size"] != "needs-plan"] + [issue(900 + k, "needs-plan") for k in range(3)]
        path = os.path.join(self.tmp.name, "pool.json")
        with open(path, "w") as f:
            json.dump(p, f)
        code, _, err = self.run_cmd("draw", "--pool", path, "--seed", "1", "--dir", self.dir)
        self.assertEqual(code, 2)
        self.assertIn("needs-plan has 3 of 4", err)
        self.assertFalse(os.path.exists(m.draw_path(self.dir)))

    def test_a_draw_is_made_once(self):
        self.make(wide_pool())
        with self.assertRaises(SystemExit):
            self.make(wide_pool(), 8)

    def test_an_unsized_issue_stops_the_draw(self):
        p = wide_pool()
        del p["issues"][0]["size"]
        with self.assertRaises(SystemExit):
            self.make(p)

    def test_check_names_each_missing_frozen_text(self):
        out = self.make(self.real_pins(wide_pool()))
        code, _, err = self.check()
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("01.md: missing", err)
        self.assertIn("reserve-%s.md: missing" % out["reserves"]["small"][0]["issue"], err)
        self.write_texts(out)
        self.assertEqual(self.check()[0], 0)

    def test_reserves_take_pairs_11_to_16_in_the_order_used_and_pair_17_is_refused(self):
        out = self.make(self.real_pins(wide_pool()))
        self.write_texts(out)
        used = []
        for replaces in ("06", "02", "07", "09", "01", "10"):
            code, got, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", replaces)
            self.assertEqual(code, 0, err)
            used.append(json.loads(got))
        self.assertEqual([u["pair"] for u in used], ["11", "12", "13", "14", "15", "16"])
        self.assertEqual(used[0]["issue"], out["reserves"]["medium"][0]["issue"])
        self.assertEqual(used[2]["issue"], out["reserves"]["medium"][1]["issue"])
        self.assertEqual(used[1]["issue"], out["reserves"]["small"][0]["issue"])
        self.assertEqual(used[5]["issue"], out["reserves"]["needs-plan"][1]["issue"])
        after = m.load_draw(self.dir)
        self.assertEqual([u["pair"] for u in after["used"]], ["11", "12", "13", "14", "15", "16"])
        self.assertTrue(after["pairs"]["06"]["dropped"])
        self.assertEqual(after["pairs"]["11"]["replaces"], "06")
        self.assertEqual(after["used"][3]["stratum"], "needs-plan")
        with open(os.path.join(self.dir, "11.md")) as f:
            self.assertEqual(f.readline().strip(), "# Ticket %d" % used[0]["issue"])
        with open(os.path.join(self.dir, "16.md")) as f:
            self.assertEqual(f.readline().strip(), "# Ticket %d" % used[5]["issue"])
        self.assertEqual(self.check()[0], 0)
        # Every stratum is spent. Only a reserve that is somehow left would take pair 17.
        after["reserves"]["small"].append({"issue": 9999, "title": "Issue 9999", "checks": {}})
        m.save_draw(self.dir, after)
        with open(m.reserve_text(self.dir, 9999), "w") as f:
            f.write("# Issue 9999\n")
        code, _, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("seventh reserve", err)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "17.md")))
        self.assertFalse(m.load_draw(self.dir)["pairs"]["03"].get("dropped"))

    def test_a_reserve_that_breaks_the_type_check_in_place_of_a_pair_is_never_taken(self):
        # Small holds 2 bugs, 2 tests and 2 enhancements; the others only enhancements. A ten
        # that stands has exactly 2 bugs and 2 tests from small, so an enhancement reserve
        # would leave the ten short of a bug or a test once it replaced one of them.
        issues, n = [], 100
        for t in ("bug", "bug", "test-only", "test-only", "enhancement", "enhancement"):
            issues.append(issue(n, "small", t, user_visible=(t == "bug"))); n += 1
        for s, k in (("medium", 6), ("needs-plan", 4)):
            for _ in range(k):
                issues.append(issue(n, s, "enhancement")); n += 1
        p = pool(issues)
        seed = next(s for s in range(500) if m.draw_seed(p, s)[3] and "reserves" in m.draw_seed(p, s)[3])
        ten, reserves, skipped, reason = m.draw_seed(p, seed)
        self.assertIn("cannot fill its reserves", reason)
        self.assertTrue(any("breaks the type check" in s["why"] for s in skipped))
        with self.assertRaises(m.ShortPool):
            m.draw(p, 0, 300)
        # The check itself, on a hand-built ten.
        by = {i["number"]: i for i in issues}
        stands = [("small", by[100])] * 4 + [("medium", by[102]), ("medium", by[103]), ("medium", by[106]), ("medium", by[106])] + [("needs-plan", by[112])] * 2
        self.assertIsNone(m.type_check([i for _, i in stands]))
        self.assertIsNone(m.reserve_type_fault(stands, "medium", by[102]))
        self.assertIn("pair 05", m.reserve_type_fault(stands, "medium", by[106]))
        self.assertNotIn("pair 07", m.reserve_type_fault(stands, "medium", by[106]))

    def test_every_reserve_records_the_type_check_for_each_pair_it_may_replace(self):
        out = self.make(wide_pool())
        for st, rs in out["reserves"].items():
            for r in rs:
                typed = {k: v for k, v in r["checks"].items() if k.startswith("the type check holds")}
                self.assertEqual(len(typed), m.STRATA[st])
                self.assertTrue(all(typed.values()), r)

    def test_the_draw_keeps_trying_seeds_past_100_by_default(self):
        # Medium holds 3 tests. A ten that stands has all 3 (with 2, a reserve would have to
        # be the one test left, and there are 2 reserves), about 1 seed in 1000.
        issues, n = [], 100
        for _ in range(30):
            issues.append(issue(n, "small", "bug", user_visible=True)); n += 1
        for k in range(30):
            issues.append(issue(n, "medium", "test-only" if k < 3 else "enhancement")); n += 1
        for _ in range(6):
            issues.append(issue(n, "needs-plan", "enhancement")); n += 1
        p = pool(issues)
        first = next(s for s in range(100000) if m.draw_seed(p, s)[3] is None)
        self.assertGreaterEqual(first, 100)
        path = os.path.join(self.tmp.name, "pool.json")
        with open(path, "w") as f:
            json.dump(p, f)
        code, _, err = self.run_cmd("draw", "--pool", path, "--seed", "0", "--dir", self.dir)
        self.assertEqual(code, 0, err)
        out = m.load_draw(self.dir)
        self.assertEqual(out["seeds"][-1]["seed"], first)
        self.assertEqual(len(out["seeds"]), first + 1)

    def test_an_interrupted_use_reserve_is_finished_by_running_it_again(self):
        out = self.make(self.real_pins(wide_pool()))
        self.write_texts(out)
        real = m.save_draw
        with mock.patch.object(m, "save_draw", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        # The record is as it was and the reserve's text is still where the draw looks for it.
        self.assertEqual(m.load_draw(self.dir)["used"], [])
        self.assertEqual(self.check()[0], 0)
        code, got, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(got)["pair"], "11")
        self.assertEqual(self.check()[0], 0)
        self.assertTrue(os.path.exists(os.path.join(self.dir, "11.md")))

    def test_a_stratum_with_no_reserve_left_logs_an_empty_place_and_is_not_a_fault(self):
        self.write_texts(self.make(wide_pool()))
        for replaces in ("01", "02"):
            self.assertEqual(self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", replaces)[0], 0)
        code, got, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(got), {"pair": None, "empty": "03", "stratum": "small"})
        self.assertIn("left empty", err)
        after = m.load_draw(self.dir)
        self.assertEqual(len(after["used"]), 2)
        self.assertEqual(after["empty"], [{"replaces": "03", "stratum": "small"}])
        self.assertTrue(after["pairs"]["03"]["dropped"])
        # The next reserve used elsewhere still takes the next number: an empty place uses none.
        code, got, _ = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "05")
        self.assertEqual(json.loads(got)["pair"], "13")
        # The same pair is not logged twice.
        with self.assertRaises(SystemExit):
            self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        self.assertEqual(len(m.load_draw(self.dir)["empty"]), 1)



class FrozenText(Base):
    BAD = "Per RULING-4040-1 and D-12-3, see #412, issue 413 and PR 415. The fix is %s on fiber/lane-777."

    def drawn_with_real_pins(self):
        p = wide_pool()
        # Room to pass over: six more of each stratum, two of each type.
        p["issues"] += [issue(200 + 10 * j + k, s, m.TYPES[k % 3], user_visible=(k % 3 == 0)) for j, s in enumerate(m.STRATA) for k in range(6)]
        for i in p["issues"]:
            i["pin"] = self.pin
        out = self.make(p)
        self.write_texts(out)
        return p, out

    def test_check_names_each_string_section_4_rejects(self):
        self.drawn_with_real_pins()
        with open(os.path.join(self.dir, "03.md"), "a") as f:
            f.write(self.BAD % self.later[:12] + " It broke after %s, and %s; 2026111 runs.\n" % (self.pin[:10], self.before))
        code, _, err = self.check()
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("03.md rejects", err)
        for s, why in (
            ("RULING-4040-1", "a ruling id"),
            ("D-12-3", "a ruling id"),
            ("#412", "an issue or pull request number"),
            ("issue 413", "an issue number"),
            ("PR 415", "a pull request number"),
            (self.later[:12], "a commit after the pin"),
            ("fiber/lane-777", "a lane branch name"),
        ):
            self.assertIn("%r (%s" % (s, why), err)
        # The pin, a commit before it and a plain number are not rejected.
        for s in (self.pin[:10], self.before, "2026111"):
            self.assertNotIn(repr(s), err)
        self.assertNotIn("01.md rejects", err)

    def test_pass_over_takes_the_next_issue_in_the_seeds_order_and_logs_the_one_passed_over(self):
        p, out = self.drawn_with_real_pins()
        seed = out["seeds"][-1]["seed"]
        gone = out["pairs"]["02"]["issue"]
        with open(os.path.join(self.dir, "02.md"), "a") as f:
            f.write(self.BAD % self.later[:12])
        code, got, err = self.run_cmd("pass-over", "--dir", self.dir, "--issue", str(gone), "--repo-dir", self.repo, "--lanes", self.lanes)
        self.assertEqual(code, 0, err)
        taken = json.loads(got)["taken"]
        after = m.load_draw(self.dir)
        self.assertEqual(after["pairs"]["02"], {"issue": taken, "title": "Ticket %d" % taken, "pin": self.pin, "stratum": "small"})
        (log,) = after["passed_over"]
        self.assertEqual((log["issue"], log["slot"], log["taken"]), (gone, "pair 02", taken))
        self.assertIn(["fiber/lane-777", "a lane branch name"], log["rejects"])
        # The next in the seed's order: every issue before it not in the draw was skipped for a rule.
        before = [i["number"] for i in m.eligible(p, seed, "small")]
        earlier = [n for n in before[: before.index(taken)] if n not in drawn(out)]
        self.assertEqual([s["issue"] for s in log["skipped"]], earlier)
        # The draw is checked again: it stands and every reserve still holds.
        by = {i["number"]: i for i in p["issues"]}
        self.assertIsNone(m.type_check([by[v["issue"]] for v in after["pairs"].values()]))
        self.assertTrue(all(all(r["checks"].values()) for rs in after["reserves"].values() for r in rs))
        # The text passed over is kept aside; the triage role writes 02.md for the new issue.
        self.assertTrue(os.path.exists(os.path.join(self.dir, "passed-over-%d.md" % gone)))
        self.assertIn("02.md: missing", self.check()[2])
        self.write_texts(after)
        self.assertEqual(self.check()[0], 0)

    def test_pass_over_replaces_a_reserve_in_its_place_and_refuses_a_text_that_passes(self):
        p, out = self.drawn_with_real_pins()
        first, second = [r["issue"] for r in out["reserves"]["small"]]
        with self.assertRaises(SystemExit):
            self.run_cmd("pass-over", "--dir", self.dir, "--issue", str(first), "--repo-dir", self.repo, "--lanes", self.lanes)
        with open(m.reserve_text(self.dir, first), "a") as f:
            f.write("Fixed in %s.\n" % self.later)
        code, got, err = self.run_cmd("pass-over", "--dir", self.dir, "--issue", str(first), "--repo-dir", self.repo, "--lanes", self.lanes)
        self.assertEqual(code, 0, err)
        taken = json.loads(got)["taken"]
        after = m.load_draw(self.dir)
        self.assertEqual([r["issue"] for r in after["reserves"]["small"]], [taken, second])
        self.assertEqual(after["passed_over"][0]["slot"], "reserve of small")
        self.assertNotIn(taken, drawn(out))
        self.assertIn("reserve-%d.md: missing" % taken, self.check()[2])

    def test_pass_over_is_refused_once_a_reserve_has_been_used(self):
        _, out = self.drawn_with_real_pins()
        self.assertEqual(self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "01")[0], 0)
        with open(os.path.join(self.dir, "02.md"), "a") as f:
            f.write(self.BAD % self.later[:12])
        with self.assertRaises(SystemExit):
            self.run_cmd("pass-over", "--dir", self.dir, "--issue", str(out["pairs"]["02"]["issue"]), "--repo-dir", self.repo, "--lanes", self.lanes)

    def test_a_commit_after_the_pin_is_rejected_in_capitals_and_as_an_all_digit_abbreviation(self):
        self.drawn_with_real_pins()
        tree = subprocess.run(["git", "-C", self.repo, "rev-parse", "HEAD^{tree}"], capture_output=True, text=True, check=True).stdout.strip()
        env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.com", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.com", GIT_AUTHOR_DATE="2026-11-20T00:00:00Z", GIT_COMMITTER_DATE="2026-11-20T00:00:00Z")
        for k in range(20000):
            sha = subprocess.run(["git", "-C", self.repo, "commit-tree", tree, "-p", self.pin, "-m", "after %d" % k], capture_output=True, text=True, check=True, env=env).stdout.strip()
            if sha[:7].isdigit():
                break
        else:
            self.fail("no all-digit commit abbreviation found")
        with open(os.path.join(self.dir, "03.md"), "a") as f:
            f.write("Upper %s and digits %s and a plain 2026111.\n" % (self.later[:12].upper(), sha[:7]))
        code, _, err = self.check()
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("%r (a commit after the pin" % self.later[:12].upper(), err)
        self.assertIn("%r (a commit after the pin" % sha[:7], err)
        self.assertNotIn("'2026111'", err)

    def test_a_missing_shallow_or_wrong_clone_fails_the_check_instead_of_passing_it(self):
        self.drawn_with_real_pins()
        self.assertEqual(self.check()[0], 0)
        code, _, err = self.run_cmd("check", "--dir", self.dir, "--repo-dir", os.path.join(self.tmp.name, "nowhere"), "--lanes", self.lanes)
        self.assertEqual((code, "not a git clone" in err), (m.SETUP_FAULT, True), err)
        elsewhere = os.path.join(self.tmp.name, "other")
        os.mkdir(elsewhere)
        subprocess.run(["git", "-C", elsewhere, "init", "-q"], check=True)
        code, _, err = self.run_cmd("check", "--dir", self.dir, "--repo-dir", elsewhere, "--lanes", self.lanes)
        self.assertEqual((code, "is not a commit of" in err), (m.SETUP_FAULT, True), err)
        shallow = os.path.join(self.tmp.name, "shallow")
        subprocess.run(["git", "clone", "-q", "--depth", "1", "file://" + self.repo, shallow], check=True, capture_output=True)
        code, _, err = self.run_cmd("check", "--dir", self.dir, "--repo-dir", shallow, "--lanes", self.lanes)
        self.assertEqual((code, "shallow" in err), (m.SETUP_FAULT, True), err)
        # A failing git is a fault too, not "no commit found".
        with mock.patch.object(m, "git_run", return_value=subprocess.CompletedProcess([], 128, "", "fatal: bad")):
            with self.assertRaises(m.SetupFault):
                m.after_pin(self.repo, "1234567", self.pin)

    def test_a_failing_shallow_probe_fails_the_check_instead_of_passing_it(self):
        self.drawn_with_real_pins()
        self.assertEqual(self.check()[0], 0)
        real = m.git_run

        def git(repo_dir, *a):
            if a[:2] == ("rev-parse", "--is-shallow-repository"):
                return subprocess.CompletedProcess([], 129, "", "fatal: probe broke")
            return real(repo_dir, *a)

        with mock.patch.object(m, "git_run", side_effect=git):
            code, _, err = self.check()
        self.assertEqual((code, "probe broke" in err), (m.SETUP_FAULT, True), err)

    def test_a_cat_file_failure_after_a_successful_disambiguation_is_a_fault_not_a_pass(self):
        self.drawn_with_real_pins()

        def git(repo_dir, *a):
            if a[0] == "rev-parse":
                return subprocess.CompletedProcess([], 0, "%040x\n" % 1, "")
            return subprocess.CompletedProcess([], 128, "", "fatal: cat-file broke")

        with mock.patch.object(m, "git_run", side_effect=git):
            with self.assertRaisesRegex(m.SetupFault, "cat-file"):
                m.after_pin(self.repo, "1234567", self.pin)

    def test_a_number_of_another_repository_is_let_through_and_the_products_is_not(self):
        out = self.drawn_with_real_pins()[1]
        with open(os.path.join(self.dir, "04.md"), "a") as f:
            f.write("Needs https://github.com/other/dep/issues/5 and other/dep#7, not https://github.com/acme/widget/pull/9 or acme/widget#10.\n")
        code, _, err = self.check()
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("'https://github.com/acme/widget/pull/9'", err)
        self.assertIn("'acme/widget#10'", err)
        self.assertNotIn("other/dep", err)

    def test_pass_over_is_refused_once_the_run_start_is_recorded_though_no_reserve_is_used(self):
        _, out = self.drawn_with_real_pins()
        code, got, err = self.run_cmd("start", "--dir", self.dir)
        self.assertEqual(code, 0, err)
        self.assertRegex(json.loads(got)["started"], r"^\d{4}-\d\d-\d\dT")
        with self.assertRaises(SystemExit):
            self.run_cmd("start", "--dir", self.dir)
        with open(os.path.join(self.dir, "02.md"), "a") as f:
            f.write(self.BAD % self.later[:12])
        before = m.load_draw(self.dir)
        with self.assertRaises(SystemExit) as e:
            self.run_cmd("pass-over", "--dir", self.dir, "--issue", str(out["pairs"]["02"]["issue"]), "--repo-dir", self.repo, "--lanes", self.lanes)
        self.assertIn("the run has started", str(e.exception))
        self.assertEqual(m.load_draw(self.dir), before)

    def test_an_interrupted_pass_over_is_finished_by_running_it_again(self):
        _, out = self.drawn_with_real_pins()
        gone = out["pairs"]["02"]["issue"]
        argv = ("pass-over", "--dir", self.dir, "--issue", str(gone), "--repo-dir", self.repo, "--lanes", self.lanes)
        with open(os.path.join(self.dir, "02.md"), "a") as f:
            f.write(self.BAD % self.later[:12])
        # Interrupted before the draw is saved: 02.md is still there and the run goes through.
        with mock.patch.object(m, "save_draw", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.run_cmd(*argv)
        self.assertTrue(os.path.exists(os.path.join(self.dir, "02.md")))
        self.assertEqual(m.load_draw(self.dir)["passed_over"], [])
        # Interrupted after the draw is saved, before the old text is removed.
        with mock.patch.object(m.os, "remove", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.run_cmd(*argv)
        self.assertEqual(len(m.load_draw(self.dir)["passed_over"]), 1)
        self.assertTrue(os.path.exists(os.path.join(self.dir, "02.md")))
        code, _, err = self.run_cmd(*argv)
        self.assertEqual(code, 0, err)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "02.md")))
        self.assertTrue(os.path.exists(os.path.join(self.dir, "passed-over-%d.md" % gone)))
        self.assertEqual(len(m.load_draw(self.dir)["passed_over"]), 1)
        # Once the role has written the new text, running it again leaves that text alone.
        after = m.load_draw(self.dir)
        self.write_texts(after)
        self.assertEqual(self.run_cmd(*argv)[0], 0)
        self.assertTrue(os.path.exists(os.path.join(self.dir, "02.md")))
        self.assertEqual(self.check()[0], 0)


if __name__ == "__main__":
    unittest.main()
