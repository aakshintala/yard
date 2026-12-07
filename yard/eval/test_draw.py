"""Tests of draw.py. Run: python3 -m unittest discover -s eval (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("draw", os.path.join(HERE, "draw.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

CUTOFF = "2026-11-01"


def issue(n, size, type_="enhancement", files=None, **over):
    i = {"number": n, "title": "Issue %d" % n, "filed": "2026-11-20", "size": size, "type": type_, "user_visible": False, "files": files or ["src/f%d.rs" % n]}
    i.update({k: False for k in m.LEFT_OUT})
    i.update(over)
    return i


def pool(issues):
    return {"cutoff": CUTOFF, "issues": issues}


def wide_pool():
    """Eight issues per stratum, types mixed so most seeds stand, plus one issue that breaks
    each left-out rule on its own."""
    issues, n = [], 100
    for s in m.STRATA:
        for k in range(8):
            t = m.TYPES[k % 3]
            issues.append(issue(n, s, t, user_visible=(t == "bug")))
            n += 1
    for field in m.LEFT_OUT:
        issues.append(issue(n, "small", "bug", user_visible=True, **{field: True}))
        n += 1
    issues.append(issue(n, "small", "bug", user_visible=True, filed=CUTOFF))
    return pool(issues)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = os.path.join(self.tmp.name, "run1")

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

    def write_texts(self, out):
        for path, title in m.frozen_texts(self.dir, out).items():
            with open(path, "w") as f:
                f.write("# %s\n\nThe frozen text.\n" % title)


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
                self.assertEqual(len(r["checks"]), 2 + len(m.LEFT_OUT) + m.STRATA[s])
                self.assertTrue(all(r["checks"].values()), r["checks"])
        self.assertEqual(out["used"], [])

    def test_the_same_seed_gives_the_same_draw_and_left_out_issues_are_never_drawn(self):
        p = wide_pool()
        a, b = m.draw(p, 7, 100), m.draw(p, 7, 100)
        self.assertEqual(a, b)
        bad = {i["number"] for i in p["issues"] if m.own_faults(p, i)}
        self.assertEqual(len(bad), len(m.LEFT_OUT) + 1)
        for seed in range(30):
            out = m.draw(p, seed, 100)
            self.assertFalse(bad & set(m.held(out)), seed)

    def test_an_issue_whose_files_overlap_a_drawn_one_is_skipped_and_the_next_in_order_taken(self):
        p = wide_pool()
        for i in p["issues"]:
            i["files"] = ["src/shared.rs"] if i["number"] in (100, 108) else i["files"]
        for seed in range(30):
            out = m.draw(p, seed, 100)
            held = set(m.held(out))
            self.assertFalse({100, 108} <= held, seed)
            if {100, 108} & held:
                skipped = [s for s in out["seeds"][-1]["skipped"] if s["issue"] in (100, 108)]
                if skipped:
                    self.assertIn("overlap", skipped[0]["why"])
        files = [f for i in p["issues"] if i["number"] in m.held(m.draw(p, 3, 100)) for f in i["files"]]
        self.assertEqual(len(files), len(set(files)))

    def test_a_failed_type_check_draws_again_with_the_seed_plus_one_and_every_seed_is_recorded(self):
        # Small holds only bugs and needs-plan only enhancements, so the draw turns on
        # how many tests medium gives: some seeds fail the type check (or leave a reserve that
        # would break it).
        issues, n = [], 100
        for k in range(6):
            issues.append(issue(n, "small", "bug", user_visible=True)); n += 1
        for t in ("test", "test", "test", "enhancement", "enhancement", "enhancement"):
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
        ten = [issue(n, "small", t) for n, t in enumerate(["bug", "bug", "test", "test", "enhancement", "enhancement"] + ["enhancement"] * 4)]
        self.assertEqual(m.type_check(ten), "type check failed: no bug whose fix a user sees")
        ten[0]["user_visible"] = True
        self.assertIsNone(m.type_check(ten))
        ten[2]["type"] = "bug"
        self.assertEqual(m.type_check(ten), "type check failed: 1 test")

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
        out = self.make(wide_pool())
        code, _, err = self.run_cmd("check", "--dir", self.dir)
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("01.md: missing", err)
        self.assertIn("reserve-%s.md: missing" % out["reserves"]["small"][0]["issue"], err)
        self.write_texts(out)
        self.assertEqual(self.run_cmd("check", "--dir", self.dir)[0], 0)

    def test_reserves_take_pairs_11_to_16_in_the_order_used_and_pair_17_is_refused(self):
        out = self.make(wide_pool())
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
            self.assertEqual(f.readline().strip(), "# Issue %d" % used[0]["issue"])
        with open(os.path.join(self.dir, "16.md")) as f:
            self.assertEqual(f.readline().strip(), "# Issue %d" % used[5]["issue"])
        self.assertEqual(self.run_cmd("check", "--dir", self.dir)[0], 0)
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
        for t in ("bug", "bug", "test", "test", "enhancement", "enhancement"):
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
            issues.append(issue(n, "medium", "test" if k < 3 else "enhancement")); n += 1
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
        out = self.make(wide_pool())
        self.write_texts(out)
        real = m.save_draw
        with mock.patch.object(m, "save_draw", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        # The record is as it was and the reserve's text is still where the draw looks for it.
        self.assertEqual(m.load_draw(self.dir)["used"], [])
        self.assertEqual(self.run_cmd("check", "--dir", self.dir)[0], 0)
        code, got, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(got)["pair"], "11")
        self.assertEqual(self.run_cmd("check", "--dir", self.dir)[0], 0)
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


class FakeGh:
    """The product repo's issues: labels, bodies, comment bodies with ids, open or closed."""

    def __init__(self):
        self.labels, self.comments, self.ids, self.bodies, self.closed, self.calls = {}, {}, {}, {}, set(), []
        self.fail_comment = self.fail_view = False
        self.next_id = 500

    def comment(self, n, body):
        self.comments.setdefault(n, []).append(body)
        self.ids.setdefault(n, []).append(self.next_id)
        self.next_id += 1

    def __call__(self, *args, stdin=None):
        self.calls.append(args)
        if args[0] == "api":
            assert args[1:3] == ("-X", "DELETE") and args[3].startswith("repos/acme/widget/issues/comments/"), args
            cid = int(args[3].rsplit("/", 1)[1])
            for n, ids in self.ids.items():
                if cid in ids:
                    k = ids.index(cid)
                    del ids[k], self.comments[n][k]
                    return ""
            raise RuntimeError("no comment %d" % cid)
        n = int(args[2])
        assert args[args.index("-R") + 1] == "acme/widget", args
        if args[:2] == ("issue", "view"):
            if self.fail_view and n in self.fail_view:
                raise RuntimeError("gh issue view: network down")
            if args[-1] == "state":
                return json.dumps({"state": "CLOSED" if n in self.closed else "OPEN"})
            cs = [{"body": b, "url": "https://github.com/acme/widget/issues/%d#issuecomment-%d" % (n, i)} for b, i in zip(self.comments.get(n, ()), self.ids.get(n, ()))]
            return json.dumps({"labels": [{"name": l} for l in sorted(self.labels.get(n, ()))], "body": self.bodies.get(n, ""), "comments": cs})
        if args[:2] == ("issue", "edit") and "--add-label" in args:
            self.labels.setdefault(n, set()).add(args[args.index("--add-label") + 1])
        elif args[:2] == ("issue", "edit") and "--remove-label" in args:
            self.labels[n].discard(args[args.index("--remove-label") + 1])
        elif args[:2] == ("issue", "comment"):
            if self.fail_comment:
                raise RuntimeError("gh issue comment: network down")
            self.comment(n, stdin)
        return ""


