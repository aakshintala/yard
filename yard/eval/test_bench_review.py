"""Tests of a review suite's labels: bench_review.py.
Run: python3 -m unittest discover -s eval (from yard/)."""
import importlib.util
import json
import os
import sqlite3
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("bench_review", os.path.join(HERE, "bench_review.py"))
br = importlib.util.module_from_spec(spec)
spec.loader.exec_module(br)
spec = importlib.util.spec_from_file_location("mirror", os.path.join(HERE, "mirror.py"))
mirror = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mirror)


def ev(name, **payload):
    return {"name": name, "payload": payload}


class Labels(unittest.TestCase):
    def test_one_round_gives_each_label(self):
        # Finding 1 fixed by a commit that changed code, 2 refuted, 3 `cannot`,
        # 4 claimed fixed but kept open by the verify.
        events = [
            ev("claim.done", commit="c0"),
            ev("review.done", job=1, review=1, commit="c1", findings=[1, 2, 3, 4], kind="code"),
            ev("fix.done", job=2, commit="c2", round=1, findings=[1, 2, 3, 4],
               claims=[[1, "fixed: guarded"], [2, "not_a_defect: tested"], [3, "cannot: needs owner"], [4, "fixed: done"]]),
            ev("verify.done", job=3, commit="c2", open=[3, 4]),
        ]
        self.assertEqual(br.labels(events), {1: "Real", 2: "False", 3: "Unknown", 4: "Unknown"})

    def test_fixed_on_an_unchanged_head_is_unknown(self):
        events = [
            ev("review.done", job=1, review=1, commit="c1", findings=[1]),
            ev("fix.done", job=2, commit="c1", round=1, findings=[1], claims=[[1, "fixed: already"]]),
            ev("verify.done", job=3, commit="c1", open=[]),
        ]
        self.assertEqual(br.labels(events), {1: "Unknown"})

    def test_a_record_from_before_forms_is_unknown(self):
        events = [
            ev("review.done", job=1, review=1, commit="c1", findings=[1]),
            ev("fix.done", job=2, commit="c2", round=1, report="F-1: FIXED"),
            ev("verify.done", job=3, commit="c2", open=[]),
        ]
        self.assertEqual(br.labels(events), {1: "Unknown"})

    def test_a_later_round_closes_what_the_first_kept_open(self):
        events = [
            ev("review.done", job=1, review=1, commit="c1", findings=[1]),
            ev("fix.done", job=2, commit="c2", round=1, claims=[[1, "fixed: a"]]),
            ev("verify.done", job=3, commit="c2", open=[1]),
            ev("fix.done", job=4, commit="c3", round=2, claims=[[1, "fixed: b"]]),
            ev("verify.done", job=5, commit="c3", open=[]),
        ]
        self.assertEqual(br.labels(events), {1: "Real"})

    def test_only_the_first_code_review_counts(self):
        events = [
            ev("review.done", job=1, review=1, commit="c1", findings=[], kind="behaviour"),
            ev("review.done", job=2, review=2, commit="c1", findings=[7]),
            ev("review.done", job=3, review=3, commit="c1", findings=[8]),
        ]
        self.assertEqual(br.labels(events), {7: "Unknown"})
        self.assertEqual(br.labels([]), {})

KNOWN = [{"id": 1, "label": "Real", "body": "bounds"}, {"id": 2, "label": "Real", "body": "leak"},
         {"id": 3, "label": "False", "body": "naming"}, {"id": 4, "label": "Unknown", "body": "style"}]


def m(match=None, defect=False):
    return {"match": match, "defect": defect}


def both(v):
    return {"a": v, "b": v}


class Verdict(unittest.TestCase):
    def test_what_both_judges_give_counts_a_match_or_none(self):
        self.assertEqual(br.verdict(both(m(1))), m(1))
        self.assertEqual(br.verdict(both(m(None, True))), m(None, True))

    def test_a_split_is_the_rulings_and_none_until_there_is_one(self):
        split = {"a": m(1), "b": m(None, True)}
        self.assertIsNone(br.verdict(split))
        self.assertEqual(br.verdict(dict(split, ruling=m(2))), m(2))
        self.assertIsNone(br.verdict({"a": m(1)}))  # one judge has not read it yet


