"""Account-boundary checks with OS accounts/privileged calls replaced, never
changing the test machine's users, credentials or service manager."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location("provision", Path(__file__).with_name("provision-role.py"))
p = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(p)


class ProvisionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.home.chmod(0o700)
        for name in ("jobs", "tmp", "session", "clones", "worktrees"):
            (self.home / name).mkdir(mode=0o700)
        self.account = SimpleNamespace(pw_name="yard-role-alpha", pw_uid=os.getuid(),
                                       pw_gid=os.getgid(), pw_dir=str(self.home),
                                       pw_shell="/usr/sbin/nologin")
        # A non-root uid is required even when tests run as root.
        self.account.pw_uid = os.getuid() or 901
        self.mapping = dict(role="alpha", account=self.account.pw_name, uid=self.account.pw_uid,
                            gid=self.account.pw_gid, home=str(self.home),
                            protected=[str(self.home)])

    def check(self, platform, groups=None, probe_result=0, sudo=None):
        actual_lstat = Path.lstat
        def role_stat(path):
            info = actual_lstat(path)
            return SimpleNamespace(st_mode=info.st_mode, st_uid=self.account.pw_uid)
        def output(*args):
            if args[0] == "getent":
                return "yard-role-alpha:!:1:0:99999:7:::\n"
            return args[-1] + (": *\n" if args[-1] == "Password" else ": 1\n")
        def child_result(args, **kwargs):
            if args[0] == "sudo":
                return SimpleNamespace(returncode=sudo[0], stdout=sudo[1], stderr=sudo[2])
            return SimpleNamespace(returncode=probe_result)
        with mock.patch.object(p.sys, "platform", platform), \
             mock.patch.object(p.pwd, "getpwnam", return_value=self.account), \
             mock.patch.object(p.grp, "getgrgid", return_value=SimpleNamespace(gr_name=self.account.pw_name)), \
             mock.patch.object(p.os, "getgrouplist", return_value=groups or [self.account.pw_gid]), \
             mock.patch.object(Path, "lstat", role_stat), \
             mock.patch.object(p, "run", side_effect=output), \
             mock.patch.object(p.shutil, "which", return_value="sudo" if sudo is not None else None), \
             mock.patch.object(p.subprocess, "run", side_effect=child_result) as child:
            result = p.check_account(self.mapping)
            # The actual read helper starts in an isolated interpreter with
            # only the role's HOME/PATH, not the administrator's login/agent.
            args, kwargs = child.call_args
            self.assertEqual(args[0][1:3], ["-I", "-c"])
            self.assertEqual(kwargs["env"], {"HOME": str(self.home), "PATH": "/usr/bin:/bin"})
            self.assertIn("preexec_fn", kwargs)
            return result

    def test_linux_and_mac_check_private_account_and_clean_read_probe(self):
        for platform in ("linux", "darwin"):
            with self.subTest(platform=platform):
                self.assertEqual(self.check(platform), self.account)

    def test_linux_and_mac_refuse_sudo_permissions_and_unverified_denial(self):
        for platform in ("linux", "darwin"):
            for result in ((0, b"User may run (ALL) ALL", b""),
                           (1, b"", b"sudo: policy plugin failed"),
                           (2, b"", b""), (-1, b"", b"")):
                with self.subTest(platform=platform, result=result):
                    with self.assertRaisesRegex(ValueError, "sudo permissions or sudo denial"):
                        self.check(platform, sudo=result)
            for denial in (b"User is not allowed to run sudo on this machine.",
                           b"User may not run sudo on this machine."):
                with self.subTest(platform=platform, denial=denial):
                    self.assertEqual(self.check(platform, sudo=(1, b"", denial)), self.account)
            # sudo-rs prints the denial and exits 0 for a user with no rights.
            with self.subTest(platform=platform, sudo_rs=True):
                denial = b"User yard-role-alpha is not allowed to run sudo on host.\n"
                self.assertEqual(self.check(platform, sudo=(0, denial, b"")), self.account)
                for result in ((0, b"User yard-role-alpha may run the following commands on host:\n    (ALL) ALL\n", b""),
                               (0, b"User yard-role-alpha may run the following commands on host:\n"
                                   b"    (root) /usr/bin/echo not allowed to run sudo\n", b""),
                               (0, b"", b""), (2, denial, b"")):
                    with self.subTest(result=result):
                        with self.assertRaisesRegex(ValueError, "sudo permissions or sudo denial"):
                            self.check(platform, sudo=result)

    def test_linux_and_mac_refuse_inherited_groups_or_readable_owner_files(self):
        for platform in ("linux", "darwin"):
            with self.subTest(platform=platform):
                with self.assertRaisesRegex(ValueError, "only to its own group"):
                    self.check(platform, groups=[self.account.pw_gid, self.account.pw_gid + 1])
                for result in (1, 2):  # readable secret and failed/missing probe
                    with self.assertRaisesRegex(ValueError, "protected read probe"):
                        self.check(platform, probe_result=result)

    def test_linux_and_mac_refuse_shared_home_or_session_directory(self):
        for platform in ("linux", "darwin"):
            for path in (self.home, self.home / "session"):
                path.chmod(0o750)
                with self.assertRaisesRegex(ValueError, "private"):
                    self.check(platform)
                path.chmod(0o700)

    def test_installer_never_adopts_an_existing_account(self):
        with mock.patch.object(p.pwd, "getpwnam", return_value=self.account), \
             mock.patch.object(p, "run") as run:
            for platform in ("linux", "darwin"):
                with self.assertRaisesRegex(ValueError, "already exists"):
                    p.create_account(self.account.pw_name, self.home, platform)
            run.assert_not_called()

    def test_linux_creates_a_locked_nonlogin_account_without_copying_home(self):
        with mock.patch.object(p.pwd, "getpwnam", side_effect=[KeyError(), self.account]), \
             mock.patch.object(p.grp, "getgrnam", side_effect=KeyError()), \
             mock.patch.object(p, "run") as run:
            p.create_account(self.account.pw_name, self.home, "linux")
            self.assertEqual(run.call_args.args, ("useradd", "--system", "--user-group", "--no-create-home",
                             "--home-dir", str(self.home), "--shell", "/usr/sbin/nologin", self.account.pw_name))

    def test_mac_creates_hidden_nonlogin_account_in_private_group_not_staff(self):
        with mock.patch.object(p.pwd, "getpwnam", side_effect=[KeyError(), self.account]), \
             mock.patch.object(p.grp, "getgrnam", side_effect=KeyError()), \
             mock.patch.object(p, "run", return_value="existing 450\n") as run:
            p.create_account(self.account.pw_name, self.home, "darwin")
            calls = [call.args for call in run.call_args_list]
            user = "/Users/" + self.account.pw_name
            for key, value in (("UniqueID", "451"), ("PrimaryGroupID", "451"), ("Password", "*"),
                               ("IsHidden", "1"), ("UserShell", "/usr/bin/false")):
                self.assertIn(("dscl", ".", "-create", user, key, value), calls)
            self.assertFalse(any("staff" in call or "admin" in call for call in calls))

    def test_policy_bundle_is_content_addressed_readonly_and_never_overwritten(self):
        root = self.home / "policy"
        root.mkdir()
        settings, system = self.home / "settings", self.home / "system"
        settings.write_bytes(b"{}")
        system.write_bytes(b"charter")
        mapping = dict(policy=str(root))
        # Privileged ownership is recorded; actual files stay in scratch.
        with mock.patch.object(p, "protected"), mock.patch.object(p.os, "chown"), mock.patch.object(p.os, "fchown"):
            key = p.install_policy(mapping, settings, system)
            self.assertEqual(key, "c411e8024178806693adfbb904083d854ee6fdff1bd412919f6a6b24527781ab")
            bundle = root / key
            self.assertEqual((bundle / "system.md").stat().st_mode & 0o777, 0o444)
            self.assertEqual(p.install_policy(mapping, settings, system), key)
            (bundle / "system.md").chmod(0o644)
            (bundle / "system.md").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "differs from its digest"):
                p.install_policy(mapping, settings, system)

    def test_real_read_probe_rejects_readable_and_missing_evidence(self):
        secret = self.home / "owner-secret"
        secret.write_bytes(b"private")
        real_run = subprocess.run
        def as_current_user(*args, **kwargs):
            # Exercise the real child read logic without needing root or
            # modifying the host's groups. Check the demotion plan separately.
            become = kwargs.pop("preexec_fn")
            with mock.patch.object(p.os, "setgroups") as groups, \
                 mock.patch.object(p.os, "setgid") as gid, \
                 mock.patch.object(p.os, "setuid") as uid:
                become()
                groups.assert_called_once_with([self.account.pw_gid])
                gid.assert_called_once_with(self.account.pw_gid)
                uid.assert_called_once_with(self.account.pw_uid)
            return real_run(*args, **kwargs)
        with mock.patch.object(p.subprocess, "run", side_effect=as_current_user):
            for path in (secret, self.home / "absent", self.home):
                with self.assertRaisesRegex(ValueError, "protected read probe"):
                    p.probe(self.account, [path])
            secret.chmod(0)
            if os.geteuid() != 0:
                p.probe(self.account, [secret])  # Actual permission-denied read.
            else:
                with self.assertRaisesRegex(ValueError, "protected read probe"):
                    p.probe(self.account, [secret])  # Root still reads it.
            secret.chmod(0o600)

    def test_provisioned_mapping_is_readable_by_service_but_not_writable(self):
        real_path = Path
        for platform in ("linux", "darwin"):
            with self.subTest(platform=platform), tempfile.TemporaryDirectory() as temp:
                root = real_path(temp).resolve()
                def path(value):
                    value = str(value)
                    if value == p.__file__ or value.startswith((str(self.home), str(root))):
                        return real_path(value)
                    if value.startswith(("/var/lib", "/etc/yard", "/etc/systemd", "/run", "/Library/")):
                        return root / value.lstrip("/")
                    return real_path(value)
                for directory in ("/var/lib", "/etc/yard", "/run", "/etc/systemd/system",
                                  "/Library/Yard", "/Library/Yard/config", "/Library/Yard/run",
                                  "/Library/LaunchDaemons"):
                    (root / directory.lstrip("/")).mkdir(parents=True, exist_ok=True)
                service = SimpleNamespace(pw_uid=902, pw_gid=903, pw_name="service")
                args = SimpleNamespace(role="alpha", service_user="service", owner_home=[],
                                       store=str(self.home), key=[], worker_token=[str(self.home)],
                                       other_role_home=[], settings=None, system=None,
                                       activation_check='["/usr/bin/env", "check"]')
                with mock.patch.object(p, "Path", side_effect=path), \
                     mock.patch.object(p.sys, "platform", platform), \
                     mock.patch.object(p.pwd, "getpwnam", return_value=service), \
                     mock.patch.object(p, "create_account", return_value=self.account), \
                     mock.patch.object(p, "protected"), mock.patch.object(p, "check_account"), \
                     mock.patch.object(p, "install_policy", return_value="digest"), \
                     mock.patch.object(p.os, "chown"), mock.patch.object(p.os, "fchown") as ownership, \
                     mock.patch.object(p, "run"), mock.patch("builtins.print"):
                    p.provision(args)
                configs = [c for c in root.rglob("*.toml") if "[role.target]" in c.read_text()]
                self.assertEqual(len(configs), 1)
                self.assertIn('activation_check = ["/usr/bin/env", "check"]\n', configs[0].read_text())
                mappings = list(root.rglob("target-role-alpha.json"))
                self.assertEqual(len(mappings), 1)
                mapping = mappings[0]
                self.assertEqual(mapping.stat().st_mode & 0o777, 0o640)
                self.assertEqual(json.loads(mapping.read_bytes())["service_uid"], 902)
                # Second write is the mapping; its root owner and service
                # group permit the worker read without allowing any writes.
                self.assertEqual(ownership.call_args_list[1].args[1:], (0, 903))

    def test_provisioning_without_a_check_refuses_before_creating_an_account(self):
        args = SimpleNamespace(role="alpha", service_user="service", activation_check=None)
        with mock.patch.object(p, "create_account") as create:
            with self.assertRaisesRegex(ValueError, "--activation-check.*held"):
                p.provision(args)
            create.assert_not_called()

    def test_an_activation_check_the_role_could_change_is_refused(self):
        self.assertEqual(p.check_command('["/usr/bin/env", "role"]'), ["/usr/bin/env", "role"])
        script = self.home / "check.py"
        script.write_text("")
        script.chmod(0o666)
        for text in ("[]", '"env"', '["env"]', '["/usr/bin/env", ""]',
                     json.dumps(["/usr/bin/env", str(script)])):
            with self.subTest(text=text), self.assertRaises(ValueError):
                p.check_command(text)

    def test_writable_policy_parent_is_refused(self):
        with self.assertRaisesRegex(ValueError, "root-owned"):
            p.protected(self.home)


if __name__ == "__main__":
    unittest.main()
