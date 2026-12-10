"""Tests of pool.py against a fake GitHub. Run: python3 -m unittest discover -s eval (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("pool", os.path.join(HERE, "pool.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

PRODUCT = "acme/widget"
CUTOFF = "2026-11-15"
STARTED = "2026-11-18T09:00:00Z"
MERGED = "2026-11-20T10:00:00Z"


def at(day, hour=12):
    return "2026-11-%02dT%02d:00:00Z" % (day, hour)


class FakeGitHub:
    """The product repo as the pool reads it: issues with their timelines and edit
    histories, merged and open pull requests with what they close and name, and the base
    branch's commits. Answers each `gh` call pool.py makes from that state."""

    def __init__(self):
        self.issues, self.pulls, self.commits, self.calls = {}, {}, [], []

    def issue(self, n, title=None, body="The body.", closed=MERGED, reason="completed", labels=(), events=(), created=at(10), edits=None, last_edited=None):
        self.issues[n] = {
            "number": n, "title": title or "Ticket %d" % n, "body": body, "state": "closed" if closed else "open", "state_reason": reason if closed else None,
            "closed_at": closed, "created_at": created, "labels": [{"name": l} for l in labels], "events": list(events),
            "edits": edits or [], "last_edited": last_edited,
        }

    def pull(self, k, closes=(), names=(), branch="lane-x", merged=MERGED, lines=30, files=("src/a.rs",), title="A fix", body=""):
        self.pulls[k] = {
            "number": k, "title": title, "body": body, "merged_at": merged, "merge_commit_sha": "%040x" % (k * 7919) if merged else None,
            "head": {"ref": branch}, "additions": lines - lines // 3, "deletions": lines // 3, "changed_files": len(files), "files": list(files),
            "closes": list(closes), "names": list(names),
        }

    def fixed(self, n, branch=None, **kw):
        """Issue n closed by its own merged pull request 1000+n from its lane's branch."""
        pr = {k: kw.pop(k) for k in ("lines", "files", "names") if k in kw}
        self.issue(n, **kw)
        self.pull(1000 + n, closes=[n], branch=branch or "lane-%d" % n, **pr)

    def timeline(self, n):
        refs = [{"event": "cross-referenced", "created_at": p["merged_at"] or at(19), "source": {"issue": {"number": p["number"], "pull_request": {"merged_at": p["merged_at"]}}}} for p in self.pulls.values() if n in p["closes"] + p["names"]]
        return self.issues[n]["events"] + refs

    def __call__(self, *args):
        self.calls.append(args)
        assert args[0] == "api", args
        if args[1] == "graphql":
            n = int(next(a for a in args if a.startswith("n="))[2:])
            i = self.issues[n]
            closers = [{"number": p["number"], "merged": bool(p["merged_at"]), "closingIssuesReferences": {"nodes": [{"number": c} for c in p["closes"]]}} for p in self.pulls.values() if n in p["closes"]]
            return {"data": {"repository": {"issue": {"lastEditedAt": i["last_edited"], "userContentEdits": {"nodes": i["edits"]}, "closedByPullRequestsReferences": {"nodes": closers}}}}}
        path = [a for a in args[1:] if not a.startswith("--")][0]
        route, _, query = path.partition("?")
        parts = route.split("/")
        assert "/".join(parts[1:3]) == PRODUCT, args
        tail = parts[3:]
        if tail == ["issues"]:
            assert "state=all" in query, query
            return [[{k: v for k, v in i.items() if k not in ("events", "edits", "last_edited")} for i in self.issues.values()]]
        if tail == ["pulls"]:
            return [[{k: v for k, v in p.items() if k not in ("files", "closes", "names")} for p in self.pulls.values()]]
        if tail[:1] == ["issues"] and tail[2:] == ["timeline"]:
            return [self.timeline(int(tail[1]))]
        if tail[:1] == ["pulls"] and tail[2:] == ["files"]:
            return [[{"filename": f} for f in self.pulls[int(tail[1])]["files"]]]
        if tail[:1] == ["pulls"]:
            return {k: v for k, v in self.pulls[int(tail[1])].items() if k not in ("files", "closes", "names")}
        if tail == ["commits"]:
            return [self.commits]
        if tail[:1] == ["commits"]:
            return {"sha": tail[1], "parents": [{"sha": "%040x" % (int(tail[1], 16) - 1)}]}
        raise AssertionError("fake GitHub: no route %s" % (args,))


def labeled(name, when, on=True):
    return {"event": "labeled" if on else "unlabeled", "created_at": when, "label": {"name": name}}


