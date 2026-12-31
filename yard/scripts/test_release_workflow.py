"""Tests for the release workflow's repo guard."""
import importlib.util
import re
import subprocess
import tempfile
from pathlib import Path
import unittest

SCRIPTS = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("release_guard", SCRIPTS / "check-release-workflow.py")
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)
WORKFLOW = SCRIPTS.parent.parent / ".github/workflows/yard.yml"


class ReleaseWorkflowTest(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text()

    def test_real_workflow_passes(self):
        self.assertEqual(guard.errors(self.text), [])

    def test_full_checkout_can_run_quarantine_check(self):
        checkout = self.text.split('- &checkout\n', 1)[1].split('      - &scope', 1)[0]
        self.assertIn('fetch-depth: 0', checkout)
        step = self.text.split('- &quarantine_check\n', 1)[1]
        command = re.search(r'^        run: (.+)$', step, re.M).group(1)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(['git', 'init', '--quiet', str(root / 'repo')], check=True)
            subprocess.run(['git', 'init', '--quiet', '--bare', str(root / 'remote')], check=True)
            repo = root / 'repo'
            subprocess.run(['git', '-C', str(repo), 'remote', 'add', 'origin', str(root / 'remote')], check=True)
            scripts = repo / 'yard/scripts'
            scripts.mkdir(parents=True)
            (scripts / 'quarantine-check.sh').write_text('echo quarantine-ran\n')
            result = subprocess.run(command, cwd=repo / 'yard', shell=True, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('quarantine-ran', result.stdout)

    def test_missing_or_renamed_jobs_fail(self):
        for name in ("release-linux", "release-linux-arm64", "release-macos"):
            with self.subTest(name=name):
                self.assertTrue(guard.errors(self.text.replace(f"  {name}:", "  renamed:")))

    def test_each_job_requires_the_exact_main_push_condition(self):
        for name in ("release-linux", "release-linux-arm64", "release-macos"):
            with self.subTest(name=name):
                old = f"  {name}:\n    {guard.CONDITION}"
                for replacement in ("", "if: github.event_name == 'push'", "if: true"):
                    self.assertTrue(guard.errors(self.text.replace(old, f"  {name}:\n    {replacement}")))

    def test_ui_name_cannot_be_changed(self):
        self.assertTrue(guard.errors(self.text.replace("  release-linux:\n", "  release-linux:\n    name: other\n")))

    def test_condition_inside_step_does_not_count(self):
        old = f"  release-linux:\n    {guard.CONDITION}"
        self.assertTrue(guard.errors(self.text.replace(old, f"  release-linux:\n      {guard.CONDITION}")))


if __name__ == "__main__":
    unittest.main()
