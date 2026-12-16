"""Tests of the bench's draw: pool_yard.py, bench_scan.py and draw.py bench.
Run: python3 -m unittest discover -s eval (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


py = load("pool_yard")
draw = load("draw")
scan = load("bench_scan")
REPO = "acme/yard"
with open(os.path.join(HERE, "config")) as f:
    CFG = json.load(f)
SCHEMA = """
CREATE TABLE tickets (id INTEGER PRIMARY KEY, github_issue INTEGER, repo TEXT, title TEXT, body TEXT, kind TEXT, tier TEXT,
    labels TEXT DEFAULT '[]', branch TEXT, created_at INTEGER);
CREATE TABLE events (seq INTEGER PRIMARY KEY AUTOINCREMENT, ticket_id INTEGER, name TEXT, payload TEXT, at INTEGER);
CREATE TABLE decisions (id INTEGER PRIMARY KEY AUTOINCREMENT, ticket_id INTEGER, n INTEGER, text TEXT, at INTEGER,
    after_seq INTEGER, retracted_at INTEGER);
CREATE TABLE reviews (id INTEGER PRIMARY KEY AUTOINCREMENT, ticket_id INTEGER);
CREATE TABLE findings (id INTEGER PRIMARY KEY AUTOINCREMENT, review_id INTEGER, body TEXT);
"""
CLAIM = {"Real": "fixed: guarded", "False": "not_a_defect: tested", "Unknown": "cannot: needs the owner"}


class Fixture:
    """A fixture store (the three tables yard query reads) and a clone of the repo whose
    history holds each merged ticket's squash commit on main."""

    def __init__(self, tmp):
        self.db = sqlite3.connect(":memory:")
        self.db.executescript(SCHEMA)
        self.repo = os.path.join(tmp, "clone")
        os.mkdir(self.repo)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.email", "t@t")
        self.git("config", "user.name", "t")
        self.commit({"README": "base\n"}, "base")
        self.clock, self.pr = 1_765_000_000_000, 100

    def git(self, *a):
        return subprocess.run(["git", "-C", self.repo, *a], capture_output=True, text=True, check=True).stdout.strip()

    def commit(self, files, msg):
        for path, text in files.items():
            os.makedirs(os.path.dirname(os.path.join(self.repo, path)) or self.repo, exist_ok=True)
            with open(os.path.join(self.repo, path), "w") as f:
                f.write(text)
        self.git("add", "-A")
        self.git("commit", "-q", "-m", msg)
        return self.git("rev-parse", "HEAD")

    def tick(self):
        self.clock += 1000
        return self.clock

    def event(self, tid, name, **payload):
        cur = self.db.execute("INSERT INTO events (ticket_id, name, payload, at) VALUES (?, ?, ?, ?)", (tid, name, json.dumps(payload), self.tick()))
        return cur.lastrowid

    def decide(self, tid, n, text, after_seq=None, retracted=None):
        self.db.execute("INSERT INTO decisions (ticket_id, n, text, at, after_seq, retracted_at) VALUES (?, ?, ?, ?, ?, ?)", (tid, n, text, self.tick(), after_seq, retracted))

    def ticket(self, kind="task", tier="normal", title=None, body="Do the thing.", files=None, merge=True, before=(), repo=REPO, issue=None, message=None, review=None):
        """A ticket filed, its `before` events, claimed, and (with `merge`) squash-merged
        touching `files`. With `review`, a list of labels, its first code review on a head
        off main filed one finding per label, and one fix round gave each that label;
        refs/pull/<pr>/head names the head."""
        cur = self.db.execute("INSERT INTO tickets (github_issue, repo, title, body, kind, tier, branch, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                              (issue, repo, title or "", body, kind, tier, None, self.tick()))
        tid = cur.lastrowid
        branch = "yard/t-%d" % tid
        self.db.execute("UPDATE tickets SET title = ?, branch = ? WHERE id = ?", (title or "Ticket %d" % tid, branch, tid))
        for name, payload in before:
            self.event(tid, name, **payload)
        self.event(tid, "claim.done", holder="lane", worktree={"path": "w", "branch": branch})
        if review is not None:
            self.review(tid, review)
        if merge:
            self.pr += 1
            sha = self.commit(files or {"src/t%d.rs" % tid: "fix %d\n" % tid}, message or "t-%d" % tid)
            self.event(tid, "merge.done", pr=self.pr, commit=sha)
        return tid

    def review(self, tid, labels):
        head = self.git("commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "head of t-%d" % tid)
        fixed = self.git("commit-tree", "HEAD^{tree}", "-p", head, "-m", "fix of t-%d" % tid)
        rv = self.db.execute("INSERT INTO reviews (ticket_id) VALUES (?)", (tid,)).lastrowid
        ids = [self.db.execute("INSERT INTO findings (review_id, body) VALUES (?, ?)", (rv, "%s finding of t-%d" % (lab, tid))).lastrowid for lab in labels]
        self.event(tid, "review.done", job=1, review=rv, commit=head, findings=ids, kind="code")
        if ids:
            self.event(tid, "fix.done", job=2, commit=fixed, round=1, findings=ids, claims=[[f, CLAIM[lab]] for f, lab in zip(ids, labels)])
            self.event(tid, "verify.done", job=3, commit=fixed, open=[f for f, lab in zip(ids, labels) if lab == "Unknown"])
        self.git("update-ref", "refs/pull/%d/head" % (self.pr + 1), head)
        return head

    def query(self, sql):
        cur = self.db.execute(sql)
        rows = [list(r) for r in cur.fetchmany(501)]
        return [c[0] for c in cur.description], rows[:500], len(rows) > 500

    def build(self, hand=(), prs=()):
        return py.build(self.query, REPO, self.repo, "main", CFG, hand, prs)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.fx = Fixture(self.tmp.name)


def rules(pool, tid):
    return [r["rule"] for e in pool["left_out"] if e["issue"] == tid for r in e["rules"]]


class PoolFromStore(Base):
    def test_kept_ticket_has_pin_kind_tier_and_text_at_claim(self):
        fx = self.fx
        tid = fx.ticket(kind="bug", tier="small", title="Old title", body="Old body", before=[("tier.set", {"tier": "small", "by": "s"})])
        fx.decide(tid, 1, "Early ruling", after_seq=1)
        claim = fx.db.execute("SELECT max(seq) FROM events WHERE name = 'claim.done'").fetchone()[0]
        fx.event(tid, "ticket.edited", ticket=tid, by="s", revision=2, title="Old title", body="Old body")
        fx.db.execute("UPDATE tickets SET title = 'New title', body = 'New body', tier = 'deep' WHERE id = ?", (tid,))
        fx.event(tid, "tier.set", tier="deep", by="s")
        fx.decide(tid, 2, "Late ruling", after_seq=claim + 1)
        pool = fx.build()
        [i] = pool["issues"]
        sha = fx.git("rev-parse", "HEAD")
        self.assertEqual((i["number"], i["kind"], i["tier"], i["pin"], i["merge_commit"]), (tid, "bug", "small", fx.git("rev-parse", "HEAD^"), sha))
        self.assertEqual((i["title_at_start"], i["body_at_start"]), ("Old title", "Old body"))
        self.assertEqual(i["rulings"], [{"name": "D-%d-1" % tid, "text": "Early ruling"}])
        self.assertEqual(i["late_rulings"], ["D-%d-2" % tid])
        self.assertEqual(i["branch"], "yard/t-%d" % tid)

    def test_first_review_findings_carry_their_label_from_the_store(self):
        fx = self.fx
        tid = fx.ticket(review=["Real", "False", "Unknown"])
        plain = fx.ticket()
        by = {i["number"]: i for i in fx.build()["issues"]}
        rv = by[tid]["review"]
        self.assertEqual(rv["head"], fx.git("rev-parse", "refs/pull/%d/head" % by[tid]["fix"]))
        self.assertEqual([(f["label"], f["body"]) for f in rv["findings"]],
                         [(lab, "%s finding of t-%d" % (lab, tid)) for lab in ("Real", "False", "Unknown")])
        self.assertIsNone(by[plain]["review"])

    def test_left_out_rules(self):
        fx = self.fx
        brief = fx.ticket(files={"yard/briefs/build.md": "x\n"})
        models = fx.ticket(files={"yard/yard.example.toml": "[models]\nbuild = 'a'\n"})
        other_toml = fx.ticket(files={"yard/Cargo.toml": "[package]\nname = 'y'\n"})
        ci = fx.ticket(files={".github/workflows/x.yml": "x\n"})
        owner = fx.ticket(before=[("parked", {"reason": "questions", "for": "surveyor"}), ("park.moved", {"from": "surveyor", "to": "owner"})])
        answered = fx.ticket(before=[("parked", {"reason": "questions", "for": "owner"}), ("unparked", {"by": "owner"})])
        flake = fx.ticket(title="Flaky test in x")
        reopened = fx.ticket()
        fx.event(reopened, "ticket.reopened", by="poll")
        tier_lost = fx.ticket()
        fx.event(tier_lost, "tier.set", tier="deep", by="s")
        hand = fx.ticket()
        pool = fx.build(hand=[{"issue": str(hand), "rule": "hand", "why": "role said so"}])
        kept = {i["number"] for i in pool["issues"]}
        self.assertEqual(kept, {other_toml, answered})
        for tid, rule in ((brief, "brief"), (models, "models"), (ci, "ci"), (owner, "owner_park"), (flake, "flake"),
                          (reopened, "reopened"), (tier_lost, "tier_unknown"), (hand, "hand")):
            self.assertIn(rule, rules(pool, tid), tid)

    def test_shared_pr_reverted_corrected_and_merge_commit(self):
        fx = self.fx
        a = fx.ticket()
        b = fx.ticket()
        fx.db.execute("UPDATE events SET payload = json_set(payload, '$.pr', ?) WHERE ticket_id = ? AND name = 'merge.done'", (fx.pr - 1, b))
        rev = fx.ticket()
        rev_sha = fx.git("rev-parse", "HEAD")
        fx.commit({"x": "revert\n"}, "Revert\n\nThis reverts commit %s." % rev_sha)
        named = fx.ticket()
        fx.ticket(merge=False, body="The fix of t-%d broke y" % named)
        # A merge commit with two parents is not a squash merge.
        fx.git("checkout", "-q", "-b", "side")
        fx.commit({"side": "s\n"}, "side")
        fx.git("checkout", "-q", "main")
        fx.commit({"main2": "m\n"}, "m")
        fx.git("merge", "-q", "--no-ff", "side", "-m", "merge")
        merged = fx.ticket(merge=False)
        fx.pr += 1
        fx.event(merged, "merge.done", pr=fx.pr, commit=fx.git("rev-parse", "HEAD"))
        pool = fx.build()
        self.assertEqual(pool["issues"], [])
        self.assertIn("shared", rules(pool, a))
        self.assertIn("shared", rules(pool, b))
        self.assertIn("reverted", rules(pool, rev))
        self.assertIn("corrected", rules(pool, named))
        self.assertIn("not_squash", rules(pool, merged))

    def test_ruling_retracted_after_the_claim_is_kept_before_it_is_not(self):
        fx = self.fx
        tid = fx.ticket()
        claim = fx.db.execute("SELECT seq, at FROM events WHERE name = 'claim.done'").fetchone()
        fx.decide(tid, 1, "Gone before", after_seq=claim[0] - 1, retracted=claim[1] - 1)
        fx.decide(tid, 2, "Retracted later", after_seq=claim[0] - 1, retracted=claim[1] + 5)
        fx.decide(tid, 3, "Late, retracted", after_seq=claim[0] + 1, retracted=claim[1] + 5)
        [i] = fx.build()["issues"]
        self.assertEqual(i["rulings"], [{"name": "D-%d-2" % tid, "text": "Retracted later"}])
        self.assertEqual(i["late_rulings"], ["D-%d-3" % tid])

    def test_open_blocker_at_claim_leaves_out(self):
        fx = self.fx
        merged = fx.ticket()
        open_blocker = fx.ticket(merge=False)
        blocked = fx.ticket(before=[("ticket.blocked", {"blocker": open_blocker})])
        cleared = fx.ticket(before=[("ticket.blocked", {"blocker": merged})])
        pool = fx.build()
        self.assertIn("blocked", rules(pool, blocked))
        self.assertEqual({i["number"] for i in pool["issues"]}, {merged, cleared})

    def test_gate_and_rubric_paths_leave_out(self):
        fx = self.fx
        gate = fx.ticket(files={"yard/scripts/merge-check.sh": "x\n"})
        tests = fx.ticket(files={"yard/scripts/check-tests.sh": "x\n"})
        rubric = fx.ticket(files={"yard/eval/rubric.md": "x\n"})
        plain = fx.ticket(files={"yard/eval/other.md": "x\n"})
        pool = fx.build()
        self.assertIn("gate", rules(pool, gate))
        self.assertIn("gate", rules(pool, tests))
        self.assertIn("brief", rules(pool, rubric))
        self.assertEqual([i["number"] for i in pool["issues"]], [plain])

    def test_commit_history_decides_shared_pr(self):
        fx = self.fx
        issue = fx.ticket(issue=77, message="Fix the thing\n\nCloses #77")
        also = fx.ticket(issue=78, message="Fix it\n\nFixes #900 and closes #78")
        other_t = fx.ticket(message="Fix it\n\nCloses t-9999")
        named = fx.ticket()
        fx.commit({"y": "1\n"}, "Follow-up for t-%d" % named)
        pr_named = fx.ticket()
        fx.commit({"z": "1\n"}, "Tweak (#%d)" % fx.pr)
        # Another merged ticket whose text (so its PR's description) names a ticket.
        by_body = fx.ticket()
        fx.ticket(body="Follow-up of t-%d" % by_body)
        by_pr = fx.ticket()
        fx.ticket(body="Same area as #%d" % fx.pr)
        by_open = fx.ticket()
        fx.ticket(merge=False, body="Mentions t-%d but never merged" % by_open)
        pool = fx.build()
        self.assertEqual([i["number"] for i in pool["issues"] if i["number"] == issue], [issue])
        self.assertNotIn("shared", rules(pool, by_open))
        self.assertIn("shared", rules(pool, by_body))
        self.assertIn("shared", rules(pool, by_pr))
        self.assertIn("shared", rules(pool, also))
        self.assertIn("shared", rules(pool, other_t))
        self.assertIn("shared", rules(pool, named))
        self.assertIn("shared", rules(pool, pr_named))

    def test_ticket_named_by_a_second_merged_pr_is_left_out(self):
        fx = self.fx
        twice = fx.ticket()
        twice_pr = fx.pr
        once = fx.ticket()
        once_pr = fx.pr
        closed = fx.ticket(issue=55)
        closed_pr = fx.pr
        # The fixture history: each ticket's own PR, a role's doc PR that names `twice`
        # in a commit, and a fix-forward that closes `closed`'s issue.
        prs = [
            {"number": twice_pr, "title": "Do it", "body": "Closes t-%d" % twice, "closes": [], "commits": ["t-%d" % twice]},
            {"number": once_pr, "title": "Do it", "body": "Closes t-%d" % once, "closes": [], "commits": ["t-%d" % once]},
            {"number": closed_pr, "title": "Do it", "body": "Closes #55", "closes": [55], "commits": ["wip"]},
            {"number": 900, "title": "Design doc", "body": "The doc.", "closes": [], "commits": ["doc", "Settle what t-%d asks" % twice]},
            {"number": 901, "title": "Fix forward", "body": "Red main.", "closes": [55], "commits": ["fix"]},
        ]
        pool = fx.build(prs=prs)
        self.assertEqual([i["number"] for i in pool["issues"]], [once])
        self.assertEqual(rules(pool, twice), ["named_by_pr"])
        self.assertEqual(rules(pool, closed), ["named_by_pr"])
        [entry] = [e for e in pool["left_out"] if e["issue"] == twice]
        self.assertIn("PR #900", entry["rules"][0]["why"])

    def test_fetch_prs_pages_nested_connections_and_keeps_local_issues(self):
        def page(nodes, more=False):
            return {"pageInfo": {"hasNextPage": more, "endCursor": "c"}, "nodes": nodes}

        def commit(m):
            return {"commit": {"message": m}}

        ref = lambda n, r: {"number": n, "repository": {"nameWithOwner": r}}
        first = {"number": 7, "title": "T", "body": None,
                 "closingIssuesReferences": page([ref(55, "other/repo")], True),
                 "commits": page([commit("a")], True)}
        asked = []

        def graphql(query, variables, paginate=False):
            asked.append(variables)
            if paginate:
                return [{"data": {"repository": {"pullRequests": {"nodes": [first]}}}}]
            return {"data": {"repository": {"pullRequest": {
                "closingIssuesReferences": page([ref(56, REPO)]), "commits": page([commit("b")])}}}}

        [pr] = py.fetch_prs(REPO, graphql)
        self.assertEqual(pr["closes"], [56])
        self.assertEqual(pr["commits"], ["a", "b"])
        self.assertEqual(asked[1]["number"], 7)

    def test_names_ticket_ignores_another_repos_issue_and_finds_the_pr_number(self):
        self.assertFalse(py.names_ticket("Fixes other/repo#55", 1, None, 55))
        self.assertTrue(py.names_ticket("Fixes #55", 1, None, 55))
        self.assertTrue(py.names_ticket("Follow-up to #123", 1, 123, None))
        prs = [{"number": 9, "title": "Follow-up to #123", "body": "", "closes": [], "commits": []}]
        ticket = {"id": 1, "github_issue": None}
        self.assertEqual(py.named_by_pr(prs, ticket, 123), 9)

    def test_merged_prs_are_cached_per_repo(self):
        path = os.path.join(self.tmp.name, "cache", "prs.json")
        calls = []

        def fetch(repo):
            calls.append(repo)
            return [{"number": len(calls), "title": "", "body": "", "closes": [], "commits": []}]

        first = py.merged_prs(REPO, path, fetch)
        self.assertEqual(py.merged_prs(REPO, path, fetch), first)
        self.assertEqual(calls, [REPO])
        # Another repo's cache, or a refetch, fetches again.
        py.merged_prs("acme/other", path, fetch)
        self.assertEqual(py.merged_prs("acme/other", path, fetch, refetch=True)[0]["number"], 3)
        self.assertEqual(calls, [REPO, "acme/other", "acme/other"])

    def test_unmerged_and_other_repos_are_not_listed(self):
        fx = self.fx
        fx.ticket(merge=False)
        fx.ticket(repo="acme/other")
        self.assertEqual(fx.build(), {"source": "yard", "repo": REPO, "branch": "main", "issues": [], "left_out": []})

    def test_reads_past_the_row_limit(self):
        for _ in range(5):
            self.fx.ticket()
        with mock.patch.object(py, "PAGE", 2):
            self.assertEqual(len(self.fx.build()["issues"]), 5)

    def test_refuses_a_repo_name_that_is_not_owner_name(self):
        with self.assertRaises(SystemExit):
            py.build(self.fx.query, "x' OR 1=1 --", self.fx.repo, "main", CFG)


class Scan(unittest.TestCase):
    def test_classes(self):
        self.assertEqual(scan.classes("see /" + "Users/someone/x", []), ["home path"])
        self.assertEqual(scan.classes("in /" + "home/someone/", []), ["home path"])
        self.assertEqual(scan.classes("on box-1." + "local now", []), ["host"])
        self.assertEqual(scan.classes("mail a.b@example.com", []), ["email"])
        self.assertEqual(scan.classes("call Zebra", ["zebra"]), ["listed"])
        self.assertEqual(scan.classes("a plain ticket body /usr/local/bin", ["zebra"]), [])

    def test_patterns_file(self):
        with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as f:
            f.write("Alpha\n\n  beta  \n")
        self.addCleanup(os.remove, f.name)
        self.assertEqual(scan.listed({scan.ENV: f.name}), ["Alpha", "beta"])
        self.assertEqual(scan.listed({}), [])
        with self.assertRaises(scan.PatternsFault):
            scan.listed({scan.ENV: f.name + ".missing"})


SUITE = 'kind = "run"\nstep = "build"\ntier = "normal"\nhost = "box"\nseed = %d\nquota_cap = "40%%"   # a comment\n\n[[configurations]]\nname = "incumbent"\n'


class BenchDraw(Base):
    def setUp(self):
        super().setUp()
        self.suite = os.path.join(self.tmp.name, "bench", "s1")
        os.makedirs(self.suite)
        self.write_suite(7)
        self.pool_path = os.path.join(self.tmp.name, "pool.json")

    def write_suite(self, seed, kind="run"):
        with open(os.path.join(self.suite, "suite.toml"), "w") as f:
            f.write((SUITE % seed).replace('"run"', '"%s"' % kind))

    def pool_of(self, bugs=4, tasks=4, sweeps=3, deep=2):
        for kind, k in (("bug", bugs), ("task", tasks), ("sweep", sweeps)):
            for _ in range(k):
                self.fx.ticket(kind=kind)
        for _ in range(deep):
            self.fx.ticket(kind="bug", tier="deep")
        return self.fx.build()

    def run_bench(self, pool):
        with open(self.pool_path, "w") as f:
            json.dump(pool, f)
        err = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            code = draw.main(["bench", "--suite", self.suite, "--pool", self.pool_path, "--repo-dir", self.fx.repo])
        return code, err.getvalue()

    def files(self):
        out = {}
        for root, _, names in os.walk(self.suite):
            for n in names:
                p = os.path.join(root, n)
                with open(p, "rb") as f:
                    out[os.path.relpath(p, self.suite)] = f.read()
        return out

    def test_draw_from_store_writes_tasks_with_strata(self):
        pool = self.pool_of()
        self.assertEqual(self.run_bench(pool)[0], 0)
        got = json.loads(self.files()["draw.json"])
        kinds = [p["kind"] for p in got["picks"]]
        self.assertEqual(len(kinds), 8)
        self.assertGreaterEqual(kinds.count("bug"), 2)
        self.assertGreaterEqual(kinds.count("task"), 2)
        by = {i["number"]: i for i in pool["issues"]}
        tasks = sorted(n for n in self.files() if n.startswith("tasks/"))
        self.assertEqual(tasks, sorted("tasks/%s.md" % p["ticket"] for p in got["picks"]))
        for p in got["picks"]:
            i = by[int(p["ticket"][2:])]
            self.assertEqual(i["tier"], "normal")
            text = self.files()["tasks/%s.md" % p["ticket"]].decode()
            self.assertEqual(text.split("\n")[0], i["pin"])
            self.assertIn("# " + i["title_at_start"], text)

    def test_same_seed_same_files_and_another_seed_differs(self):
        pool = self.pool_of(bugs=6, tasks=6)
        self.run_bench(pool)
        first = self.files()
        self.run_bench(pool)
        self.assertEqual(self.files(), first)
        others = []
        for seed in (8, 9, 10):
            self.write_suite(seed)
            self.run_bench(pool)
            others.append(self.files()["draw.json"])
        self.assertTrue(any(o != first["draw.json"] for o in others))

    def test_walk_takes_minimums_then_fills_in_order(self):
        pool = self.pool_of(bugs=5, tasks=5, sweeps=5, deep=0)
        out, _ = draw.draw_bench(pool, {"kind": "run", "tier": "normal", "seed": 7}, self.fx.repo, [])
        ordered = [i for i in draw.order(7, pool["issues"])]
        bugs = [i["number"] for i in ordered if i["kind"] == "bug"][:2]
        tasks = [i["number"] for i in ordered if i["kind"] == "task"][:2]
        rest = [i["number"] for i in ordered if i["number"] not in bugs + tasks][:4]
        self.assertEqual(sorted(int(p["ticket"][2:]) for p in out["picks"]), sorted(bugs + tasks + rest))

    def test_short_pool_exits_2_and_writes_nothing(self):
        pool = self.pool_of(bugs=1, tasks=6, sweeps=3)
        self.assertEqual(self.run_bench(pool)[0], 2)
        self.assertEqual(list(self.files()), ["suite.toml"])

    def test_left_out_and_other_tier_are_never_drawn(self):
        pool = self.pool_of(bugs=2, tasks=2, sweeps=4, deep=3)
        self.assertEqual(self.run_bench(pool)[0], 0)
        n = pool["issues"][0]["number"]
        pool["left_out"].append({"issue": n, "title": "x", "rules": [{"rule": "hand", "why": "x"}]})
        self.assertEqual(self.run_bench(pool)[0], 2)

    def review_pool(self, fixed=5, clean=3, other=6):
        for labels, k in ((["Real", "False", "Unknown"], fixed), ([], clean), (["False"], other)):
            for _ in range(k):
                self.fx.ticket(review=labels)
        self.fx.ticket()  # no code review: never a diff
        return self.fx.build()

    def test_review_suite_draws_12_diffs_on_their_frozen_heads(self):
        self.write_suite(7, kind="review")
        pool = self.review_pool()
        self.assertEqual(self.run_bench(pool)[0], 0)
        got = json.loads(self.files()["draw.json"])
        self.assertEqual(len(got["picks"]), 12)
        by = {i["number"]: i for i in pool["issues"]}
        strata = [draw.outcome(by[int(p["ticket"][2:])]) for p in got["picks"]]
        self.assertGreaterEqual(strata.count("fixed"), 4)
        self.assertGreaterEqual(strata.count("clean"), 2)
        for p in got["picks"]:
            i = by[int(p["ticket"][2:])]
            self.assertEqual(p["head"], self.fx.git("rev-parse", "refs/pull/%d/head" % i["fix"]))
            self.assertEqual(p["head"], i["review"]["head"])
            self.assertEqual(p["pin"], self.fx.git("merge-base", p["head"], i["merge_commit"] + "^"))
            self.assertEqual([f["label"] for f in p["findings"]], [f["label"] for f in i["review"]["findings"]])
            self.assertEqual(self.files()["tasks/%s.md" % p["ticket"]].decode().split("\n")[0], p["pin"])

    def test_review_pick_whose_pr_head_moved_is_passed_over(self):
        self.write_suite(7, kind="review")
        pool = self.review_pool()
        first = draw.order(7, [i for i in pool["issues"] if i.get("review")])[0]
        self.fx.git("update-ref", "refs/pull/%d/head" % first["fix"], first["merge_commit"])
        out, _ = draw.draw_bench(pool, {"kind": "review", "tier": "normal", "seed": 7}, self.fx.repo, [])
        self.assertIn({"ticket": "t-%d" % first["number"], "why": ["its PR's head is not the head its first review saw"]}, out["passed_over"])
        self.assertNotIn("t-%d" % first["number"], [p["ticket"] for p in out["picks"]])

    def test_review_pool_short_of_clean_diffs_exits_2(self):
        self.write_suite(7, kind="review")
        self.assertEqual(self.run_bench(self.review_pool(clean=1, other=10))[0], 2)
        self.assertEqual(list(self.files()), ["suite.toml"])

    def test_private_string_passes_over_by_class_never_the_string(self):
        pool = self.pool_of(bugs=3, tasks=3, sweeps=4)
        first = draw.order(7, [i for i in pool["issues"] if i["tier"] == "normal"])[0]
        first["body_at_start"] += "\nlogs in /" + "Users/secretname/x and Zebra"
        with mock.patch.dict(os.environ, {scan.ENV: self.patterns("zebra\n")}):
            self.assertEqual(self.run_bench(pool)[0], 0)
        blob = b"".join(self.files().values())
        self.assertNotIn(b"secretname", blob)
        self.assertNotIn(b"Zebra", blob)
        got = json.loads(self.files()["draw.json"])
        self.assertEqual(got["passed_over"], [{"ticket": "t-%d" % first["number"], "why": ["a private string: home path", "a private string: listed"]}])
        self.assertNotIn("t-%d" % first["number"], [p["ticket"] for p in got["picks"]])

    def patterns(self, text):
        path = os.path.join(self.tmp.name, "private.txt")
        with open(path, "w") as f:
            f.write(text)
        return path

    def test_scan_of_written_files_fails_the_draw_and_writes_nothing(self):
        pool = self.pool_of()
        self.assertEqual(self.run_bench(pool)[0], 0)
        before = self.files()
        real = draw.write_text
        leak = lambda path, text: real(path, text + "host box-9." + "local\n" if path.endswith(".md") else text)
        with mock.patch.object(draw, "write_text", leak):
            code, err = self.run_bench(pool)
        self.assertEqual(code, draw.PRIVATE)
        self.assertIn("host", err)
        self.assertNotIn("box-9", err)
        self.assertEqual(self.files(), before)

    def test_frozen_check_for_yard_tickets(self):
        pool = self.pool_of(bugs=3, tasks=3, sweeps=3)
        fx = self.fx
        i = draw.order(7, [i for i in pool["issues"] if i["tier"] == "normal"])[0]
        i["late_rulings"] = ["D-%d-2" % i["number"]]
        later = fx.commit({"later": "x\n"}, "after every pin")
        allowed = "See t-3, PR #5, D-3-1 and D-%d-1; base %s." % (i["number"], i["pin"][:10])
        self.assertEqual(draw.bench_rejects(allowed, i, fx.repo), [])
        for text, why in (("fixed in #%d" % i["fix"], "its own PR number"),
                          ("landed as %s" % i["merge_commit"][:9], "its merge commit"),
                          ("needs %s" % later[:12], "a commit after the pin"),
                          ("as D-%d-2 says" % i["number"], "a ruling posted after its first claim.done"),
                          ("on %s" % i["branch"], "its lane branch name")):
            self.assertEqual(draw.bench_rejects(text, i, fx.repo), [why], text)
        i["body_at_start"] += "\nfixed in PR %d" % i["fix"]
        out, _ = draw.draw_bench(pool, {"kind": "run", "tier": "normal", "seed": 7}, fx.repo, [])
        self.assertEqual(out["passed_over"], [{"ticket": "t-%d" % i["number"], "why": ["its own PR number"]}])


if __name__ == "__main__":
    unittest.main()
