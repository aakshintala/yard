#!/usr/bin/env python3
"""Phone measurements must not turn failed launches or invalid logs into figures."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import measure_viewer_phone as phone


def line(**event):
    return phone.PREFIX + json.dumps(event)


class PhoneReport(unittest.TestCase):
    def test_memory_requires_exactly_one_positive_integer(self):
        valid = line(event="memory", bytes=123456)
        self.assertEqual(phone.memory(valid), 123456)
        for output in ("", valid + "\n" + valid, phone.PREFIX + "bad",
                       *(line(event="memory", bytes=x) for x in (None, 0, -1, True, 1.5, "123"))):
            with self.subTest(output=output):
                self.assertIsNone(phone.memory(output))

    def test_report_calculates_rss_and_size_only_from_valid_cases(self):
        draw = line(event="first_draw", signal="ui_frame_poll", ms=42)
        scroll = line(event="scroll", signal="ui_frame_poll", disturbed=False,
                      intervals=[{"ms": 20, "offset": 40}, {"ms": 15, "offset": 80}])
        milestones = [line(event="cpu_first_draw", stage=stage, cpu_ms=ms)
                      for stage, ms in (("load_end", 0.2), ("view_start", 1),
                                        ("view_end", 1.5), ("ready", 2))]
        cpu_scroll = line(event="cpu_scroll", disturbed=False,
                          steps=[{"offset": 40, "cpu_ms": 3.5}, {"offset": 80, "cpu_ms": None}])
        args = ["runner", "phone-id", "bundle-id", "--with-pages-bytes", "5000",
                "--without-pages-bytes", "4000", "--size-method", "two release exports"]
        for last, expected in ((scroll, "Ten minus zero RSS: 300 bytes; 30 MB (decimal) target: hit"),
                               ("", "Ten minus zero RSS target: unmeasured")):
            out = io.StringIO()
            with patch.object(sys, "argv", args), patch.object(phone, "launch", side_effect=[
                (draw + "\n" + "\n".join(milestones), None), (draw, None),
                (draw + "\n" + line(event="memory", bytes=1000), None),
                (last + "\n" + cpu_scroll + "\n" + line(event="memory", bytes=1300), None),
            ]) as launch, contextlib.redirect_stdout(out):
                phone.main()
            self.assertIn(expected, out.getvalue())
            for milestone in milestones:
                self.assertIn(milestone, out.getvalue())
            self.assertIn(cpu_scroll, out.getvalue())
            self.assertIn("time from frame to frame on the UI thread, not what reached the screen", out.getvalue())
            self.assertIn("UI-thread ready signal", out.getvalue())
            if last:
                self.assertIn("UI-thread frame polls", out.getvalue())
            self.assertIn("added: 1000 bytes", out.getvalue())
            self.assertIn("two release exports", out.getvalue())
            self.assertEqual([c.args[2:] for c in launch.call_args_list], [(1, 0), (1, 1), (0, 0), (10, 0)])

    def test_phone_signal_requires_one_valid_line(self):
        valid = line(event="first_draw", signal="ui_frame_poll", ms=42)
        self.assertEqual(phone.figure(valid, "first_draw", phone.PHONE_SIGNAL), 42)
        for output in ("", valid + "\n" + valid,
                       line(event="first_draw", signal="frame_drawn", ms=42),
                       line(event="first_draw", signal="ui_frame_poll", ms=-1)):
            with self.subTest(output=output):
                self.assertIsNone(phone.figure(output, "first_draw", phone.PHONE_SIGNAL))
        scroll = line(event="scroll", signal="ui_frame_poll", disturbed=False,
                      intervals=[{"ms": 20, "offset": 40}, {"ms": 16, "offset": 80}])
        self.assertIsNotNone(phone.figure(scroll, "scroll", phone.PHONE_SIGNAL))
        for output in ("", scroll + "\n" + scroll,
                       line(event="scroll", signal="ui_frame_poll", disturbed=False, intervals=[]),
                       line(event="scroll", signal="frame_drawn", disturbed=False,
                            intervals=[{"ms": 20, "offset": 40}, {"ms": 16, "offset": 80}])):
            with self.subTest(output=output):
                self.assertIsNone(phone.figure(output, "scroll", phone.PHONE_SIGNAL))

    def test_absent_download_comparison_is_unmeasured(self):
        out = io.StringIO()
        with patch.object(sys, "argv", ["runner", "phone", "bundle"]), \
                patch.object(phone, "launch", return_value=(None, "launch failed")), \
                contextlib.redirect_stdout(out):
            phone.main()
        self.assertIn("Download size added by pages: unmeasured", out.getvalue())
        self.assertNotIn("added: ", out.getvalue())

    def test_failed_and_locked_launches_are_named_not_figures(self):
        for result in (Mock(returncode=1, stdout=b"device locked"),
                       subprocess.TimeoutExpired("devicectl", 25, output=b"device locked")):
            with self.subTest(result=result), patch.object(phone.subprocess, "run", side_effect=[result]):
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    rss, log = phone.run_case("id", "bundle", "report.json", 1)
                self.assertIsNone(rss)
                self.assertEqual(log, "")
                self.assertIn("report.json: unmeasured", out.getvalue())
                self.assertIn("locked", out.getvalue())

    def test_launch_passes_case_environment_without_uninstall(self):
        log = line(event="memory", bytes=1000).encode()
        with patch.object(phone.subprocess, "run", side_effect=subprocess.TimeoutExpired("devicectl", 25, output=log)) as run:
            output, error = phone.launch("phone", "bundle", 10, 1)
        self.assertIsNone(error)
        self.assertIn("memory", output)
        command = run.call_args.args[0]
        self.assertNotIn("uninstall", command)
        self.assertEqual(json.loads(command[command.index("--environment-variables") + 1]),
                         {"YARD_PAGE_COUNT": "10", "YARD_PAGE_START": "1", "YARD_PAGE_MEASURE": "1"})
        self.assertEqual(command[-3:], ["bundle", "--", "--show-page-samples"])


if __name__ == "__main__":
    unittest.main()
