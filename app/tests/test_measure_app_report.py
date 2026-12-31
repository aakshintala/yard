"""Malformed timing data must not become a reassuring number in the report."""

import importlib.util
import sys
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location(
    "measure_app_report", Path(__file__).resolve().parents[1] / "measure_app_report.py"
)
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import measure_app_runner as runner


class ReportTest(unittest.TestCase):
    def test_five_runs_median_and_slowest(self):
        runs = [report.figures(f'yard-app-measure {{"figure":"start","value":{n},"signal":"frame_drawn"}}',
                               ["start"]) for n in (8, 2, 6, 4, 10)]
        self.assertEqual(report.summary(runs, "start"), (6, 10))
        self.assertIsNone(report.summary(runs[:4], "start"))

    def test_report_keeps_scroll_reasons_in_each_run(self):
        text = ('other log\n'
                'yard-app-scroll-unmeasured channel: channel scan timed out\n'
                'yard-app-scroll-unmeasured thread: channel scan timed out\n'
                'yard-app-measure {"figure":"start","value":4,"signal":"frame_drawn"}\n')
        self.assertEqual(runner.timing_lines(text), [
            'yard-app-scroll-unmeasured channel: channel scan timed out',
            'yard-app-scroll-unmeasured thread: channel scan timed out',
            'yard-app-measure {"figure":"start","value":4,"signal":"frame_drawn"}',
        ])

    def test_unfinished_or_malformed_run_names_each_missing_scroll(self):
        channel_reason = 'yard-app-scroll-unmeasured channel: channel scan timed out'
        self.assertEqual(runner.missing_scroll_lines(channel_reason), [
            'yard-app-scroll-unmeasured thread: missing or invalid scroll output; run may not have finished'])
        self.assertEqual(len(runner.missing_scroll_lines('')), 2)
        complete = '\n'.join(
            f'yard-app-measure {{"figure":"{label}.scroll.{stat}","value":1,"signal":"frame_drawn"}}'
            for label in ('channel', 'thread')
            for stat in ('median_ms', 'p95_ms', 'slowest_ms', 'over_16_7'))
        self.assertEqual(runner.missing_scroll_lines(complete), [])

    def test_resource_samples_require_a_complete_series(self):
        rows = ["42 1.0 9.0 0 10M 4"] + ["42 2.0 3.0 0 10M 4"] * 30
        result = runner.resource_values({"footprint": "  phys_footprint: 12 MB\n",
                                         "top": "\n".join(rows)}, 42)
        self.assertEqual(result, {"footprint_kib": 12288, "cpu_percent": 2,
                                  "energy_impact": 3})
        result = runner.resource_values({"top": "\n".join(rows[:-1])}, 42)
        self.assertIsNone(result["footprint_kib"])
        self.assertIsNone(result["cpu_percent"])
        self.assertIsNone(result["energy_impact"])

    def test_missing_duplicate_and_invalid_are_unmeasured(self):
        prefix = 'yard-app-measure '
        valid = prefix + '{"figure":"start","value":4,"signal":"frame_drawn"}'
        for log in ('', valid + '\n' + valid, prefix + '{',
                    prefix + '{"figure":"start","value":4}',
                    prefix + '{"figure":"start","value":4,"value":5,"signal":"frame_drawn"}',
                    prefix + '{"figure":"start","value":true,"signal":"frame_drawn"}',
                    prefix + '{"figure":"start","value":-1}',
                    prefix + '{"figure":"start","value":NaN}'):
            with self.subTest(log=log):
                self.assertIsNone(report.figures(log, ["start"])["start"])
        runs = [report.figures(valid, ["start"])] * 4 + [report.figures('', ["start"])]
        self.assertIsNone(report.summary(runs, "start"))


if __name__ == "__main__":
    unittest.main()
