"""Hermetic tests of copy-role-conversations.py.

Two temporary homes stand for yardd's account and the roles'. The change of
user is recorded, not made, so no root, account or real home is touched.
"""

import contextlib
import importlib.util
import io
import os
from pathlib import Path
import shutil
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

HERE = Path(__file__).parent
SPEC = importlib.util.spec_from_file_location("copy_role", HERE / "copy-role-conversations.py")
copy_role = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(copy_role)

FILES = {"s1.jsonl": "one\n", "s1/subagents/a.jsonl": "sub\n", "memory/MEMORY.md": "- fact\n"}


class CopyTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(os.path.realpath(temp.name))
        self.users = {}
        # The process's own uid stands for the role's: it owns the homes.
        for name, uid in (("yard", os.getuid() + 1), ("yard-role-alpha", os.getuid()),
                          ("yard-role-beta", os.getuid())):
            home = self.temp / name
            home.mkdir(mode=0o700)
            self.users[name] = SimpleNamespace(pw_name=name, pw_uid=uid, pw_gid=7,
                                               pw_dir=str(home))
        self.roles = self.temp / "etc/.activations"
        for role in ("alpha", "beta"):
            (self.roles / role).mkdir(parents=True)
            for name, text in FILES.items():
                path = self.saved(role) / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(f"{role} {text}")
                path.chmod(0o644)
        self.became = self.temp / "became"

    def saved(self, role):
        name = copy_role.project_name(self.roles / role)
        return self.temp / "yard/.claude/projects" / name

    def new(self, role):
        return self.temp / f"work.new/{role}"

    def copies(self, role):
        name = copy_role.project_name(self.new(role))
        return self.temp / f"yard-role-{role}/.claude/projects" / name

    def run_copy(self, role, old=None, euid=0, options=()):
        """The exit code and everything printed, the children's lines too."""
        def become(user):
            with open(self.became, "a") as file:
                file.write(user.pw_name + "\n")
            os.umask(0o077)

        with (tempfile.TemporaryFile("w+") as out,
              mock.patch.object(copy_role, "become", become),
              mock.patch.object(copy_role.os, "geteuid", lambda: euid),
              mock.patch.object(copy_role.pwd, "getpwnam", self.users.__getitem__),
              contextlib.redirect_stdout(out), contextlib.redirect_stderr(out)):
            code = copy_role.main(
                [role, str(old or self.roles / role), str(self.new(role)), *options])
            out.flush()
            out.seek(0)
            return code, out.read()

    def tree(self, root):
        return {str(p.relative_to(root)): (p.lstat().st_mode, p.lstat().st_mtime_ns,
                                           p.read_text() if p.is_file() else None)
                for p in root.rglob("*")}

    def test_only_the_named_roles_files_are_copied_and_a_second_run_changes_nothing(self):
        originals = self.tree(self.temp / "yard")
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 0, text)
        self.assertIn(f"alpha: {self.saved('alpha')} -> {self.copies('alpha')}\n", text)
        for name, held in FILES.items():
            self.assertEqual((self.copies("alpha") / name).read_text(), f"alpha {held}")
            self.assertIn(f"copied: {name!r}\n", text)
        self.assertIn("3 files copied (1 conversations, 1 memory files), 0 already there", text)
        projects = self.copies("alpha").parent
        self.assertEqual(os.listdir(projects), [self.copies("alpha").name])
        self.assertEqual(os.listdir(self.temp / "yard-role-beta"), [])
        self.assertEqual(self.tree(self.temp / "yard"), originals)
        # Private, and made by the role's own user.
        for path in [projects.parent, projects, self.copies("alpha"), *projects.rglob("*")]:
            mode = stat.S_IMODE(path.stat().st_mode)
            self.assertEqual(mode, 0o700 if path.is_dir() else 0o600, path)
        self.assertEqual(sorted(self.became.read_text().split()), ["yard", "yard-role-alpha"])

        copies = self.tree(self.temp / "yard-role-alpha")
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 0, text)
        self.assertNotIn("copied: ", text)
        self.assertIn("0 files copied (0 conversations, 0 memory files), 3 already there", text)
        self.assertEqual(self.tree(self.temp / "yard-role-alpha"), copies)

        # The other role's copy is its own.
        self.assertEqual(self.run_copy("beta")[0], 0)
        self.assertEqual((self.copies("beta") / "s1.jsonl").read_text(), "beta one\n")
        self.assertEqual(self.tree(self.temp / "yard-role-alpha"), copies)

    def test_a_later_run_adds_what_is_new_and_names_a_copy_that_differs(self):
        self.run_copy("alpha")
        (self.saved("alpha") / "s1.jsonl").write_text("alpha one\nmore\n")
        (self.saved("alpha") / "s2.jsonl").write_text("two\n")
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 0, text)
        self.assertIn("kept, differs from the original: 's1.jsonl'\n", text)
        self.assertIn("copied: 's2.jsonl'\n", text)
        self.assertEqual((self.copies("alpha") / "s1.jsonl").read_text(), "alpha one\n")
        self.assertEqual((self.copies("alpha") / "s2.jsonl").read_text(), "two\n")

    def test_a_link_to_another_roles_files_is_not_followed(self):
        (self.saved("alpha") / "s3.jsonl").symlink_to(self.saved("beta") / "s1.jsonl")
        (self.saved("alpha") / "theirs").symlink_to(self.saved("beta"))
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 0, text)
        self.assertIn("skipped, not a regular file: 's3.jsonl'\n", text)
        self.assertIn("skipped, not a regular file: 'theirs'\n", text)
        self.assertEqual(sorted(os.listdir(self.copies("alpha"))), ["memory", "s1", "s1.jsonl"])

    def test_a_project_folder_that_is_a_link_is_not_followed(self):
        shutil.rmtree(self.saved("alpha"))
        self.saved("alpha").symlink_to(self.saved("beta"))
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 1, text)
        self.assertIn("is a link", text)
        self.assertEqual(os.listdir(self.temp / "yard-role-alpha"), [])
        # The reader refuses it too, for a link made after the check.
        stream = io.BytesIO()
        with self.assertRaises(OSError):
            copy_role.read(self.saved("alpha"), stream)
        self.assertEqual(stream.getvalue(), b"")

    def test_a_saved_file_named_as_the_temporary_one_is_copied_and_never_replaced(self):
        (self.saved("alpha") / copy_role.TEMP).write_text("theirs\n")
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 0, text)
        kept = self.copies("alpha") / copy_role.TEMP
        self.assertEqual(kept.read_text(), "theirs\n")
        kept.write_text("already here\n")
        (self.saved("alpha") / copy_role.TEMP).unlink()
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 0, text)
        self.assertEqual(kept.read_text(), "already here\n")

    def test_the_originals_are_read_from_yardds_claude_config(self):
        config = self.temp / "cc"
        (self.temp / "yard/.claude").rename(config)
        code, text = self.run_copy("alpha", options=("--claude-config", str(config)))
        self.assertEqual(code, 0, text)
        self.assertEqual((self.copies("alpha") / "s1.jsonl").read_text(), "alpha one\n")
        code, text = self.run_copy("alpha", options=("--claude-config", "cc"))
        self.assertEqual(code, 1, text)
        self.assertIn("cc is not an absolute path", text)

    def test_a_failed_write_is_reported(self):
        (self.temp / "yard-role-alpha/.claude").write_text("in the way")
        code, text = self.run_copy("alpha")
        self.assertEqual(code, 1)
        self.assertIn("as yard-role-alpha: ", text)
        self.assertIn("the copy is not complete", text)

    def test_what_it_refuses_copies_nothing(self):
        def refused(why, *arguments, **named):
            code, text = self.run_copy(*arguments, **named)
            self.assertEqual(code, 1, text)
            self.assertIn(why, text)

        refused("run as root", "alpha", euid=1)
        refused("is not alpha's folder", "alpha", old=self.roles / "beta")
        refused("no user yard-role-gamma", "gamma")
        (self.roles / "al-pha").mkdir()
        (self.roles / "al_pha").mkdir()
        refused("share one project folder", "al-pha")
        home = self.temp / "yard-role-alpha"
        home.chmod(0o750)
        refused("mode 0700", "alpha")
        home.chmod(0o700)
        for path in sorted(self.saved("alpha").rglob("*"), reverse=True):
            path.rmdir() if path.is_dir() else path.unlink()
        self.saved("alpha").rmdir()
        refused("has nothing saved", "alpha")
        self.assertEqual(os.listdir(home), [])

    def test_becoming_a_user_drops_its_groups_first_and_its_uid_last(self):
        calls = mock.Mock()
        with mock.patch.multiple(copy_role.os, initgroups=calls.initgroups, setgid=calls.setgid,
                                 setuid=calls.setuid, umask=calls.umask):
            copy_role.become(SimpleNamespace(pw_name="yard-role-alpha", pw_uid=5, pw_gid=7))
        self.assertEqual(calls.mock_calls, [
            mock.call.initgroups("yard-role-alpha", 7), mock.call.setgid(7),
            mock.call.setuid(5), mock.call.umask(0o077)])


if __name__ == "__main__":
    unittest.main()
