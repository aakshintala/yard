"""Tests of a bench run's report: bench_report.py, on fixture measures.
Run: python3 -m unittest discover -s eval (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("bench_report", os.path.join(HERE, "bench_report.py"))
rep = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rep)

SUITE = 'kind = "%s"\nstep = "build"\ntier = "normal"\nhost = "box"\nseed = 1\nquota_cap = "40%%"\n'
TICKETS = ["t-%d" % n for n in range(1, 9)]
DIFFS = ["t-%d" % n for n in range(1, 13)]


class Fixture:
    """A suite directory with one run's results, written as bench_run and the judges do."""

    def __init__(self, kind, confs=("incumbent", "candidate"), tickets=None):
        self.tmp = tempfile.TemporaryDirectory()
        self.suite = os.path.join(self.tmp.name, "bench", "s")
        self.results = os.path.join(self.suite, "results", "r1")
        os.makedirs(os.path.join(self.results, "judges"))
        with open(os.path.join(self.suite, "suite.toml"), "w") as f:
            f.write(SUITE % kind)
        self.log = {"suite": "s", "run": "r1", "commit": "c" * 40, "configurations": [{"name": c} for c in confs],
                    "tickets": list(tickets or (TICKETS if kind == "run" else DIFFS)), "ran": [], "stopped": [], "not_run": []}

    def write(self, rel, value):
        with open(os.path.join(self.results, rel), "w") as f:
            json.dump(value, f)

    def ticket(self, t, conf, outcome="merged", cost=1.0, scores=None, judges=True, known=False, extra=None, unfilled=None):
        """A run suite's ticket that ended: measure.py row's file, and judges with every
        item scored `scores` (a, b) when it merged."""
        self.log["ran"].append({"ticket": t, "configuration": conf})
        fields = {"outcome": outcome, "fix_rounds": 1, ("cost_usd_known" if known else "cost_usd"): cost}
        fields.update(extra or {})
        self.write("%s.%s.json" % (t, conf), {"arm": "yard", "ticket": "01", "fields": fields, "unfilled": unfilled or {}})
        if outcome == "merged" and judges:
            a, b = scores or ([2] * 5, [2] * 5)
            self.write("judges/%s.%s.json" % (t, conf), {"a": a, "b": b})

    def stop(self, t, conf, reason):
        self.log["stopped"].append({"ticket": t, "configuration": conf, "step": "build", "reason": reason})

    def diff(self, t, conf, found, of=2, false=0, cost=1.0, moved=False, unknown=1, judged=True, new=()):
        j = {"recall": {"found": found, "of": of}, "false_findings": false, "new_findings": list(new)} if judged else None
        self.write("%s.%s.json" % (t, conf), {"ticket": t, "configuration": conf, "head": "h", "reviewed": "h", "head_moved": moved,
                                               "filed": found + false, "cost_usd": cost, "known": {}, "unknown": unknown, "judged": j})

    def run(self):
        self.write("run.json", self.log)
        err = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            code = rep.main([self.results])
        self.err = err.getvalue()
        path = self.results + ".md"
        self.text = None
        if os.path.exists(path):
            with open(path) as f:
                self.text = f.read()
        return code


def all_merged(fx, inc_cost=2.0, cand_cost=1.0, cand_scores=None, confs=("candidate",)):
    for t in TICKETS:
        fx.ticket(t, "incumbent", cost=inc_cost)
        for c in confs:
            fx.ticket(t, c, cost=cand_cost, scores=cand_scores)