class Score(unittest.TestCase):
    KEY = {"f1": {"configuration": "inc", "finding": 11}, "f2": {"configuration": "inc", "finding": 12},
           "f3": {"configuration": "inc", "finding": 13}, "f4": {"configuration": "inc", "finding": 14},
           "f5": {"configuration": "inc", "finding": 15}, "f6": {"configuration": "alt", "finding": 21}}

    def test_recall_counts_real_findings_found_and_labels_sort_the_rest(self):
        judges = {"f1": both(m(1)), "f2": both(m(1)),  # one Real finding found twice counts once
                  "f3": both(m(3)),                    # a False finding matched: a false finding
                  "f4": both(m(4)),                    # an Unknown match counts nowhere
                  "f5": both(m(None, True)),           # no match, a defect: new
                  "f6": both(m(2))}
        got = br.score(KNOWN, self.KEY, judges, "inc")
        self.assertEqual(got, {"recall": {"found": 1, "of": 2}, "false_findings": 1, "new_findings": ["f5"]})
        self.assertEqual(br.score(KNOWN, self.KEY, judges, "alt")["recall"], {"found": 1, "of": 2})

    def test_no_match_and_no_defect_is_a_false_finding(self):
        key = {"f1": {"configuration": "inc", "finding": 11}}
        self.assertEqual(br.score(KNOWN, key, {"f1": both(m(None, False))}, "inc"),
                         {"recall": {"found": 0, "of": 2}, "false_findings": 1, "new_findings": []})

    def test_a_split_with_no_ruling_leaves_the_measure_pending(self):
        judges = {f: both(m(1)) for f in self.KEY}
        judges["f2"] = {"a": m(1), "b": m(None, True)}
        self.assertEqual(br.score(KNOWN, self.KEY, judges, "inc"), {"pending": ["f2"]})
        judges["f2"]["ruling"] = m(None, True)
        self.assertEqual(br.score(KNOWN, self.KEY, judges, "inc")["new_findings"], ["f2"])

    def test_a_configuration_that_filed_nothing_scores_zero_of_the_real_findings(self):
        self.assertEqual(br.score(KNOWN, {}, {}, "inc"), {"recall": {"found": 0, "of": 2}, "false_findings": 0, "new_findings": []})


class Blind(unittest.TestCase):
    RAN = [{"configuration": "inc", "review": {"findings": [{"id": 11, "body": "a"}, {"id": 12, "body": "b"}]}},
           {"configuration": "alt", "review": {"findings": [{"id": 21, "body": "c"}]}}]

    def test_the_strip_names_no_configuration_and_no_label(self):
        strip, key = br.blind(7, "t-5", KNOWN, self.RAN)
        text = json.dumps(strip)
        for word in ("inc", "alt", "Real", "False", "Unknown", "label", "configuration"):
            self.assertNotIn(word, text)
        self.assertEqual(sorted(f["body"] for f in strip["findings"]), ["a", "b", "c"])
        self.assertEqual(sorted((k["configuration"], k["finding"]) for k in key.values()), [("alt", 21), ("inc", 11), ("inc", 12)])
        for f in strip["findings"]:  # the key maps a strip id back to the finding with that body
            self.assertEqual({11: "a", 12: "b", 21: "c"}[key[f["id"]]["finding"]], f["body"])

    def test_the_order_is_the_seeds_and_the_same_each_time(self):
        a = br.blind(7, "t-5", KNOWN, self.RAN)
        self.assertEqual(a, br.blind(7, "t-5", KNOWN, self.RAN))


