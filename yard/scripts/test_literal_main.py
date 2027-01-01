#!/usr/bin/env python3
"""The lane's source check must reject the current checkout's bad branch."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent


class LiteralMainCheck(unittest.TestCase):
    def test_check_scans_the_checked_out_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scripts = root / "yard/scripts"
            scripts.mkdir(parents=True)
            for name in ("repo-checks.sh", "literal-main.py", "ticket-history.py"):
                shutil.copyfile(SCRIPTS / name, scripts / name)
            design = root / "yard/docs/design"
            design.mkdir(parents=True)
            shutil.copyfile(SCRIPTS.parent / "docs/design/ticket-state.md", design / "ticket-state.md")
            (scripts / "hermetic.sh").write_text("#!/bin/sh\nexit 0\n")
            (root / "yard/values/src").mkdir(parents=True)
            (root / "yard/store/src").mkdir(parents=True)
            source = root / "yard/src/conductor/drive/steps.rs"
            source.parent.mkdir(parents=True)
            source.write_text('let branch = "main";\n')

            def check():
                return subprocess.run(
                    ["sh", "yard/scripts/repo-checks.sh", "hermetic"],
                    cwd=root, text=True, capture_output=True, check=False,
                )

            bad = check()
            self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
            self.assertIn("yard/src/conductor/drive/steps.rs:1:", bad.stdout)
            self.assertIn("scan:hermetic", bad.stdout)
            source.write_text('let branch = start.payload["base_branch"];\n')
            good = check()
            self.assertEqual(good.returncode, 0, good.stdout + good.stderr)

    def test_existing_exceptions_and_test_code_are_not_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "yard/src"
            (root / "yard/values/src").mkdir(parents=True)
            store = root / "yard/store/src/store"
            store.mkdir(parents=True)
            (store / "tickets.rs").write_text('const HOLD_MAIN: &str = "main";\n')
            activity = src / "service/console/activity.rs"
            activity.parent.mkdir(parents=True)
            activity.write_text('(HOLD_PASSED, "main", false)\n#[cfg(test)]\nmod tests {\n"main"\n}\n')
            ignored = src / "testing/example.rs"
            ignored.parent.mkdir()
            ignored.write_text('"main"\n')
            result = subprocess.run(
                ["python3", "-B", str(SCRIPTS / "literal-main.py")],
                cwd=root, text=True, capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_dependency_source_is_scanned_by_its_real_path(self):
        for member in ("values", "store"):
            with self.subTest(member=member), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "yard/src").mkdir(parents=True)
                for folder in ("values", "store"):
                    (root / f"yard/{folder}/src").mkdir(parents=True)
                source = root / f"yard/{member}/src/git.rs"
                source.write_text('let branch = "main";\n')
                result = subprocess.run(
                    ["python3", "-B", str(SCRIPTS / "literal-main.py")],
                    cwd=root, text=True, capture_output=True, check=False,
                )
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(f"yard/{member}/src/git.rs:1: let branch", result.stdout)


    def test_a_missing_scanned_folder_is_an_error(self):
        for missing in ("yard/src", "yard/values/src", "yard/store/src"):
            with self.subTest(missing=missing), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for folder in ("yard/src", "yard/values/src", "yard/store/src"):
                    if folder != missing:
                        (root / folder).mkdir(parents=True)
                result = subprocess.run(
                    ["python3", "-B", str(SCRIPTS / "literal-main.py")],
                    cwd=root, text=True, capture_output=True, check=False,
                )
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(f"no source directory: {missing}", result.stderr)


if __name__ == "__main__":
    unittest.main()