class RunSuite(unittest.TestCase):
    def mixed_costs(self, inc_known, cand_known_ticket_count):
        """Eight pairs, the incumbent at 2.0 and the candidate at 1.0; the first
        `cand_known_ticket_count` candidate costs are lower bounds."""
        fx = Fixture("run")
        for n, t in enumerate(TICKETS):
            fx.ticket(t, "incumbent", cost=2.0, known=inc_known)
            fx.ticket(t, "candidate", cost=1.0, known=n < cand_known_ticket_count)
        return fx

    def test_a_candidate_cost_that_is_only_a_lower_bound_is_not_replace(self):
        fx = self.mixed_costs(False, 5)  # the median pair's candidate cost is incomplete
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("## candidate against incumbent: Fallback", fx.text)
        self.assertIn("its true median cost is not shown to be lower", fx.text)
        self.assertIn("candidate 5 of 8", fx.text)  # incomplete costs counted per configuration

    def test_an_incumbent_with_incomplete_costs_loses_to_a_complete_cheaper_candidate(self):
        fx = self.mixed_costs(True, 0)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("## candidate against incumbent: Replace", fx.text)
        self.assertIn("incumbent 8 of 8", fx.text)

    def test_the_summary_prints_a_median_with_a_lower_bound_as_at_least(self):
        fx = self.mixed_costs(True, 5)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("Median cost over those pairs: candidate >= 1.00, incumbent >= 2.00", fx.text)

    def test_a_few_incomplete_candidate_costs_below_the_median_still_replace(self):
        fx = self.mixed_costs(False, 3)  # the median of eight is a complete cost
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("## candidate against incumbent: Replace", fx.text)

    def test_the_layer_a_measures_and_their_unfilled_reasons_are_in_the_report(self):
        fx = Fixture("run")
        all_merged(fx)
        fx.ticket("t-1", "candidate", extra={"hands": 3, "rulings_asked": 2, "role_wakes": 7, "wall_seconds": 900, "mutants": "success", "ci_green_first_push": True},
                  unfilled={"files_outside_plan": "no plan's file list given"})
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("| t-1 | candidate | 3 | 2 | 7 | 900 | success | ci_green_first_push=True | files_outside_plan: no plan's file list given |", fx.text)

    def test_replace(self):
        fx = Fixture("run")
        all_merged(fx)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("## candidate against incumbent: Replace", fx.text)
        self.assertIn("Pairs merged in both: 8", fx.text)
        self.assertIn("8 tickets show a large difference and hide a small one", fx.text)
        self.assertIn("no significance figure", fx.text)

    def test_fallback_when_cost_is_not_lower(self):
        fx = Fixture("run")
        all_merged(fx, inc_cost=1.0, cand_cost=1.0)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Fallback", fx.text)

    def test_fallback_one_merge_fewer(self):
        fx = Fixture("run")
        for t in TICKETS:
            fx.ticket(t, "incumbent", cost=2.0)
            fx.ticket(t, "candidate", cost=1.0, outcome="not merged: open" if t == "t-8" else "merged")
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Fallback", fx.text)
        self.assertIn("Merged, over every ticket: candidate 7, incumbent 8", fx.text)

    def test_keep_when_layer_b_is_more_than_one_below(self):
        # 1.5 below per ticket: two items each half a point and one a full point below.
        fx = Fixture("run")
        all_merged(fx, cand_scores=([1, 1, 2, 2, 2], [2, 2, 1, 2, 2]))
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("Median Layer B total over those pairs: candidate 8.5, incumbent 10", fx.text)
        self.assertIn(": Keep", fx.text)

    def test_keep_two_merges_fewer(self):
        fx = Fixture("run")
        for t in TICKETS:
            fx.ticket(t, "incumbent", cost=2.0)
            fx.ticket(t, "candidate", cost=1.0, outcome="not merged: open" if t in ("t-7", "t-8") else "merged")
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Keep", fx.text)

    def test_not_settled_at_the_quota_cap_overrides_replace(self):
        fx = Fixture("run")
        all_merged(fx)
        fx.log["cap_reached"] = ["p1"]
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Not settled", fx.text)
        self.assertIn("the run stopped at its quota cap", fx.text)

    def test_not_settled_fewer_than_six_ended(self):
        # A ticket the stop rule stopped ended for that configuration; one the quota cap
        # or the run's end stopped ended for none.
        fx = Fixture("run")
        for t in TICKETS[:5]:
            fx.ticket(t, "incumbent", cost=2.0)
            fx.ticket(t, "candidate", cost=1.0)
        fx.ticket("t-6", "incumbent")
        fx.stop("t-6", "candidate", "quota cap")
        fx.stop("t-7", "incumbent", "cost 9.00 dollars is over the limit of 6.00")
        fx.stop("t-7", "candidate", "waited 24 hours on stopped")
        fx.stop("t-8", "incumbent", "the run ended")
        fx.stop("t-8", "candidate", "the run ended")
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("Ended in every configuration: 6 (t-1, t-2, t-3, t-4, t-5, t-7)", fx.text)
        self.assertNotIn("fewer than 6", fx.text)
        fx.log["stopped"][2]["reason"] = "interrupted"  # t-7's candidate now ended for no configuration
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Not settled", fx.text)
        self.assertIn("5 tickets ended in every configuration, fewer than 6", fx.text)
        self.assertIn("cost 9.00 dollars is over the limit", fx.text)  # every stop and its reason

    def test_not_settled_fewer_than_four_pairs(self):
        fx = Fixture("run")
        for t in TICKETS:
            fx.ticket(t, "incumbent", cost=2.0)
            fx.ticket(t, "candidate", cost=1.0, outcome="merged" if t in TICKETS[:3] else "not merged: open")
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Not settled", fx.text)
        self.assertIn("3 tickets merged in both candidate and incumbent, fewer than 4", fx.text)

    def test_cost_and_layer_b_use_only_pairs_both_merged(self):
        # The incumbent's cheap tickets the candidate did not merge do not count.
        fx = Fixture("run")
        for t in TICKETS:
            fx.ticket(t, "incumbent", cost=0.1 if t == "t-8" else 2.0)
            fx.ticket(t, "candidate", cost=1.0, outcome="not merged: open" if t == "t-8" else "merged")
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("Median cost over those pairs: candidate 1.00, incumbent 2.00", fx.text)

    def test_a_split_by_two_takes_the_ruling(self):
        fx = Fixture("run")
        all_merged(fx)
        fx.write("judges/t-1.candidate.json", {"a": [0, 2, 2, 2, 2], "b": [2, 2, 2, 2, 2], "ruling": {"1": 0}})
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("| t-1 | candidate | merged | 1 | 1.00 | 8 |", fx.text)

    def test_a_split_by_two_with_no_ruling_exits_1(self):
        fx = Fixture("run")
        all_merged(fx)
        fx.write("judges/t-3.candidate.json", {"a": [2, 2, 0, 2, 2], "b": [2, 2, 2, 2, 2]})
        self.assertEqual(fx.run(), 1)
        self.assertIn("t-3 (candidate)", fx.err)
        self.assertIn("tests (item 3)", fx.err)
        self.assertIsNone(fx.text)

    def test_a_merged_ticket_with_no_judges_file_exits_1(self):
        fx = Fixture("run")
        all_merged(fx)
        os.remove(os.path.join(fx.results, "judges", "t-2.incumbent.json"))
        self.assertEqual(fx.run(), 1)
        self.assertIn("judges/t-2.incumbent.json", fx.err)
        self.assertIsNone(fx.text)

    def test_three_configurations_each_against_the_first(self):
        fx = Fixture("run", confs=("incumbent", "b", "c"))
        all_merged(fx, confs=("b", "c"))
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("## b against incumbent: Replace", fx.text)
        self.assertIn("## c against incumbent: Replace", fx.text)
        self.assertIn("b and c each say Replace", fx.text)

    def test_a_private_string_writes_nothing(self):
        fx = Fixture("run")
        all_merged(fx)
        fx.stop("t-1", "candidate", "waited on /" + "Users/someone/x")
        self.assertEqual(fx.run(), 4)
        self.assertIn("home path", fx.err)
        self.assertIsNone(fx.text)


