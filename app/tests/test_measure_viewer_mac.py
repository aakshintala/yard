#!/usr/bin/env python3
"""Guard against false performance claims and touching an existing app during measurement."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

APP = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("measure_viewer_mac", APP / "measure_viewer_mac.py")
measure = importlib.util.module_from_spec(spec)
spec.loader.exec_module(measure)


def line(event, ms, **extra):
    return measure.PREFIX + json.dumps(dict(event=event, ms=ms, signal="frame_drawn", **extra))


def scroll_line(disturbed=False, intervals=None):
    if intervals is None:
        intervals = [{"ms": 55, "offset": 40}, {"ms": 32, "offset": 80},
                     {"ms": 10, "offset": 120}, {"ms": 20, "offset": 160}]
    return measure.PREFIX + json.dumps(dict(event="scroll", signal="frame_drawn",
                                            disturbed=disturbed, intervals=intervals))


class ViewerMeasurements(unittest.TestCase):
    def test_only_one_valid_draw_signal_can_be_reported_as_a_measured_figure(self):
        valid = line("first_draw", 42)
        self.assertEqual(measure.figure("unrelated startup log\n" + valid, "first_draw"), 42)
        for output in ("", "process launched in 12 ms", measure.PREFIX + "not json",
                       line("first_draw", -1), line("first_draw", float("nan")),
                       line("first_draw", float("inf")), line("first_draw", 10 ** 400),
                       line("first_draw", True),
                       valid + "\n" + valid, valid + "\n" + line("first_draw", -1),
                       valid + "\n" + measure.PREFIX + "not json", line("scroll", 9),
                       line("scroll", 9, intervals=0), line("scroll", 9, intervals=True)):
            with self.subTest(output=output):
                event = "scroll" if '"scroll"' in output else "first_draw"
                self.assertIsNone(measure.figure(output, event))
        self.assertIsNotNone(measure.figure(scroll_line(), "scroll"))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            measure.report("First draw", None, 100)
            measure.report("First draw", 101, 100)
        self.assertIn("unmeasured", out.getvalue())
        self.assertIn("miss", out.getvalue())
        self.assertNotIn("hit", out.getvalue())

    def test_missing_scroll_log_never_claims_memory_target_passed(self):
        for scroll, expected in (("", "unmeasured"), (scroll_line(), "hit")):
            out = io.StringIO()
            with patch.object(measure, "run", side_effect=[
                (100, line("first_draw", 42)), (100, line("first_draw", 60)),
                (1000, line("first_draw", 10)),
                (1300, line("first_draw", 60) + "\n" + scroll),
            ]), contextlib.redirect_stdout(out):
                measure.main("fake-viewer")
            text = out.getvalue()
            if expected == "hit":
                self.assertIn("Ten minus zero RSS: 300 KiB; 30 MB (decimal) target: hit", text)
                self.assertIn("Slowest frame scrolling ten pages: 32.000 ms at offset 80.000 points", text)
                self.assertIn("Scroll: target 16.667 ms: miss", text)
            else:
                self.assertIn("Ten minus zero RSS target: unmeasured", text)

    def test_scroll_report_clean_disturbed_and_malformed(self):
        clean = measure.figure(scroll_line(), "scroll")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            measure.report_scroll(clean)
        self.assertIn("First interval: 55.000 ms at offset 40.000", out.getvalue())
        self.assertIn("32.000 ms at offset 80.000 points; median 20.000 ms; count 3; above 16.667 ms: 2", out.getvalue())
        self.assertIn("target 16.667 ms: miss", out.getvalue())
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            measure.report_scroll(measure.figure(scroll_line(
                disturbed=True, intervals=[{"ms": 16, "offset": -8},
                                           {"ms": 18, "offset": 32}]), "scroll"))
        self.assertIn("First interval: 16.000 ms at offset -8.000", out.getvalue())
        self.assertIn("disturbed by other scrolling; run again", out.getvalue())
        self.assertNotIn("unmeasured", out.getvalue())
        self.assertNotIn("target 16.667 ms: miss", out.getvalue())
        self.assertNotIn("target 16.667 ms: hit", out.getvalue())
        for malformed in (scroll_line(intervals=[]), scroll_line(intervals=[{"ms": 1, "offset": 40}]),
                          scroll_line(intervals=[{"ms": 1, "offset": 40}, {"ms": 2}]),
                          scroll_line(intervals=[{"ms": 1, "offset": 40}, {"ms": True, "offset": 80}]),
                          scroll_line(intervals=[{"ms": 1, "offset": 40}, {"ms": -2, "offset": 80}]),
                          scroll_line(intervals=[{"ms": 1, "offset": 40}, {"ms": 2, "offset": float("nan")}]),
                          scroll_line(intervals=[{"ms": 1, "offset": 40}, {"ms": 2, "offset": True}]),
                          scroll_line() + "\n" + scroll_line(), measure.PREFIX + "not json"):
            with self.subTest(malformed=malformed):
                self.assertIsNone(measure.figure(malformed, "scroll"))
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    measure.report_scroll(measure.figure(malformed, "scroll"))
                self.assertIn("unmeasured", out.getvalue())

    def test_runner_samples_and_stops_only_the_process_it_started(self):
        for exited in (False, True):
            process = Mock(pid=123, returncode=2)
            process.poll.return_value = 2 if exited else None
            process.communicate.side_effect = (
                [(line("first_draw", 42), None), (line("first_draw", 42), None)] if exited else
                [subprocess.TimeoutExpired("fake-viewer", 15), (line("first_draw", 42), None)]
            )
            with patch.object(measure.subprocess, "Popen", return_value=process) as launch, \
                    patch.object(measure.subprocess, "run", return_value=Mock(stdout="1200")) as ps, \
                    contextlib.redirect_stdout(io.StringIO()):
                rss, output = measure.run("fake-viewer", 10)
            self.assertEqual(output, line("first_draw", 42))
            self.assertEqual(launch.call_args.args[0], ["fake-viewer", "--show-page-samples"])
            self.assertEqual(launch.call_args.kwargs["env"]["YARD_PAGE_MEASURE"], "1")
            if exited:
                self.assertIsNone(rss)
                ps.assert_not_called()
                process.terminate.assert_not_called()
            else:
                self.assertEqual(rss, 1200)
                self.assertEqual(ps.call_args.args[0], ["ps", "-o", "rss=", "-p", "123"])
                process.terminate.assert_called_once()
            self.assertEqual(process.communicate.call_count, 2)

    def test_successful_build_measures_fresh_binary_with_and_without_slot_copy(self):
        for job in (False, True):
            with self.subTest(yard_job=job), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                work = root / "worktree"
                work.mkdir()
                tools = root / "bin"
                tools.mkdir()
                slot = root / "slot" / "app"
                slot.mkdir(parents=True)
                target = root / "build-output"
                (target / "release").mkdir(parents=True)
                (target / "release/yard-app").write_text("fresh-release")
                destination = work / "target/page-viewer-measure/yard-app"
                destination.parent.mkdir(parents=True)
                destination.write_text("stale-release")
                # Substitute only the installed yard executable, not the command under test.
                script = work / "measure-viewer-mac.sh"
                script.write_text((APP / script.name).read_text().replace(
                    "/usr/local/bin/yard", str(tools / "yard")))
                (work / "measure_viewer_mac.py").write_text(
                    "import pathlib, sys\n"
                    "print('measured-path:', sys.argv[1])\n"
                    "print('measured-build:', pathlib.Path(sys.argv[1]).read_text())\n")
                commands = {
                    "cargo": """case "$1" in
