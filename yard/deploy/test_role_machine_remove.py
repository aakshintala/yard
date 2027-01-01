#!/usr/bin/env python3
"""`role-machine.py remove`, against the same pretend machines as `add`."""
import unittest

import test_role_machine as base

ACCOUNT = "yard-role-alpha"


class RemoveTests(unittest.TestCase):
    call = base.RoleMachineTests.call
    add = base.RoleMachineTests.add
    machines = base.RoleMachineTests.machines
    set_up = base.RoleMachineTests.added

    def added(self, platform="linux", roles=("alpha",)):
        """The role is there, signed in, and has a file of its own."""
        self.set_up(platform, roles)
        self.at = base.ROOT.Places(platform, "alpha")
        self.far.put(self.at.home + "/clones/work.txt", "mine")
        for name in (".claude/.credentials.json", ".fiber/credentials/codex"):
            self.far.put(self.at.home + "/" + name, "secret", 0o600)

    def remove(self, *args, roles=("alpha",), confirm=True):
        said = []
        named = [part for role in roles for part in ("--role", role)]
        code = base.COMMAND.main(["remove", "far", *named, *["--confirm"] * confirm, *args],
                                 self.call, said.append)
        return code, "\n".join(said)

    def both(self):
        return self.home.snapshot(), self.far.snapshot()

    def there(self, name):
        return self.far.path(name).exists()

    def assert_setup_gone(self):
        self.assertEqual(self.home.files(), [base.CONFIG, base.BETA])
        self.assertEqual(self.home.loaded, [base.CONFIG, base.BETA])
        for name in (self.at.mapping, self.at.config, self.at.policy, self.at.socket_dir, self.at.plist,
                     self.at.home + "/.claude/.credentials.json", self.at.home + "/.fiber/credentials"):
            self.assertFalse(name and self.there(name), name)
        self.assertFalse({self.at.unit, self.at.label} & self.far.running)

    def test_it_takes_the_setup_away_and_keeps_the_account_and_files(self):
        for platform in ("linux", "darwin"):
            with self.subTest(platform):
                self.added(platform, ("alpha", "beta"))
                beta = self.machines("beta")
                code, said = self.remove()
                self.assertEqual(code, 0, said)
                self.assertEqual(self.machines("beta"), beta)
                self.assertTrue(self.there(base.ROOT.Places(platform, "beta").mapping))
                code, _ = self.remove(roles=("beta",))
                self.assertEqual(code, 0)
                self.assert_setup_gone()
                self.assertEqual(self.far.path(self.at.home + "/clones/work.txt").read_text(), "mine")
                self.assertEqual(self.far.group(ACCOUNT).gr_mem, [])
                self.assertEqual(self.far.held, set())
                self.assertEqual(self.far.signed_out_as, "yard-role-beta")
                self.assertIn("The account %s and its files in %s are kept" % (ACCOUNT, self.at.home), said)
                # Again: nothing is left to do. Adding over the kept files is refused.
                before = self.both()
                self.assertEqual(self.remove()[0], 0)
                self.assertEqual(self.both(), before)
                code, said = self.add()
                self.assertEqual(code, 1)
                self.assertIn("--delete-files", said)
                self.assertEqual(self.both(), before)
                # The files can still be deleted later, and then the role added.
                self.assertEqual(self.remove("--delete-files")[0], 0)
                self.assertFalse(self.there(self.at.home))
                self.assertEqual(self.add()[0], 0)

    def test_delete_files_deletes_the_account_and_its_home(self):
        for platform in ("linux", "darwin"):
            with self.subTest(platform):
                self.added(platform)
                code, said = self.remove("--delete-files")
                self.assertEqual(code, 0, said)
                self.assert_setup_gone()
                for name in (self.at.home, self.at.note):
                    self.assertFalse(self.there(name), name)
                self.assertIsNone(self.far.user(ACCOUNT))
                self.assertIsNone(self.far.group(ACCOUNT))
                self.assertIn("are deleted", said)

    def test_preview_changes_nothing_and_says_what_goes_and_what_stays(self):
        self.added()
        before = self.both()
        code, said = self.remove(confirm=False)
        self.assertEqual(code, 0)
        self.assertIn("keep the account %s" % ACCOUNT, said)
        self.assertIn("Nothing was changed. Add --confirm", said)
        self.assertIn("DELETE the account %s" % ACCOUNT, self.remove("--delete-files", confirm=False)[1])
        self.assertEqual(self.both(), before)

    def test_work_a_thread_or_the_default_there_refuses_and_changes_nothing(self):
        session = {"activation": 7, "subject": "topic:3", "state": "running"}
        for work, names in (
                ({"sessions": [session]}, "A-7 (topic:3, running)"),
                ({"helpers": [41]}, "job 41"),
                ({"threads": ["topic:9"]}, "topic:9"),
                ({"moves": ["topic:5"]}, "topic:5"),
                ({"lost": ["helper-2"]}, "helper-2"),
                ({"default": True}, "yard role host alpha <other>"),
                ({"listed": True}, "far is in the hosts list of role alpha; take it out of `hosts`"),
                ("yardd does not answer", "yard did not say"),
                ('[{"name": "alpha"}]', "yard did not say")):
            with self.subTest(names=names):
                self.added()
                self.home.work = work
                before, ran = self.both(), len(self.far.ran)
                code, said = self.remove("--delete-files")
                self.assertEqual(code, 1)
                self.assertIn("nothing was changed", said)
                self.assertIn(names, said)
                self.assertEqual(self.both(), before)
                self.assertFalse([line for line in self.far.ran[ran:] if "disable" in line])

    def test_remove_accepts_work_answer_after_configuration_warning(self):
        self.added()
        self.home.work = ('role alpha has a configuration warning\n'
                          '[{"name":"alpha","on_host":{"default":false,"listed":false,'
                          '"sessions":[],"helpers":[],"threads":[],"moves":[],"lost":[]}}]')
        code, said = self.remove()
        self.assertEqual(code, 0, said)

    def test_an_account_this_command_did_not_make_is_refused(self):
        self.added()
        self.far.path(self.at.note).unlink()
        before = self.both()
        code, said = self.remove("--delete-files")
        self.assertEqual(code, 1)
        self.assertIn("this command did not make it", said)
        self.assertEqual(self.both(), before)

    def test_a_refused_configuration_or_new_work_puts_the_mapping_back(self):
        for refuse in ("check", "reload", "work"):
            with self.subTest(refuse):
                self.added()
                before, loaded = self.both(), self.home.loaded
                if refuse == "work":
                    self.home.after_reload = {"helpers": [41]}
                else:
                    self.home.refuse = refuse
                code, said = self.remove()
                self.assertEqual(code, 1)
                self.assertIn("job 41" if refuse == "work" else "made to refuse", said)
                self.assertIn("Nothing on far was changed", said)
                self.assertEqual(self.both(), before)
                self.assertEqual(self.home.loaded, loaded)

    def test_a_second_run_finishes_what_any_failed_step_left(self):
        steps = {"linux": ("systemctl disable", "/bin/rm", "gpasswd", "systemctl restart yard-worker",
                           "userdel", "groupdel"),
                 "darwin": ("launchctl bootout system", "/bin/rm", "dseditgroup", "launchctl kickstart",
                            "-delete /Users", "-delete /Groups")}
        for platform, step in ((p, s) for p in steps for s in steps[p]):
            with self.subTest(platform=platform, step=step):
                self.added(platform)
                self.assertEqual(self.far.held, {ACCOUNT})
                self.far.fail = step
                code, said = self.remove("--delete-files")
                self.assertEqual(code, 1, said)
                self.assertIn("Run the same command again", said)
                code, said = self.remove("--delete-files")
                self.assertEqual(code, 0, said)
                self.assert_setup_gone()
                self.assertFalse(self.there(self.at.home))
                self.assertIsNone(self.far.group(ACCOUNT))
                self.assertEqual(self.far.held, set())
                self.assertEqual(self.add()[0], 0)

    def test_a_stopped_worker_is_not_started(self):
        self.added()
        self.far.running.discard("yard-worker")
        code, said = self.remove("--delete-files")
        self.assertEqual(code, 0, said)
        self.assertNotIn("yard-worker", self.far.running)

    def test_nothing_is_cleaned_while_the_account_runs_something_or_stays_signed_in(self):
        self.added()
        self.far.processes = "812\n"
        code, said = self.remove("--delete-files")
        self.assertEqual(code, 1)
        self.assertIn("processes 812", said)
        self.assertTrue(self.there(self.at.home + "/.claude/.credentials.json"))
        self.far.processes = ""
        self.far.signed_in = {"claude", "pi"}
        run = self.far.run
        # A sign-in kept where the command does not look.
        self.far.run = lambda argv, **how: (0, "") if argv[0] == "/bin/rm" else run(argv, **how)
        code, said = self.remove("--delete-files")
        self.assertEqual(code, 1)
        self.assertIn("still signed in as %s on far: claude" % ACCOUNT, said)
        self.assertTrue(self.there(self.at.mapping))

    def test_only_the_machines_table_leaves_the_file(self):
        text = ('[roles.alpha]\nmodel = [\n  "x",\n]\n\n[roles.alpha.machines."far.one"] # old\n'
                '# why it is here\nuid = 1\n\n[roles.alpha.machines.other]\nuid = 2\n')
        self.assertEqual(
            base.COMMAND.without_mapping(text, "alpha", "far.one", False),
            '[roles.alpha]\nmodel = [\n  "x",\n]\n# why it is here\n\n[roles.alpha.machines.other]\nuid = 2\n')
        inline = '[roles.alpha]\nmachines = { far = { uid = 1 } }\n'
        with self.assertRaisesRegex(base.COMMAND.Stop, "by hand"):
            base.COMMAND.without_mapping(inline, "alpha", "far", False)


if __name__ == "__main__":
    unittest.main()