def review_all(fx, inc=(2, 0, 2.0), cand=(2, 0, 1.0), diffs=DIFFS):
    for t in diffs:
        fx.diff(t, "incumbent", found=inc[0], false=inc[1], cost=inc[2])
        fx.diff(t, "candidate", found=cand[0], false=cand[1], cost=cand[2])


class ReviewSuite(unittest.TestCase):
    def test_replace(self):
        fx = Fixture("review")
        review_all(fx)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Replace", fx.text)
        self.assertIn("Unknown known findings in that set, counted in neither recall nor false findings: 12", fx.text)
        self.assertIn("12 diffs show a large difference", fx.text)

    def test_new_findings_are_listed_per_diff_and_configuration(self):
        fx = Fixture("review")
        review_all(fx)
        fx.diff("t-2", "candidate", found=2, cost=1.0, new=["f-7", "f-9"])
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("| t-2 | candidate | 2 | 2 of 2 | 0 | f-7, f-9 | 1.00 | reviewed |", fx.text)
        self.assertIn("| t-2 | incumbent | 2 | 2 of 2 | 0 | none | 2.00 | reviewed |", fx.text)

    def test_fallback_one_finding_fewer_in_total(self):
        fx = Fixture("review")
        review_all(fx)
        fx.diff("t-1", "candidate", found=1, cost=1.0)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("Recall, total over the diff set: candidate 23, incumbent 24", fx.text)
        self.assertIn(": Fallback", fx.text)

    def test_keep_on_more_false_findings(self):
        fx = Fixture("review")
        review_all(fx)
        fx.diff("t-1", "candidate", found=2, false=1, cost=1.0)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn(": Keep", fx.text)

    def test_head_moved_leaves_the_set_and_not_settled(self):
        fx = Fixture("review")
        review_all(fx)
        for t in ("t-1", "t-2", "t-3"):
            fx.diff(t, "candidate", found=0, cost=1.0, moved=True, judged=False)
        self.assertEqual(fx.run(), 0, fx.err)
        self.assertIn("Diff set (ran in every configuration, head unmoved): 9", fx.text)
        self.assertIn(": Not settled", fx.text)

    def test_an_unscored_measure_exits_1(self):
        fx = Fixture("review")
        review_all(fx)
        fx.diff("t-4", "incumbent", found=0, judged=False)
        self.assertEqual(fx.run(), 1)
        self.assertIn("t-4 (incumbent) is not scored", fx.err)
        self.assertIsNone(fx.text)


if __name__ == "__main__":
    unittest.main()