build) echo "cargo-build-at:$PWD" ;;
metadata) printf '{"target_directory":"%s"}\\n' "$FAKE_TARGET" ;;
*) exit 8 ;;
esac""",
                    "yard": """[ "$1 $2 $3" = 'slot run --' ] || exit 8
shift 3
echo slot-invoked
cd "$FAKE_SLOT"
exec "$@"
""",
                    "sysctl": "echo test-device",
                    "sw_vers": "echo test-os",
                    "git": "echo test-commit",
                }
                for name, body in commands.items():
                    path = tools / name
                    path.write_text("#!/bin/sh\n" + body + "\n")
                    path.chmod(0o755)
                env = dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}",
                           FAKE_TARGET=str(target), FAKE_SLOT=str(slot))
                env.pop("YARD_JOB", None)
                if job:
                    env["YARD_JOB"] = "test-job"
                report = root / "report.txt"
                result = subprocess.run(["bash", str(script), str(report)],
                                        env=env, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                text = report.read_text()
                self.assertEqual("slot-invoked" in text, job)
                self.assertIn(f"cargo-build-at:{slot if job else work}", text)
                self.assertIn(f"measured-path: {destination}", text)
                self.assertIn("measured-build: fresh-release", text)
                self.assertNotIn("stale-release", text)
                self.assertFalse((slot / "target/page-viewer-measure/yard-app").exists())

    def test_chief_without_yard_job_builds_directly_and_records_failure(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            script = root / "measure-viewer-mac.sh"
            script.write_bytes((APP / script.name).read_bytes())
            for name, body in {"cargo": "echo direct-cargo-invoked; exit 9",
                               "sysctl": "echo test-device", "sw_vers": "echo test-os",
                               "git": "echo test-commit"}.items():
                path = root / name
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)
            env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}")
            env.pop("YARD_JOB", None)
            report = root / "report.txt"
            result = subprocess.run(["bash", str(script), str(report)], env=env, capture_output=True)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("direct-cargo-invoked", report.read_text())
            self.assertIn("All figures unavailable: release build failed", report.read_text())


if __name__ == "__main__":
    unittest.main()
