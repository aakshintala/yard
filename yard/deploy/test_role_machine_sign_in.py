#!/usr/bin/env python3
"""`role-machine.py sign-in`, against the same pretend machines as `add`.
Every token here is made up."""
import datetime
import getpass
import os
import unittest
import warnings
from unittest import mock

import test_role_machine as base

FIRST, SECOND = "made-up-token-one", "made-up-token-two"
OWN = "OTHER=kept\nCLAUDE_CODE_OAUTH_TOKEN=its-own\n"


class SignInTests(unittest.TestCase):
    add = base.RoleMachineTests.add
    check = base.RoleMachineTests.check
    added = base.RoleMachineTests.added

    def setUp(self):
        self.answers = []

    def call(self, there, call):
        answer = base.RoleMachineTests.call(self, there, call)
        self.answers.append(repr(answer))
        return answer

    def sign_in(self, token, host="far"):
        said = []
        with mock.patch.object(getpass, "getpass", lambda prompt: token):
            code = base.COMMAND.main(["sign-in", host], self.call, said.append)
        return code, "\n".join(said)

    def file(self, role):
        return self.far.path(base.ROOT.Places(self.far.platform, role).home + "/.config/yard/harness.env")

    def shared(self):
        return self.far.path(base.ROOT.Places(self.far.platform).sign_in)

    def assert_has(self, path, text):
        self.assertEqual(path.read_text(), text)
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    def assert_untold(self, *said):
        """No token was said, answered, logged, or given to a program as an
        argument, and yardd's machine holds none."""
        kept = b"".join(data or b"" for data in self.home.snapshot()[0].values()).decode()
        seen = "\n".join([*said, *self.answers, *self.far.ran, *self.home.ran, kept])
        for token in (FIRST, SECOND):
            self.assertNotIn(token, seen)

    def test_every_role_there_gets_the_token_and_so_does_a_later_one_and_a_new_token(self):
        for platform in ("linux", "darwin"):
            with self.subTest(platform):
                self.added(platform)
                self.far.put(str(self.file("alpha"))[len(str(self.far.root)):], OWN, 0o644)
                code, one = self.sign_in(FIRST)
                self.assertEqual(code, 0, one)
                lines = "CLAUDE_CODE_OAUTH_TOKEN=%s\nYARD_CLAUDE_SIGN_IN_MADE=2027-01-01\n" % FIRST
                self.assert_has(self.shared(), lines)
                self.assert_has(self.file("alpha"), "OTHER=kept\n" + lines)
                self.assertEqual(self.far.wrote_as, "yard-role-alpha")
                self.assertEqual([p.name for p in self.file("alpha").parent.iterdir()], ["harness.env"])

                # The added role is signed in by the token alone.
                self.far.signed_in = set()
                code, two = self.add(roles=("beta",))
                self.assertEqual(code, 0, two)
                self.assertIn("claude: signed in", two)
                self.assert_has(self.file("beta"), lines)

                self.far.day = datetime.date(2027, 11, 30)
                running = set(self.far.running)
                restarts = len([line for line in self.far.ran if "restart" in line or "kickstart" in line])
                code, three = self.sign_in(SECOND)
                self.assertEqual(code, 0, three)
                lines = lines.replace("2027-01-01", "2027-11-30").replace(FIRST, SECOND)
                self.assert_has(self.shared(), lines)
                self.assert_has(self.file("alpha"), "OTHER=kept\n" + lines)
                self.assert_has(self.file("beta"), lines)
                # No runner is stopped for it.
                self.assertEqual(len([line for line in self.far.ran if "restart" in line or "kickstart" in line]),
                                 restarts)
                self.assertEqual(self.far.running, running)
                _, told = self.check()
                self.assert_untold(one, two, three, *told)

    def test_nothing_changes_until_it_is_run_or_when_it_is_refused(self):
        self.added()
        self.far.put(str(self.file("alpha"))[len(str(self.far.root)):], OWN, 0o600)
        self.assertEqual(self.add()[0], 0)
        self.assertIn("ok   machine Claude sign-in of far: none is shared; each role there has its own",
                      self.check()[1])

        def shown(prompt):
            warnings.warn("the terminal shows it", getpass.GetPassWarning)
            return FIRST
        before = self.far.snapshot()
        for token, host, why in (("two words", "far", "not a token"), ("", "far", "not a token"),
                                 (FIRST, "main", "yardd's own machine"), (FIRST, "nowhere", "no host")):
            code, said = self.sign_in(token, host)
            self.assertEqual(code, 1)
            self.assertIn(why, said)
            self.assertNotIn("two words", said)
        said = []
        with mock.patch.object(getpass, "getpass", shown):
            self.assertEqual(base.COMMAND.main(["sign-in", "far"], self.call, said.append), 1)
        self.assertEqual(self.far.snapshot(), before)
        self.assert_untold(*said)

    def test_a_role_that_cannot_take_it_is_named_and_the_others_get_it(self):
        self.added(roles=("alpha", "beta"))
        os.makedirs(self.file("alpha"))
        code, said = self.sign_in(FIRST)
        self.assertEqual(code, 1)
        self.assertRegex(said, r"- alpha: .*harness\.env is a folder")
        self.assertIn(FIRST, self.file("beta").read_text())
        self.assert_untold(said)

    def test_check_says_how_old_it_is(self):
        self.added()
        self.sign_in(FIRST)
        for day, code, line in (
                (datetime.date(2027, 12, 1), 0, "ok   machine Claude sign-in of far: made 2027-01-01, 334 days ago"),
                (datetime.date(2027, 12, 2), 0, "ok   machine Claude sign-in of far: made 2027-01-01, 335 days ago; "
                 "30 days left, replace it: python3 deploy/role-machine.py sign-in far"),
                (datetime.date(2028, 1, 1), 1, "FAIL machine Claude sign-in of far: made 2027-01-01, 365 days ago; "
                 "its year is over. Fix: python3 deploy/role-machine.py sign-in far")):
            self.far.day = day
            got, said = self.check()
            self.assertIn(line, said)
            self.assertEqual(got, code)

    def test_a_shared_file_that_names_no_day_is_reported_and_replaced(self):
        self.added()
        for broken in ("CLAUDE_CODE_OAUTH_TOKEN=old\n",
                       "CLAUDE_CODE_OAUTH_TOKEN=old\nYARD_CLAUDE_SIGN_IN_MADE=2027-02-30\n"):
            with self.subTest(broken):
                self.far.put(str(self.shared())[len(str(self.far.root)):], broken, 0o600)
                got, told = self.check()
                self.assertEqual(got, 1)
                self.assertIn("FAIL machine Claude sign-in of far: the shared sign-in names no day. "
                              "Fix: python3 deploy/role-machine.py sign-in far", told)
                code, said = self.sign_in(FIRST)
                self.assertEqual(code, 0, said)
                self.assertIn(FIRST, self.shared().read_text())
                self.assertIn(FIRST, self.file("alpha").read_text())

    def test_remove_deletes_the_roles_copy_and_leaves_the_others(self):
        self.added(roles=("alpha", "beta"))
        self.sign_in(FIRST)
        said = []
        code = base.COMMAND.main(["remove", "far", "--role", "alpha", "--confirm"], self.call, said.append)
        self.assertEqual(code, 0, said)
        self.assertFalse(self.file("alpha").exists())
        self.assertIn(FIRST, self.file("beta").read_text())
        self.assertTrue(self.shared().exists())


if __name__ == "__main__":
    unittest.main()
