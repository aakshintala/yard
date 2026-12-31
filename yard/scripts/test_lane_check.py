#!/usr/bin/env python3
"""Exercise the tracked lane check as a caller, without running real builds."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("lane-check.sh")


class LaneCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for directory in ("yard/scripts", "yard/console", "app", "bin"):
            (self.root / directory).mkdir(parents=True, exist_ok=True)
        shutil.copy(SCRIPT, self.root / "yard/scripts/lane-check.sh")
        for name in ("repo-checks.sh", "quarantine-check.sh"):
            (self.root / "yard/scripts" / name).write_text(
                '#!/bin/sh\necho "ran ' + name + '"\n'
                + ('exit 1\n' if name == 'repo-checks.sh' else 'exit 0\n')
            )
        (self.root / "yard/console/check.sh").write_text('#!/bin/sh\necho ran-console\n')
        (self.root / "bin/cargo").write_text('#!/bin/sh\necho "ran cargo $*"\n')
        (self.root / "bin/cargo").chmod(0o755)
        self.env = dict(os.environ, PATH=str(self.root / "bin") + os.pathsep + os.environ["PATH"], LOCAL_CHECK_OS="Linux")
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "Test")
        self.git("add", ".")
        self.git("commit", "-qm", "base")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True, text=True).stdout

    def run_check(self, *paths, os_name="Linux"):
        return subprocess.run(["bash", "yard/scripts/lane-check.sh", "--dry-run", *paths], cwd=self.root,
                              env=dict(self.env, LOCAL_CHECK_OS=os_name), capture_output=True, text=True, check=True).stdout

    def test_selection(self):
        cases = [
            ("yard/docs/spec.md", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt"}),
            ("app/src/a.rs", "Darwin", {"repo-checks", "quarantine", "app-fmt", "app-clippy", "app-ios", "app-tests", "fmt", "clippy"}),
            ("app/src/a.rs", "Linux", {"repo-checks", "quarantine", "app-fmt", "app-clippy", "fmt", "clippy"}),
            ("yard/console/fixtures/a.json", "Linux", {"repo-checks", "quarantine", "app-fmt", "app-clippy", "fmt", "console"}),
            ("yard/docs/design/console-api.md", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "console"}),
            ("yard/docs/design/console-api/read-board.md", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "console"}),
            ("yard/docs/design/app.md", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "console"}),
            ("yard/docs/design/app/toolkit.md", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "console"}),
            ("yard/eval/a.py", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "eval"}),
            ("yard/deploy/a.py", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "deploy"}),
            ("yard/deploy/setup/a.py", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "deploy-setup"}),
            ("yard/deploy/a.py", "Darwin", {"repo-checks", "quarantine", "app-fmt", "fmt"}),
            ("yard/deploy/setup/a.py", "Darwin", {"repo-checks", "quarantine", "app-fmt", "fmt"}),
            ("yard/src/store/migrations/1.sql", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "clippy"}),
            ("yard/Cargo.lock", "Linux", {"repo-checks", "quarantine", "app-fmt", "fmt", "clippy"}),
        ]
        for path, os_name, expected in cases:
            with self.subTest(path=path):
                output = self.run_check(path, os_name=os_name)
                parts = {line.split()[3].rstrip(":") for line in output.splitlines() if line.startswith("local-check: would run ")}
                self.assertEqual(parts, expected, output)
        (self.root / "yard/target.rs").write_text('#[cfg(target_os = "macos")]\n')
        self.assertIn("would run clippy-macos:", self.run_check("yard/target.rs"))

    def test_deletion_and_old_target_os_select_lints(self):
        source = self.root / "yard/target.rs"
        source.write_text('#[cfg(target_os = "macos")]\n')
        (self.root / "yard/notes.txt").write_text("notes")
        self.git("add", ".")
        self.git("commit", "-qm", "source")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        source.unlink()
        (self.root / "yard/notes.txt").unlink()
        output = subprocess.run(["bash", "yard/scripts/lane-check.sh", "--dry-run"], cwd=self.root,
                                env=self.env, capture_output=True, text=True, check=True).stdout
        self.assertIn("would run clippy:", output)
        self.assertIn("would run clippy-macos:", output)

    def test_non_rust_deletion_selects_clippy(self):
        notes = self.root / "yard/notes.txt"
        notes.write_text("notes")
        self.git("add", ".")
        self.git("commit", "-qm", "notes")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        notes.unlink()
        self.assertIn("would run clippy:", self.run_check())

    def test_large_old_target_os_selects_macos_clippy(self):
        source = self.root / "yard/target.rs"
        source.write_text('#[cfg(target_os = "macos")]\n' + "// padding\n" * 200000)
        self.git("add", ".")
        self.git("commit", "-qm", "source")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        source.write_text("// removed the condition\n")
        self.assertIn("would run clippy-macos:", self.run_check("yard/target.rs"))

    def test_empty_arrays_on_clean_tree_and_darwin(self):
        env = dict(self.env, LOCAL_CHECK_OS="Darwin")
        env.pop("CARGO_TARGET_DIR", None)
        clean = subprocess.run(["bash", "yard/scripts/lane-check.sh", "--dry-run"], cwd=self.root,
                               env=env, capture_output=True, text=True)
        self.assertEqual(clean.returncode, 0, clean.stderr)
        (self.root / "yard/scripts/quarantine-skips.sh").write_text("#!/bin/sh\nexit 0\n")
        app = subprocess.run(["bash", "yard/scripts/lane-check.sh", "app/src/a.rs"], cwd=self.root,
                             env=env, capture_output=True, text=True)
        # The fake repo check fails deliberately; every app part must still run.
        self.assertEqual(app.returncode, 1, app.stderr)
        self.assertIn("local-check: app-clippy ok ", app.stdout)
        self.assertIn("local-check: app-ios ok ", app.stdout)
        self.assertIn("local-check: app-tests ok ", app.stdout)
        self.assertIn("ran cargo test --locked --no-fail-fast --", app.stdout)
        self.assertNotIn("unbound variable", app.stderr)

    def test_failure_continues_when_executed_from_main_contents(self):
        command = 's="$(git show origin/main:yard/scripts/lane-check.sh)" && bash -c "$s" lane-check'
        result = subprocess.run(["bash", "-c", command], cwd=self.root, env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("local-check: repo-checks failed ", result.stdout)
        self.assertIn("local-check: quarantine ok ", result.stdout)
        self.assertIn("local-check: fmt ok ", result.stdout)
        self.assertIn("local-check: total failed ", result.stdout)
        self.git("update-ref", "-d", "refs/remotes/origin/main")
        missing = subprocess.run(["bash", "-c", command], cwd=self.root, env=self.env, capture_output=True, text=True)
        self.assertNotEqual(missing.returncode, 0)
        self.assertNotIn("local-check: total ok", missing.stdout)


if __name__ == "__main__":
    unittest.main()
