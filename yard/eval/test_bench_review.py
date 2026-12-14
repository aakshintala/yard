"""Tests of a review suite's labels: bench_review.py.
Run: python3 -m unittest discover -s eval (from yard/)."""
import importlib.util
import os
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("bench_review", os.path.join(HERE, "bench_review.py"))
br = importlib.util.module_from_spec(spec)
spec.loader.exec_module(br)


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


if __name__ == "__main__":
    unittest.main()