class Results(unittest.TestCase):
    """write_review_results and cmd_score on a real results directory."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.suite = self.tmp.name
        self.out = os.path.join(self.suite, "results", "r1")
        os.makedirs(self.out)
        with open(os.path.join(self.suite, "draw.json"), "w") as f:
            json.dump({"picks": [{"ticket": "t-5", "findings": KNOWN}]}, f)
        self.tasks = {"t-5": {"findings": KNOWN}}

    @staticmethod
    def write(path, value):
        with open(path, "w") as f:
            json.dump(value, f)

    def read(self, *path):
        with open(os.path.join(self.out, *path)) as f:
            return json.load(f)

    def ran(self, conf, ids, commit="h", cost=0.5):
        return {"ticket": "t-5", "configuration": conf, "head": "h",
                "review": {"commit": commit, "findings": [{"id": i, "body": "b%d" % i} for i in ids], "cost_usd": cost}}

    def judge(self, key_to_match):
        os.makedirs(os.path.join(self.out, "judges"), exist_ok=True)
        self.write(os.path.join(self.out, "judges", "t-5.json"), key_to_match)

    def test_a_review_that_files_nothing_is_scored_zero_beside_one_that_does(self):
        br.write_review_results(self.out, 7, self.tasks, [self.ran("inc", [11, 12]), self.ran("alt", [])], self.write)
        key = self.read("key", "t-5.json")
        self.assertEqual({k["configuration"] for k in key.values()}, {"inc"})  # alt has nothing in the key
        self.judge({f: both(m(1)) for f in key})
        self.assertEqual(br.cmd_score(self.out, self.write), 0)
        self.assertEqual(self.read("t-5.alt.json")["judged"], {"recall": {"found": 0, "of": 2}, "false_findings": 0, "new_findings": []})
        self.assertEqual(self.read("t-5.inc.json")["judged"]["recall"], {"found": 1, "of": 2})

    def test_every_configuration_filing_nothing_is_still_scored(self):
        br.write_review_results(self.out, 7, self.tasks, [self.ran("inc", []), self.ran("alt", [])], self.write)
        self.assertEqual(br.cmd_score(self.out, self.write), 0)
        for conf in ("inc", "alt"):
            self.assertEqual(self.read("t-5.%s.json" % conf)["judged"]["recall"], {"found": 0, "of": 2})

    def test_a_split_without_a_ruling_gives_a_nonzero_count_until_it_is_ruled(self):
        br.write_review_results(self.out, 7, self.tasks, [self.ran("inc", [11]), self.ran("alt", [21])], self.write)
        key = self.read("key", "t-5.json")
        sid = next(f for f, k in key.items() if k["configuration"] == "inc")
        judges = {f: both(m(None, True)) for f in key}
        judges[sid] = {"a": m(1), "b": m(None, True)}
        self.judge(judges)
        self.assertEqual(br.cmd_score(self.out, self.write), 1)
        self.assertEqual(self.read("t-5.inc.json")["judged"], {"pending": [sid]})
        self.assertEqual(self.read("t-5.alt.json")["judged"]["new_findings"], [next(f for f in key if f != sid)])
        judges[sid]["ruling"] = m(1)
        self.judge(judges)
        self.assertEqual(br.cmd_score(self.out, self.write), 0)
        self.assertEqual(self.read("t-5.inc.json")["judged"]["recall"], {"found": 1, "of": 2})

    def test_a_review_of_another_head_has_a_measure_that_is_not_scored_or_in_the_strip(self):
        br.write_review_results(self.out, 7, self.tasks, [self.ran("inc", [11]), self.ran("alt", [21], commit="other")], self.write)
        moved = self.read("t-5.alt.json")
        self.assertEqual((moved["head_moved"], moved["reviewed"], moved["filed"], moved["cost_usd"]), (True, "other", 1, 0.5))
        key = self.read("key", "t-5.json")
        self.assertEqual({k["configuration"] for k in key.values()}, {"inc"})
        self.judge({f: both(m(1)) for f in key})
        self.assertEqual(br.cmd_score(self.out, self.write), 0)
        self.assertIsNone(self.read("t-5.alt.json")["judged"])
        self.assertIsNotNone(self.read("t-5.inc.json")["judged"])

    def test_the_measures_count_the_labels_of_the_known_findings(self):
        br.write_review_results(self.out, 7, self.tasks, [self.ran("inc", [11])], self.write)
        got = self.read("t-5.inc.json")
        self.assertEqual((got["known"], got["unknown"], got["filed"], got["head_moved"]), ({"Real": 2, "False": 1, "Unknown": 1}, 1, 1, False))
        self.assertEqual(self.read("blind", "t-5.json")["known"], [{"id": k["id"], "body": k["body"]} for k in KNOWN])


class Push(unittest.TestCase):
    """The frozen head's push, against real git (F-3352): nothing is force-pushed. A later
    draw can freeze the mirror's diff at another head, so the run reads the ticket branches
    the mirror holds and starts the instance's ids past them (start_ids)."""

    def git(self, cwd, *a):
        return subprocess.run(["git", "-C", cwd, *a], capture_output=True, text=True, check=True).stdout.strip()

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        t = self.tmp.name
        self.clone = os.path.join(t, "clone")
        os.mkdir(self.clone)
        self.git(self.clone, "init", "-q")
        self.git(self.clone, "config", "user.email", "a@example.invalid")
        self.git(self.clone, "config", "user.name", "a")
        self.commits = []
        for n in (1, 2):
            with open(os.path.join(self.clone, "f"), "w") as f:
                f.write("%d\n" % n)
            self.git(self.clone, "add", "f")
            self.git(self.clone, "commit", "-q", "-m", "c%d" % n)
            self.commits.append(self.git(self.clone, "rev-parse", "HEAD"))
        os.mkdir(os.path.join(t, "o"))
        self.bare = os.path.join(t, "o", "mirror.git")
        subprocess.run(["git", "init", "-q", "--bare", self.bare], check=True)
        self.base = "file://%s/" % os.path.join(t, "o")

    def push(self, commit, branch):
        br.push(mirror.git, self.clone, "mirror", commit, branch, git_base=self.base)

    def branches(self):
        return dict(reversed(l.split()) for l in self.git(self.bare, "for-each-ref", "--format=%(objectname) %(refname)").splitlines())

    def test_a_later_run_pushes_the_same_head_under_any_ticket_id(self):
        head = self.commits[1]
        self.push(head, "yard/t-1")
        self.push(head, "yard/t-1")  # the same diff in the same position: nothing to do
        self.push(head, "yard/t-2")  # in another position: the earlier branch stays
        self.assertEqual(self.branches(), {"refs/heads/yard/t-1": head, "refs/heads/yard/t-2": head})

    def test_another_commit_on_a_branch_that_has_one_is_refused_not_forced(self):
        self.push(self.commits[1], "yard/t-1")
        self.git(self.clone, "checkout", "-q", "-b", "side", self.commits[0])
        with open(os.path.join(self.clone, "f"), "w") as f:
            f.write("side\n")
        self.git(self.clone, "commit", "-q", "-a", "-m", "side")
        other = self.git(self.clone, "rev-parse", "HEAD")
        with self.assertRaises(subprocess.CalledProcessError):  # not a fast-forward of what the branch holds
            self.push(other, "yard/t-1")
        self.assertEqual(self.branches(), {"refs/heads/yard/t-1": self.commits[1]})

    def test_the_ticket_branches_a_mirror_holds_are_read_from_its_refs(self):
        self.push(self.commits[0], "yard/t-3")
        self.push(self.commits[1], "yard/t-12")
        self.push(self.commits[1], "bench/r1")
        refs = mirror.remote_refs(self.bare)
        self.assertEqual(br.ticket_branch_ids(refs), {3, 12})


