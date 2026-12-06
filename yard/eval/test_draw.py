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

    def test_reserves_take_pairs_11_to_14_in_the_order_used_and_a_fifth_is_a_setup_fault(self):
        out = self.make(wide_pool())
        self.write_texts(out)
        used = []
        for replaces in ("06", "02", "07", "09"):
            code, got, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", replaces)
            self.assertEqual(code, 0, err)
            used.append(json.loads(got))
        st = {u["replaces"]: u for u in m.load_draw(self.dir)["used"]}
        self.assertEqual([u["pair"] for u in used], ["11", "12", "13", "14"])
        self.assertEqual(used[0]["issue"], out["reserves"]["medium"][0]["issue"])
        self.assertEqual(used[2]["issue"], out["reserves"]["medium"][1]["issue"])
        self.assertEqual(used[1]["issue"], out["reserves"]["small"][0]["issue"])
        after = m.load_draw(self.dir)
        self.assertEqual([u["pair"] for u in after["used"]], ["11", "12", "13", "14"])
        self.assertTrue(after["pairs"]["06"]["dropped"])
        self.assertEqual(after["pairs"]["11"]["replaces"], "06")
        self.assertEqual(st["09"]["stratum"], "needs-plan")
        with open(os.path.join(self.dir, "11.md")) as f:
            self.assertEqual(f.readline().strip(), "# Issue %d" % used[0]["issue"])
        self.assertEqual(self.run_cmd("check", "--dir", self.dir)[0], 0)
        code, _, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "01")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("fifth reserve", err)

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

    def test_a_third_reserve_in_one_stratum_is_a_setup_fault(self):
        self.write_texts(self.make(wide_pool()))
        for replaces in ("01", "02"):
            self.assertEqual(self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", replaces)[0], 0)
        code, _, err = self.run_cmd("use-reserve", "--dir", self.dir, "--replaces", "03")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("no reserve left", err)
        self.assertEqual(len(m.load_draw(self.dir)["used"]), 2)


class FakeGh:
    def __init__(self):
        self.labels, self.comments, self.calls = {}, {}, []
        self.fail_comment = False

    def __call__(self, *args, stdin=None):
        self.calls.append(args)
        n = int(args[2])
        self.assertProduct(args)
        if args[:2] == ("issue", "view"):
            return json.dumps({"labels": [{"name": l} for l in sorted(self.labels.get(n, ()))], "comments": [{"body": b} for b in self.comments.get(n, ())]})
        if args[:2] == ("issue", "edit") and "--add-label" in args:
            self.labels.setdefault(n, set()).add(args[args.index("--add-label") + 1])
        elif args[:2] == ("issue", "edit") and "--remove-label" in args:
            self.labels[n].discard(args[args.index("--remove-label") + 1])
        elif args[:2] == ("issue", "comment"):
            if self.fail_comment:
                raise RuntimeError("gh issue comment: network down")
            self.comments.setdefault(n, []).append(stdin)
        return ""

    def assertProduct(self, args):
        assert args[args.index("-R") + 1] == "acme/widget", args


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
            self.assertEqual(self.run_cmd("release", "--dir", self.dir, "--product", "acme/widget")[0], 0)
            self.assertFalse(any(fake.labels.values()))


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


if __name__ == "__main__":
    unittest.main()