class Hold(Base):
    def test_the_10_and_every_reserve_are_held_with_one_comment_naming_the_eval_and_released_after(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        want = set(m.held(out))
        self.assertEqual(len(want), 16)
        with mock.patch.object(m, "gh", fake):
            self.assertEqual(self.run_cmd("hold", "--dir", self.dir, "--product", "acme/widget")[0], 0)
            self.assertEqual({n for n, ls in fake.labels.items() if "blocked" in ls}, want)
            self.assertEqual(set(fake.comments), want)
            self.assertTrue(all(c == [m.COMMENT] for c in fake.comments.values()))
            self.assertIn("paired eval", m.COMMENT)
            # Holding again comments nothing more.
            self.run_cmd("hold", "--dir", self.dir, "--product", "acme/widget")
            self.assertTrue(all(len(c) == 1 for c in fake.comments.values()))
            code, text, _ = self.run_cmd("release", "--dir", self.dir, "--product", "acme/widget")
            self.assertEqual(code, 0)
            self.assertFalse(any(fake.labels.values()))
            self.assertFalse(any(fake.comments.values()))
            self.assertNotIn("left blocked", text)

    def hold_cmd(self):
        return self.run_cmd("hold", "--dir", self.dir, "--product", "acme/widget")

    def test_a_label_without_the_comment_is_finished_by_the_next_hold(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        first = m.held(out)[0]
        fake.labels[first] = {"blocked"}
        with mock.patch.object(m, "gh", fake):
            self.assertEqual(self.hold_cmd()[0], 0)
        self.assertEqual(fake.comments[first], [m.COMMENT])

    def test_a_hold_cut_off_between_the_label_and_the_comment_is_finished_by_the_next(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        fake.fail_comment = True
        with mock.patch.object(m, "gh", fake):
            with self.assertRaises(RuntimeError):
                self.hold_cmd()
            fake.fail_comment = False
            self.assertEqual(self.hold_cmd()[0], 0)
            self.assertEqual(set(fake.comments), set(m.held(out)))
            self.assertTrue(all(c == [m.COMMENT] for c in fake.comments.values()))
            self.hold_cmd()
            self.assertTrue(all(len(c) == 1 for c in fake.comments.values()))

    def release_cmd(self):
        return self.run_cmd("release", "--dir", self.dir, "--product", "acme/widget")

    def hold_then(self, fake, before=None, during=None):
        """Hold every issue (after `before(fake, issues)`), then `during(fake, issues)`, then
        release; returns the issues and release's output."""
        out = self.make(wide_pool())
        issues = m.held(out)
        if before:
            before(fake, issues)
        with mock.patch.object(m, "gh", fake):
            self.assertEqual(self.hold_cmd()[0], 0)
            if during:
                during(fake, issues)
            code, text, _ = self.release_cmd()
        self.assertEqual(code, 0)
        return issues, text

    def test_release_keeps_a_label_the_issue_carried_before_the_hold_and_lists_it(self):
        fake = FakeGh()
        issues, text = self.hold_then(fake, before=lambda f, iss: f.labels.update({iss[0]: {"blocked", "bug"}}))
        self.assertIn("#%s left blocked: blocked before the hold" % issues[0], text)
        self.assertIn("blocked", fake.labels[issues[0]])
        self.assertEqual(fake.comments[issues[0]], [])
        self.assertFalse(any("blocked" in fake.labels[n] for n in issues[1:]))
        self.assertFalse(any("#%s left blocked" % n in text or "#%s: left blocked" % n in text for n in issues[1:]))

    def test_release_keeps_the_label_when_the_issue_gained_an_open_blocker_during_the_run(self):
        fake = FakeGh()
        fake.closed.add(900)
        def gain(f, iss):
            f.bodies[iss[1]] = "Needs the parser first. Blocked on #901 and #900."
            f.comment(iss[2], "Blocked on #900, which has since closed.")
        issues, text = self.hold_then(fake, during=gain)
        self.assertIn("#%s left blocked: gained a blocker during the run" % issues[1], text)
        self.assertIn("blocked", fake.labels[issues[1]])
        self.assertEqual(fake.comments[issues[1]], [])
        # A blocker that has closed no longer holds the label.
        self.assertNotIn("blocked", fake.labels[issues[2]])
        self.assertNotIn("#%s left blocked" % issues[2], text)

    def test_release_keeps_the_label_and_lists_the_issue_when_the_check_cannot_be_made(self):
        fake = FakeGh()
        def cannot(f, iss):
            f.bodies[iss[3]] = "Blocked until the release is cut."
            f.bodies[iss[4]] = "Blocked on #901."
            f.fail_view = {901}
        issues, text = self.hold_then(fake, during=cannot)
        self.assertIn("#%s left blocked: the blocker check could not be made" % issues[3], text)
        self.assertIn("#%s left blocked: the blocker check could not be made" % issues[4], text)
        self.assertIn("blocked", fake.labels[issues[3]])
        self.assertIn("blocked", fake.labels[issues[4]])

    def test_release_without_a_record_of_the_hold_keeps_the_label_and_lists_the_issue(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        first = m.held(out)[0]
        fake.labels[first] = {"blocked"}
        fake.comment(first, m.COMMENT)
        with mock.patch.object(m, "gh", fake):
            code, text, _ = self.release_cmd()
        self.assertIn("#%s left blocked: the blocker check could not be made" % first, text)
        self.assertIn("blocked", fake.labels[first])
        self.assertEqual(fake.comments[first], [])

    def test_the_hold_records_once_whether_the_issue_had_the_label(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        first = m.held(out)[0]
        fake.labels[first] = {"blocked"}
        with mock.patch.object(m, "gh", fake):
            self.hold_cmd()
            self.hold_cmd()
        held = m.load_draw(self.dir)["held"]
        self.assertTrue(held[str(first)]["had_label"])
        self.assertFalse(any(v["had_label"] for k, v in held.items() if k != str(first)))

    def urgent_cmd(self, n):
        return self.run_cmd("release", "--dir", self.dir, "--product", "acme/widget", "--issue", str(n))

    def test_urgent_release_of_an_eval_added_label_removes_it_and_the_comment_and_the_end_release_skips_it(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        issues = m.held(out)
        with mock.patch.object(m, "gh", fake):
            self.hold_cmd()
            code, text, _ = self.urgent_cmd(issues[0])
            self.assertEqual(code, 0)
            self.assertIn("#%s: released" % issues[0], text)
            self.assertNotIn("blocked", fake.labels[issues[0]])
            self.assertEqual(fake.comments[issues[0]], [])
            self.assertIn("blocked", fake.labels[issues[1]])  # no other issue is touched
            self.assertEqual(fake.comments[issues[1]], [m.COMMENT])
            self.assertEqual(m.load_draw(self.dir)["released"], [issues[0]])
            # Someone else labels it again; neither a hold nor the end release touches it.
            fake.labels[issues[0]].add("blocked")
            self.hold_cmd()
            self.release_cmd()
        self.assertIn("blocked", fake.labels[issues[0]])
        self.assertEqual(fake.comments[issues[0]], [])
        self.assertFalse(any("blocked" in fake.labels[n] for n in issues[1:]))

    def test_urgent_release_after_a_pre_existing_blocked_label_removes_only_the_comment(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        first = m.held(out)[0]
        fake.labels[first] = {"blocked"}
        with mock.patch.object(m, "gh", fake):
            self.hold_cmd()
            code, text, _ = self.urgent_cmd(first)
        self.assertEqual(code, 0)
        self.assertIn("#%s left blocked: blocked before the hold" % first, text)
        self.assertIn("blocked", fake.labels[first])
        self.assertEqual(fake.comments[first], [])

    def test_urgent_release_keeps_a_blocker_label_gained_during_the_run_and_the_log_line_says_so(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        first = m.held(out)[0]
        with mock.patch.object(m, "gh", fake):
            self.hold_cmd()
            fake.bodies[first] = "Blocked on #901."
            code, text, _ = self.urgent_cmd(first)
        self.assertEqual(code, 0)
        self.assertIn("#%s left blocked: gained a blocker during the run" % first, text)
        self.assertIn("blocked", fake.labels[first])
        self.assertEqual(fake.comments[first], [])

    def test_urgent_release_of_an_issue_the_draw_does_not_hold_is_refused(self):
        out = self.make(wide_pool())
        fake = FakeGh()
        with mock.patch.object(m, "gh", fake):
            self.hold_cmd()
            with self.assertRaises(SystemExit):
                self.urgent_cmd(99999)
        self.assertNotIn("released", m.load_draw(self.dir))


if __name__ == "__main__":
    unittest.main()