class Ids(unittest.TestCase):
    """start_ids on a store shaped as yardd's: an AUTOINCREMENT tickets table."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.db = os.path.join(self.tmp.name, "yard.db")
        con = sqlite3.connect(self.db)
        con.execute("CREATE TABLE tickets (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT)")
        con.execute("CREATE TABLE jobs (id INTEGER PRIMARY KEY AUTOINCREMENT)")
        con.commit()
        con.close()

    def file(self):
        con = sqlite3.connect(self.db)
        try:
            with con:
                return con.execute("INSERT INTO tickets (title) VALUES ('x')").lastrowid
        finally:
            con.close()

    def test_a_fresh_store_gives_one_and_start_ids_moves_the_next_id_past_a_branch(self):
        self.assertEqual(br.next_ticket(self.db), 1)
        br.start_ids(self.db, 12)
        self.assertEqual(br.next_ticket(self.db), 13)
        self.assertEqual(self.file(), 13)  # the store gives the id next_ticket said
        self.assertEqual(br.next_ticket(self.db), 14)

    def test_start_ids_never_moves_the_ids_back(self):
        for _ in range(3):
            self.file()
        br.start_ids(self.db, 1)
        self.assertEqual(br.next_ticket(self.db), 4)
        self.assertEqual(self.file(), 4)


if __name__ == "__main__":
    unittest.main()
