"""The eval runner must not silently omit failures or files."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().with_name("run_tests.py")
PASS = "import unittest\nclass T(unittest.TestCase):\n def test_ok(self): self.assertTrue(True)\n"
FAIL = "import unittest\nclass T(unittest.TestCase):\n def test_bad(self): self.fail('distinctive failure')\n"


class RunnerTests(unittest.TestCase):
    def run_files(self, files):
        with tempfile.TemporaryDirectory() as tmp:
            for name, content in files.items():
                Path(tmp, name).write_text(content)
            return subprocess.run([sys.executable, str(RUNNER), tmp],
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def test_all_files_pass_and_count_is_totalled(self):
        result = self.run_files({"test_a.py": PASS, "test_b.py": PASS})
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("test_a.py: ok, 1 tests", result.stdout)
        self.assertIn("test_b.py: ok, 1 tests", result.stdout)
        self.assertIn("Total: 2 tests", result.stdout)

    def test_failure_is_printed_and_other_files_still_run(self):
        result = self.run_files({"test_a.py": FAIL, "test_b.py": PASS})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("distinctive failure", result.stdout)
        self.assertIn("test_b.py: ok, 1 tests", result.stdout)
        self.assertIn("Total: 2 tests", result.stdout)

    def test_file_with_no_tests_fails(self):
        result = self.run_files({"test_empty.py": "# no tests\n"})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("test_empty.py: FAILED, 0 tests", result.stdout)
        self.assertIn("Total: 0 tests", result.stdout)

    def test_no_files_fails(self):
        result = self.run_files({})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("No test files", result.stdout)
        self.assertIn("total: 0 tests", result.stdout)

    def test_killed_file_fails_and_other_files_still_run(self):
        killed = "import os, signal\nos.kill(os.getpid(), signal.SIGTERM)\n"
        result = self.run_files({"test_a.py": killed, "test_b.py": PASS})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("test_a.py: FAILED, 0 tests", result.stdout)
        self.assertIn("test_b.py: ok, 1 tests", result.stdout)
        self.assertIn("Total: 1 tests", result.stdout)


if __name__ == "__main__":
    unittest.main()