class Pool(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.gh = FakeGitHub()
        patcher = mock.patch.object(m, "gh", self.gh)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.lanes = {}
        self.hand = []

    def lane(self, n, branch=None, started=STARTED):
        self.lanes[n] = (branch or "lane-%d" % n, started)

    def build(self):
        lanes = os.path.join(self.tmp.name, "lanes.tsv")
        with open(lanes, "w") as f:
            f.write("issue\tbranch\tstarted\n" + "".join("%d\t%s\t%s\n" % (n, b, s) for n, (b, s) in sorted(self.lanes.items())))
        hand = os.path.join(self.tmp.name, "left-out.tsv")
        with open(hand, "w") as f:
            f.write("issue\trule\twhy\n" + "".join("%d\t%s\t%s\n" % row for row in self.hand))
        out = os.path.join(self.tmp.name, "pool.json")
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = m.main(["build", "--product", PRODUCT, "--cutoff", CUTOFF, "--lanes", lanes, "--left-out", hand, "--out", out])
        self.assertEqual(code, 0)
        self.printed = stdout.getvalue()
        with open(out) as f:
            return json.load(f)

    def good(self, n, **kw):
        self.gh.fixed(n, **kw)
        self.lane(n)

    def left(self, pool):
        return {e["issue"]: [r["rule"] for r in e["rules"]] for e in pool["left_out"]}

    def test_a_kept_issue_has_its_pin_size_needs_plan_type_and_text_at_start(self):
        self.good(1, labels=["bug"], lines=100, files=["a", "b", "c"])
        self.good(2, labels=["enhancement"], lines=101, events=[labeled("needs-plan", at(19))])  # labelled after its start
        self.good(3, labels=["test-only", "needs-plan"], events=[labeled("needs-plan", at(17)), labeled("needs-plan", at(19), on=False)])
        self.good(4, labels=["bug", "enhancement"], lines=10, files=["a", "b", "c", "d"])
        self.gh.pull(90, names=[1], merged=None)  # an open pull request naming the issue does not count
        pool = self.build()
        self.assertEqual(pool["left_out"], [])
        by = {i["number"]: i for i in pool["issues"]}
        self.assertEqual(sorted(by), [1, 2, 3, 4])
        one = by[1]
        self.assertEqual(one["pin"], "%040x" % (1001 * 7919 - 1))
        self.assertEqual((one["fix"], one["branch"], one["started"], one["lines"], one["files"]), (1001, "lane-1", STARTED, 100, 3))
        self.assertEqual((one["size"], one["needs_plan"], one["type"], one["user_visible"]), ("small", False, "bug", None))
        self.assertEqual((by[2]["size"], by[2]["needs_plan"], by[2]["type"]), ("medium", False, "enhancement"))
        self.assertEqual((by[3]["size"], by[3]["needs_plan"], by[3]["type"]), ("needs-plan", True, "test-only"))
        self.assertEqual((by[4]["size"], by[4]["type"]), ("medium", "other"))
        self.assertEqual(len({i["pin"] for i in pool["issues"]}), 4)
        self.assertEqual((one["title_at_start"], one["body_at_start"]), ("Ticket 1", "The body."))

    def test_only_issues_closed_as_completed_after_the_cutoff_are_read(self):
        self.good(1, closed="2026-11-15T23:00:00Z")
        self.good(2, reason="not_planned")
        self.gh.issue(3, closed=None)
        self.good(4)
        pool = self.build()
        self.assertEqual([i["number"] for i in pool["issues"]], [4])
        self.assertEqual(pool["left_out"], [])

    def test_an_issue_closed_by_two_merged_pull_requests_is_left_out(self):
        self.good(1)
        self.gh.pull(2001, closes=[1], branch="other")
        self.good(2)
        self.gh.pull(2002, closes=[2], branch="other", merged=None)  # an unmerged one does not count
        pool = self.build()
        self.assertEqual(self.left(pool), {1: ["one fix"]})
        self.assertIn("closed by 2 merged pull requests: #1001, #2001", pool["left_out"][0]["rules"][0]["why"])
        self.assertEqual([i["number"] for i in pool["issues"]], [2])

    def test_a_pull_request_that_closes_two_issues_leaves_both_out(self):
        self.gh.issue(1)
        self.gh.issue(2)
        self.gh.pull(500, closes=[1, 2], branch="lane-1")
        self.lane(1)
        self.lane(2, branch="lane-1")
        pool = self.build()
        self.assertEqual(self.left(pool), {1: ["one fix"], 2: ["one fix"]})
        self.assertIn("also closes #2", pool["left_out"][0]["rules"][0]["why"])

    def test_an_issue_another_merged_pull_request_names_is_left_out(self):
        self.good(1)
        self.gh.pull(600, names=[1], branch="elsewhere")
        pool = self.build()
        self.assertEqual(self.left(pool), {1: ["named elsewhere"]})
        self.assertIn("#600", pool["left_out"][0]["rules"][0]["why"])

    def test_a_fix_not_opened_by_a_lane_is_left_out(self):
        self.good(1)
        self.gh.pulls[1001]["head"]["ref"] = "someone/hand-fix"
        pool = self.build()
        self.assertEqual(self.left(pool), {1: ["from a lane"]})
        self.assertIn("someone/hand-fix, not the lane's branch lane-1", self.printed)

    def test_an_issue_with_no_lane_record_is_left_out_as_its_start_cannot_be_told(self):
        self.gh.fixed(1)
        pool = self.build()
        self.assertEqual(self.left(pool), {1: ["work started"]})
        self.assertIn("work-started time cannot be told", pool["left_out"][0]["rules"][0]["why"])

    def test_each_signal_and_the_hand_list_leave_an_issue_out_with_its_reason(self):
        self.good(1, files=["crates/sandbox/src/macos.rs"])
        self.good(2, events=[labeled("blocked", at(16)), labeled("blocked", at(19), on=False)])
        self.good(3, events=[labeled("needs-owner", at(17))])
        self.good(4, events=[{"event": "reopened", "created_at": at(19)}])
        self.good(5)
        sha = self.gh.pulls[1005]["merge_commit_sha"]
        self.gh.commits.append({"sha": "f" * 40, "commit": {"message": 'Revert "A fix"\n\nThis reverts commit %s.' % sha, "committer": {"date": at(21)}}})
        self.good(6)
        self.gh.pull(700, title='Revert "A fix"', body="Reverts acme/widget#1006", merged=at(22), branch="revert-1006")
        self.good(7)
        self.gh.issue(800, closed=None, created=at(23), body="The fix of #1007 broke the widget.")
        self.good(8, files=[".github/workflows/ci.yml", "src/a.rs"])
        self.good(9, branch="flake/9")
        self.lane(9, branch="flake/9")
        self.good(10, title="Flaky widget test")
        self.good(11)
        self.hand.append((11, "needs a GPU", "its fix only shows on hardware"))
        self.good(12)  # kept: nothing catches it
        pool = self.build()
        self.assertEqual(
            self.left(pool),
            {1: ["macos"], 2: ["blocked"], 3: ["blocked"], 4: ["reopened"], 5: ["reverted"], 6: ["reverted"], 7: ["corrected"], 8: ["ci"], 9: ["flake"], 10: ["flake"], 11: ["by hand: needs a GPU"]},
        )
        self.assertEqual([i["number"] for i in pool["issues"]], [12])
        why = {e["issue"]: e["rules"][0]["why"] for e in pool["left_out"]}
        self.assertIn("crates/sandbox/src/macos.rs", why[1])
        self.assertIn("carried blocked when its lane started", why[2])
        self.assertIn("by #700", why[6])
        self.assertIn("#800", why[7])
        self.assertIn("its title says 'Flaky'", why[10])
        self.assertEqual(why[11], "its fix only shows on hardware")
        # Every reason is printed.
        for n in why:
            self.assertIn("#%d left out:" % n, self.printed)

    def test_a_revert_or_a_later_issue_before_the_fix_merged_does_not_count(self):
        self.good(1, labels=["bug"])
        sha = self.gh.pulls[1001]["merge_commit_sha"]
        self.gh.commits.append({"sha": "e" * 40, "commit": {"message": "This reverts commit %s." % sha, "committer": {"date": at(19)}}})
        self.gh.issue(801, closed=None, created=at(19), body="Same as #1.")
        pool = self.build()
        self.assertEqual(self.left(pool), {})

    def test_the_text_at_work_start_is_read_back_from_the_edit_history_or_the_issue_is_left_out(self):
        rename = {"event": "renamed", "created_at": at(19), "rename": {"from": "Widgets break", "to": "Widgets break: fixed in #1001"}}
        history = [{"editedAt": at(10), "deletedAt": None, "diff": "As filed."}, {"editedAt": at(19), "deletedAt": None, "diff": "Edited after the start."}]
        self.good(1, title="Widgets break: fixed in #1001", body="Edited after the start.", events=[rename], edits=history, last_edited=at(19))
        self.good(2, body="Edited after the start.", edits=[{"editedAt": at(19), "deletedAt": None, "diff": "Edited after the start."}], last_edited=at(19))
        self.good(3, body="Edited after the start.", edits=[{"editedAt": at(10), "deletedAt": at(20), "diff": None}, {"editedAt": at(19), "deletedAt": None, "diff": "x"}], last_edited=at(19))
        self.good(4, body="Edited before.", edits=[{"editedAt": at(17), "deletedAt": None, "diff": "Edited before."}], last_edited=at(17))
        pool = self.build()
        self.assertEqual(self.left(pool), {2: ["frozen text"], 3: ["frozen text"]})
        by = {i["number"]: i for i in pool["issues"]}
        self.assertEqual((by[1]["title_at_start"], by[1]["body_at_start"]), ("Widgets break", "As filed."))
        self.assertEqual(by[4]["body_at_start"], "Edited before.")

    def test_an_issue_breaking_several_rules_lists_each(self):
        self.good(1, title="flaky on macOS", files=["macos/x.swift"], events=[{"event": "reopened", "created_at": at(19)}])
        pool = self.build()
        self.assertEqual(self.left(pool), {1: ["reopened", "flake", "macos"]})

    def test_the_lanes_file_refuses_an_issue_listed_twice(self):
        path = os.path.join(self.tmp.name, "lanes.tsv")
        with open(path, "w") as f:
            f.write("1\tlane-1\t%s\n1\tlane-1b\t%s\n" % (STARTED, at(19)))
        with self.assertRaises(SystemExit):
            m.load_lanes(path)


if __name__ == "__main__":
    unittest.main()
