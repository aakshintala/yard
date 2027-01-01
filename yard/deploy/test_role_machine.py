"""role-machine.py from its command line to what it leaves on both machines.

Both machines are fakes: a temporary folder for the disk, a list of accounts,
and stand-ins for the system's commands. The scripts themselves are real,
provision-role.py included.
"""
import contextlib
import datetime
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace as Record
import tomllib
import unittest
from unittest import mock

DEPLOY = Path(__file__).resolve().parent


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), DEPLOY / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


COMMAND, ROOT = load("role-machine"), load("role-machine-root")

CONFIG = """\
[service]
host = "main"
[identity]
enforce = "on"
[client]
url = "https://main.example"
[harness.claude]
program = "claude"
models = ["claude-"]
[harness.pi]
program = "pi"
models = ["openai/"]
[harness.fiber]
program = "fiber"
models = ["fiber/"]
carries_env = false
[hosts.main]
worker_token = "a"
[hosts.far]
worker_token = "b"
[hosts.bare]
[hosts.hired]
worker_token = "c"
[hosts.hired.rented]
[roles.alpha]
account = "yard-role-alpha"
model = ["claude-x", "openai/y"]
[roles.shared]
model = ["claude-x"]
[roles.fibrous]
account = "yard-role-fibrous"
model = ["fiber/z"]
"""
BETA = 'account = "yard-role-beta"\nmodel = ["claude-x"]\n'


class Os:
    """`os`, as root sees it, with no file given away."""
    def __getattr__(self, name):
        return getattr(os, name)

    def geteuid(self):
        return 0

    def chown(self, *args):
        pass

    fchown = chown


class Machine(ROOT.Machine):
    def __init__(self, test, platform):
        folder = tempfile.TemporaryDirectory()
        test.addCleanup(folder.cleanup)
        self.root, self.platform = Path(folder.name).resolve(), platform
        self.root.chmod(0o755)
        self.accounts, self.groups, self.running = {}, {}, set()
        self.signed_in, self.installed = {"claude"}, {"claude", "pi"}
        self.ran, self.fail = [], None
        self.theirs, self.refused = set(), set()
        self.reads = None  # Another settings file than the guide's, given to the runner.
        self.loaded = None  # And one its unit names since, not given to the runner yet.
        self.edited, self.disabled = "no", ""
        self.processes = ""  # What the role's account still runs.
        self.day = datetime.date(2027, 1, 1)
        self.held = set()  # The groups the running worker started with.

    # ---- Its disk.

    def path(self, name):
        name = str(name)
        return Path(name) if name.startswith(str(self.root)) else self.root / name.lstrip("/")

    def put(self, name, text="", mode=0o644):
        path = self.path(name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(mode)

    def home(self, name, uid, home):
        self.path(home).mkdir(parents=True)
        self.path(home).chmod(0o700)
        self.account(name, uid, home)

    def account(self, name, uid, home):
        self.accounts[name] = Record(pw_name=name, pw_uid=uid, pw_gid=uid, pw_dir=home,
                                     pw_shell="/usr/sbin/nologin")
        self.groups[name] = Record(gr_name=name, gr_mem=[])
        return self.accounts[name]

    def snapshot(self):
        files = {str(p.relative_to(self.root)): p.read_bytes() if p.is_file() else None
                 for p in self.root.rglob("*")}
        return files, sorted(self.accounts), sorted(self.groups), sorted(self.running)

    def real(self, name):
        return name

    def stat(self, name):
        info = os.lstat(name)
        mine = not name.startswith(str(self.root)) or "/" + str(Path(name).relative_to(self.root)) not in self.theirs
        return Record(st_uid=0 if mine else 1000, st_mode=info.st_mode & ~0o022)

    def own(self, *args):
        pass

    # ---- Its accounts and programs.

    def users(self):
        return list(self.accounts.values())

    def user(self, name):
        return self.accounts.get(name)

    def group(self, name):
        return self.groups.get(name)

    def sleep(self, seconds):
        pass

    def provisioning(self, source):
        module = super().provisioning(source)
        home = ("/Library/Yard/" if self.platform == "darwin" else "/var/lib/")

        def create(name, _home, _platform):
            self.step("create " + name)
            self.account(name, 990 + len(self.groups), home + name)
            self.step("created " + name)
            return self.accounts[name]

        def run(*argv):
            self.step(" ".join(argv))
            if argv[0] in ("usermod", "dseditgroup"):
                name, user = (argv[2], argv[3]) if argv[0] == "usermod" else (argv[-1], argv[4])
                self.groups[name].gr_mem.append(user)

        module.__dict__.update(
            Path=self.path, os=Os(), create_account=create, run=run,
            sys=Record(platform=self.platform), check_account=self.check_account,
            protected=lambda path: self.path(path).lstat(),
            check_command=lambda text: json.loads(text),
            pwd=Record(getpwnam=lambda name: self.accounts[name],
                       getpwuid=lambda uid: next(a for a in self.users() if a.pw_uid == uid)))
        return module

    def check_account(self, mapping):
        if "account" in self.refused:
            raise ValueError("the home is not private")

    def step(self, text):
        self.ran.append(text)
        if self.fail and self.fail in text:
            self.fail = None
            raise ValueError("made to fail")

    def provision(self, script, args):
        module = self.provisioning(Path(script).read_text())
        module.__file__, out = str(Path(script)), io.StringIO()
        outside = str(Path(script).parent)
        module.Path = lambda p: Path(p) if str(p).startswith(outside) else self.path(p)
        try:
            with mock.patch.object(sys, "argv", ["provision-role.py", *args]), contextlib.redirect_stdout(out):
                module.main()
        finally:
            # The files name the machine's own paths, not this folder's.
            for file in self.root.rglob("*target-role*"):
                if file.is_file():
                    file.write_bytes(file.read_bytes().replace(str(self.root).encode(), b""))
        return out.getvalue()

    def today(self):
        return self.day

    def run(self, argv, env=None, user=None, cwd="/", timeout=900, given=None):
        line = " ".join(argv)
        try:
            if "provision-role.py" in line:
                return 0, self.provision(argv[2], argv[3:])
            self.step(line)
            if argv[0] == "groupdel" or argv[:3] == ["dscl", ".", "-delete"] and "/Groups/" in line:
                if self.groups[line.replace("/", " ").split()[-1]].gr_name in self.held and (
                        {"yard-worker", "dev.yard.worker"} & self.running):
                    raise ValueError("the running worker still holds the group")
        except (ValueError, OSError) as error:
            return 1, str(error)
        if argv[0] == "/bin/sh" and argv[2] == ROOT.KEEP:
            self.wrote_as = user.pw_name
            done = subprocess.run(argv, input=given, env=env, text=True, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT)
            return done.returncode, done.stdout
        if argv[0] == "/bin/sh" and argv[2] == ROOT.WITH_TOKEN:
            # The tool is a stand-in that is signed in when it has a token.
            ask = [*argv[:5], "/bin/sh", "-c", 'test -n "$CLAUDE_CODE_OAUTH_TOKEN"']
            kept = subprocess.run(ask, env={"PATH": env["PATH"]}).returncode == 0
            return 0 if kept or argv[6] in self.signed_in else 1, ""
        if argv[0] == "/bin/sh" and "command -v" not in argv[2]:
            bit = 0o001 if "-x" in argv[2] else 0o004
            return 0 if Path(argv[-1]).stat().st_mode & bit else 1, ""
        if argv[0] == "/bin/sh":
            return 0 if argv[-1] in self.installed else 1, ""
        if argv[0] == "/usr/bin/env":
            return 0 if argv[1] in self.signed_in else 1, ""
        if argv[0] == "pgrep":
            found = self.processes
            if argv[-1] == str(self.accounts["yard-worker"].pw_uid):
                found = "90\n" if {"yard-worker", "dev.yard.worker"} & self.running else ""
            return 0 if found else 1, found
        if argv == ["systemctl", "restart", "yard-worker"] or argv[:2] == ["launchctl", "kickstart"]:
            self.running.add("yard-worker" if self.platform == "linux" else "dev.yard.worker")
            self.held = {name for name, group in self.groups.items() if "yard-worker" in group.gr_mem}
        if argv[0] == "/bin/rm":
            self.signed_out_as = user.pw_name
            for name in argv[3:]:
                if name.endswith("/.claude/.credentials.json"):
                    self.signed_in.discard("claude")
                if self.path(name).is_dir():
                    shutil.rmtree(self.path(name))
                elif self.path(name).exists():
                    self.path(name).unlink()
        if argv[:2] == ["gpasswd", "-d"] or (argv[0] == "dseditgroup" and "-d" in argv):
            self.groups[argv[-1]].gr_mem.remove("yard-worker")
        if argv[:2] == ["systemctl", "disable"] or argv[:2] == ["launchctl", "bootout"]:
            self.running.discard(argv[-1].replace("system/", ""))
        if argv[0] in ("userdel", "groupdel"):
            del (self.accounts if argv[0] == "userdel" else self.groups)[argv[1]]
        if argv[0] == "dscl":
            _, kind, name = argv[3].split("/")
            records = self.accounts if kind == "Users" else self.groups
            if name not in records:
                return 1, ""
            if argv[2] == "-delete":
                del records[name]
        if argv[0] == "systemctl" and argv[1] == "is-active":
            return 0 if argv[-1] in self.running else 3, ""
        if argv[:2] == ["systemctl", "enable"]:
            self.started(argv[-1], argv[-1].split("@")[1])
        if argv[:2] == ["systemctl", "show"] and "--property=ExecStart" in argv:
            role = argv[-1].split("@")[1]
            if not self.path("/etc/systemd/system/yard-target-role-runner@.service").exists():
                return 0, "\n"
            used = self.loaded or self.reads or "/etc/yard/target-role-%s.toml" % role
            return 0, "{ path=/usr/local/bin/yard ; argv[]=/usr/local/bin/yard role-runner --config %s ; }\n" % used
        if argv[:3] == ["systemctl", "show", "--property=MainPID"]:
            return 0, "%s\n" % self.pid(argv[-1])
        if argv[:3] == ["systemctl", "show", "--property=NeedDaemonReload"]:
            return 0, self.edited + "\n"
        if argv[0] == "ps":
            service = next(s for s in self.running if self.pid(s) == int(argv[-1]))
            used = self.reads or ROOT.Places(self.platform, re.split("[.@]", service)[-1]).config
            return 0, "/usr/local/bin/yard runner --confined --config %s\n" % used
        if argv[:2] == ["launchctl", "print-disabled"]:
            return 0, "disabled services = {\n%s}\n" % self.disabled
        if argv[:2] == ["launchctl", "print"]:
            name = argv[2].split("/")[1]
            if name not in self.running:
                return 113, ""
            used = self.reads or "/Library/Yard/config/target-role-%s.toml" % name.rsplit(".", 1)[1]
            return 0, "\targuments = {\n\t\t--config\n\t\t%s\n\t}\n\tstate = running\n\tpid = %s\n" % (
                used, self.pid(name))
        if argv[:2] == ["sudo", "-u"] and "/bin/sh" in argv:
            return 1 if "activations" in self.refused else 0, ""
        if argv[:2] == ["launchctl", "bootstrap"]:
            label = Path(argv[3]).stem
            self.started(label, label.rsplit(".", 1)[1])
        return 0, ""

    def pid(self, service):
        return 100 + sum(service.encode()) if service in self.running else 0

    def started(self, service, role):
        self.running.add(service)
        self.put(ROOT.Places(self.platform, role).socket)


class Home(Machine):
    """yardd's own machine, with a yardd that keeps the configuration it last took."""

    def __init__(self, test):
        super().__init__(test, "linux")
        self.put("/etc/yard/yard.toml", CONFIG, 0o640)
        self.put("/etc/yard/roles.d/beta.toml", BETA, 0o640)
        for role in ("alpha", "beta", "shared", "fibrous"):
            self.put("/etc/yard/role-policy/%s/settings.json" % role, '{"a": 1}')
            self.put("/etc/yard/role-policy/%s/system.md" % role, "Be role %s.\n" % role)
        self.running.add("yardd")
        self.refuse, self.link, self.unmapped = None, "connected", None
        self.loaded = self.files()
        self.work, self.after_reload = {}, None  # What `role show --host` answers, now and after a reload.

    def files(self):
        return [self.path("/etc/yard/" + n).read_text() for n in ("yard.toml", "roles.d/beta.toml")]

    def run(self, argv, **how):
        if argv[:2] == ["/usr/local/bin/yard", "doctor"]:
            return 0, self.doctor(Path(argv[3]), argv[5], argv[7])
        if "show" in argv and "role" in argv:
            on_host = dict(default=False, listed=False, sessions=[], helpers=[], threads=[], moves=[], lost=[])
            return 0, self.work if isinstance(self.work, str) else json.dumps(
                [{"name": argv[-4], "on_host": dict(on_host, **self.work)}])
        if "doctor" in argv:
            return 0, self.doctor(Path(self.path("/etc/yard/yard.toml")), argv[-3], argv[-1])
        if argv[-2:] == ["config", "check"] or argv[-2:] == ["config", "reload"]:
            if self.files() != self.loaded and self.refuse == argv[-1]:
                return 1, "made to refuse"
            if argv[-1] == "reload":
                if "YARD_URL=socket" not in argv:
                    return 1, "no YARD_TOKEN for [client] url"
                self.loaded = self.files()
                self.work, self.after_reload = self.after_reload or self.work, None
            return 0, "config ok"
        return super().run(argv, **how)

    def doctor(self, config, role, host):
        """The line of src/cli/doctor/role_machines.rs."""
        own = config.parent / "roles.d" / (role + ".toml")
        table = tomllib.loads(own.read_text()) if own.exists() else \
            tomllib.loads(config.read_text())["roles"][role]
        says = "role account configured" if host in table.get("machines", {}) else "unavailable (no mapping)"
        if "fiber/z" in table["model"]:
            says = "unavailable (its model runs on fiber)"
        if self.unmapped:
            says = "unavailable (%s)" % self.unmapped
        return ("role %s, machine %s: default main; %s; startup not held; mapping %s; "
                "harness readiness unknown (ask)" % (role, host, self.link, says))


def far(test, platform):
    """A machine with a worker, one person, and no role yet."""
    machine = Machine(test, platform)
    mac = platform == "darwin"
    for folder in ("/Library/LaunchDaemons",) if mac else ("/etc/systemd/system", "/run"):
        machine.path(folder).mkdir(parents=True)
    machine.home("root", 0, "/var/root" if mac else "/root")
    machine.home("person", 501 if mac else 1000, "/Users/person" if mac else "/home/person")
    machine.home("yard-worker", 800, "/var/lib/yard-worker")
    machine.put("/var/lib/yard-worker/worker.token", "", 0o600)
    machine.put("/etc/yard/worker.toml",
                'host = "far"\ntoken_file = "/var/lib/yard-worker/worker.token"\n', 0o640)
    for program in ("yard", "yardd"):
        machine.put("/usr/local/bin/" + program)
    machine.put("/usr/bin/python3", mode=0o755)
    machine.running.add("dev.yard.worker" if mac else "yard-worker")
    return machine


class RoleMachineTests(unittest.TestCase):
    def setUp(self):
        self.home, self.far = Home(self), far(self, "linux")

    def call(self, there, call):
        answer = ROOT.serve(json.loads(json.dumps(call)), self.far if there else self.home)
        return json.loads(json.dumps(answer))

    def add(self, *args, host="far", roles=("alpha",), confirm=True):
        said = []
        named = [part for role in roles for part in ("--role", role)]
        code = COMMAND.main(["add", host, *named, *["--confirm"] * confirm, *args],
                            self.call, lambda text: said.append(text))
        return code, "\n".join(said)

    def machines(self, role="alpha"):
        main, beta = map(tomllib.loads, self.home.files())
        return (beta if role == "beta" else main["roles"][role]).get("machines", {})

    def test_add_sets_up_both_machines_and_leaves_the_rest_as_it_was(self):
        for platform in ("linux", "darwin"):
            with self.subTest(platform=platform):
                self.home, self.far = Home(self), far(self, platform)
                code, said = self.add(roles=("alpha", "beta"))
                self.assertEqual(code, 0, said)
                places = ROOT.Places(platform, "alpha")
                user = self.far.user("yard-role-alpha")
                self.assertEqual(self.machines(), {"far": {
                    "account": "yard-role-alpha", "uid": user.pw_uid, "runner": places.socket,
                    "policy_digest": DIGEST_ALPHA}})
                self.assertEqual(self.machines("beta")["far"]["account"], "yard-role-beta")
                self.assertTrue(self.far.path(places.policy + "/" + DIGEST_ALPHA + "/system.md").exists())
                # All but the two new tables is byte for byte what it was.
                self.assertTrue(self.home.files()[0].startswith(CONFIG))
                self.assertTrue(self.home.files()[1].startswith(BETA))
                self.assertEqual(self.home.loaded, self.home.files())
                self.assertEqual(self.home.path("/etc/yard/yard.toml").stat().st_mode & 0o777, 0o640)
                self.assertIn(places.label if platform == "darwin" else places.unit, self.far.running)
                self.assertIn("yard-worker", self.far.group("yard-role-alpha").gr_mem)
                # One restart gives the worker both groups, after both were made.
                restarts = [n for n, line in enumerate(self.far.ran)
                            if "restart yard-worker" in line or "kickstart" in line]
                self.assertEqual(len(restarts), 1)
                self.assertGreater(restarts[0], self.far.ran.index("created yard-role-beta"))
                runner = tomllib.loads(self.far.path(places.config).read_text())
                self.run_installed_check(runner["role"]["target"]["activation_check"])
                homes = {"/var/root", "/Users/person"} if platform == "darwin" else {"/root", "/home/person"}
                self.assertLessEqual(homes | {"/var/lib/yard-worker/worker.token"},
                                     set(runner["role"]["target"]["protected"]))

    def run_installed_check(self, check):
        """Run the check as the role's runner does: its files are read-only,
        and it is given only HOME and PATH. Grok's needs the most of them."""
        for name, text in {"yardd": "import time\ntime.sleep(600)\n", "yard": FAKE_YARD}.items():
            self.far.put("/usr/local/bin/" + name, "#!%s -I\n%s" % (sys.executable, text), 0o755)
        installed, home = self.far.path(check[2]).parent.parent, self.far.path(
            ROOT.Places(self.far.platform, "alpha").home)
        folders = [p for p in (installed, *installed.rglob("*")) if p.is_dir()]
        for folder in folders:
            self.assertEqual(folder.stat().st_mode & 0o777, 0o755)
            folder.chmod(0o555)
        before = sorted(home.iterdir())
        self.assertEqual(check[-2:], ["--program-dir", "/usr/local/bin"])
        done = subprocess.run(
            [sys.executable, "-I", str(self.far.path(check[2])), *check[3:-1],
             str(self.far.path(check[-1])), "grok", "--program", sys.executable],
            env={"HOME": str(home), "PATH": "/usr/bin:/bin"}, cwd=home, capture_output=True, text=True, timeout=60)
        for folder in folders:
            folder.chmod(0o755)
        # Exit 1 is a report: this stand-in's activation says nothing.
        self.assertEqual(done.returncode, 1, done.stderr)
        self.assertEqual(json.loads(done.stdout)["driver"], "grok")
        saw = home / "saw"
        briefs, asked = json.loads(saw.read_text())
        saw.unlink()
        wanted = DEPLOY.parent / "briefs"
        self.assertEqual(briefs, {str(p.relative_to(wanted)): p.read_text()
                                  for p in wanted.rglob("*") if p.is_file()})
        self.assertIn("rm -rf %s/.yrc-refused-" % home, asked)
        self.assertEqual(sorted(home.iterdir()), before)

    def test_a_role_keeps_its_check_when_a_later_one_brings_another(self):
        self.assertEqual(self.add()[0], 0)
        def files():
            return {name: data for name, data in self.far.snapshot()[0].items()
                    if "role-check/" in name or "target-role-alpha" in name}
        def runs(role):
            text = self.far.path(ROOT.Places("linux", role).config).read_text()
            return tomllib.loads(text)["role"]["target"]["activation_check"][2]
        before = files()
        with tempfile.TemporaryDirectory() as folder:
            crate = Path(folder)
            for name in ("eval", "briefs"):
                shutil.copytree(DEPLOY.parent / name, crate / name)
            shutil.copy(DEPLOY.parent / "yard.example.toml", crate)
            with (crate / "eval/role_check.py").open("a") as script:
                script.write("# A later version.\n")
            with mock.patch.object(COMMAND, "CRATE", crate):
                code, said = self.add(roles=("alpha", "beta"))
        self.assertEqual(code, 0, said)
        self.assertEqual({name: files().get(name) for name in before}, before)
        for role, later in (("alpha", False), ("beta", True)):
            script = self.far.path(runs(role)).with_name("role_check.py").read_text()
            self.assertEqual(script.endswith("# A later version.\n"), later)

    def test_preview_changes_nothing_and_says_what_it_would_do(self):
        before = self.home.snapshot(), self.far.snapshot()
        code, said = self.add(confirm=False)
        self.assertEqual(code, 0)
        self.assertIn("make the account yard-role-alpha", said)
        self.assertIn("Nothing was changed. Add --confirm", said)
        self.assertEqual((self.home.snapshot(), self.far.snapshot()), before)

    def test_a_second_run_finishes_what_any_failed_step_left(self):
        steps = {"linux": ("create yard", "created yard", "usermod", "systemctl enable", "systemctl restart"),
                 "darwin": ("created yard", "dseditgroup", "launchctl bootstrap", "launchctl kickstart")}
        for platform, step in ((p, s) for p in steps for s in steps[p]):
            with self.subTest(platform=platform, step=step):
                self.home, self.far = Home(self), far(self, platform)
                self.far.fail = step
                code, said = self.add()
                self.assertEqual(code, 1)
                self.assertIn("made to fail", said)
                self.assertIn("Run the same command again", said)
                self.assertEqual(self.home.files(), [CONFIG, BETA])
                made = self.far.user("yard-role-alpha")
                code, said = self.add()
                self.assertEqual(code, 0, said)
                user = self.far.user("yard-role-alpha")
                self.assertEqual(self.machines()["far"]["uid"], user.pw_uid)
                if step not in ("create yard", "created yard"):
                    self.assertIs(user, made)  # A finished account is kept.
                self.assertIn("yard-worker", self.far.group("yard-role-alpha").gr_mem)
                restarts = [line for line in self.far.ran if "restart yard-worker" in line or "kickstart" in line]
                self.assertTrue(restarts)
                # And once more: nothing is left to do.
                before, count = (self.home.snapshot(), self.far.snapshot()), len(restarts)
                self.assertEqual(self.add()[0], 0)
                self.assertEqual((self.home.snapshot(), self.far.snapshot()), before)
                self.assertEqual(len([line for line in self.far.ran
                                      if "restart yard-worker" in line or "kickstart" in line]), count)

    def test_an_unfinished_attempt_holding_files_is_not_removed(self):
        self.far.fail = "created yard"
        self.add()
        self.far.put("/var/lib/yard-role-alpha/session/work", "kept")
        before = self.far.snapshot()
        code, said = self.add()
        self.assertEqual(code, 1)
        self.assertIn("holds files", said)
        self.assertEqual(self.far.snapshot(), before)

    def test_refusals_name_the_guide_and_change_nothing(self):
        guide = (DEPLOY / "INSTALL.md").read_text()

        def config(old, new):
            return lambda: self.home.put("/etc/yard/yard.toml", CONFIG.replace(old, new), 0o640)
        nothing = lambda: None
        cases = {
            "no worker in the configuration": (dict(host="bare"), nothing, "has no worker"),
            "rented": (dict(host="hired"), nothing, "hired is rented"),
            "yardd's own machine": (dict(host="main"), nothing, "yardd's own machine"),
            "unknown machine": (dict(host="nowhere"), nothing, "is no host"),
            "unknown role": (dict(roles=("nobody",)), nothing, "nobody is no role"),
            "no account here": (dict(roles=("shared",)), nothing, "no account of its own"),
            "one bad role of two": (dict(roles=("alpha", "shared")), nothing, "no account of its own"),
            "enforce off": ({}, config('"on"', '"off"'), "enforce is not"),
            "unsupported tool": (dict(roles=("fibrous",)), nothing, "its model runs on fiber"),
            "policy missing": ({}, self.remove("home", "/etc/yard/role-policy/alpha/system.md"), "is missing"),
            "policy not root's": ({}, lambda: self.home.theirs.add("/etc/yard/role-policy/alpha"), "must be root's"),
            "yardd down": ({}, lambda: self.home.running.clear(), "yardd does not run"),
            "no worker there": ({}, lambda: self.far.running.clear(), "no worker runs"),
            "another machine": ({}, lambda: self.far.put("/etc/yard/worker.toml", 'host = "other"\n'), "'other', not 'far'"),
            "no yardd there": ({}, self.remove("far", "/usr/local/bin/yardd"), "yardd is missing"),
            "a home all can read": ({}, lambda: self.far.path("/home/person").chmod(0o755), "can read /home/person"),
            "an account it did not make": (
                {}, lambda: self.far.home("yard-role-alpha", 950, "/var/lib/yard-role-alpha"), "never adopted"),
        }
        for name, (how, arrange, reason) in cases.items():
            with self.subTest(name):
                self.home, self.far = Home(self), far(self, "linux")
                arrange()
                before = self.home.snapshot(), self.far.snapshot()
                code, said = self.add(**how)
                self.assertEqual(code, 1, said)
                self.assertIn(reason, said)
                self.assertIn("nothing was changed", said)
                sections = re.findall(r'See INSTALL\.md, "(.+)"\.$', said, re.M)
                self.assertTrue(sections)
                for section in sections:
                    self.assertRegex(guide, r"(?m)^##+ (\d+\. )?" + re.escape(section) + "$")
                self.assertEqual((self.home.snapshot(), self.far.snapshot()), before)

    def remove(self, machine, name):
        return lambda: getattr(self, machine).path(name).unlink()

    def test_a_refused_configuration_is_put_back_and_yardd_keeps_the_old_one(self):
        for refuse in ("check", "reload"):
            with self.subTest(refuse):
                self.home, self.far = Home(self), far(self, "linux")
                self.home.refuse = refuse
                before = self.home.snapshot()
                code, said = self.add(roles=("alpha", "beta"))
                self.assertEqual(code, 1)
                self.assertIn("`yard config %s` failed: made to refuse" % refuse, said)
                self.assertEqual(self.home.snapshot(), before)
                self.assertEqual(self.home.loaded, [CONFIG, BETA])
                self.home.refuse = None
                self.assertEqual(self.add(roles=("alpha", "beta"))[0], 0)
                self.assertIn("far", self.machines("beta"))

    def test_an_interrupted_reload_is_put_back(self):
        run = self.home.run

        def interrupted(argv, **how):
            if argv[-1] == "reload" and "policy_digest" in "".join(self.home.files()):
                run(argv, **how)  # yardd took it before the administrator's Ctrl-C.
                raise KeyboardInterrupt
            return run(argv, **how)
        with mock.patch.object(self.home, "run", interrupted), self.assertRaises(KeyboardInterrupt):
            self.add()
        self.assertEqual(self.home.files(), [CONFIG, BETA])
        self.assertEqual(self.home.loaded, [CONFIG, BETA])

    def test_it_says_which_sign_ins_are_missing_and_makes_none(self):
        code, said = self.add()
        self.assertEqual(code, 0, said)
        self.assertIn("claude: signed in", said)
        self.assertIn("pi: cannot be asked", said)
        self.assertNotIn("fiber", said)
        self.assertIn("It is not placed there", said)
        self.far.signed_in, self.far.installed = set(), {"claude"}
        _, said = self.add()
        self.assertIn("claude: not signed in", said)
        self.assertIn("sudo -u yard-role-alpha -H claude login", said)
        self.assertIn("python3 deploy/role-machine.py sign-in far", said)
        self.assertIn("pi: not installed", said)
        self.assertFalse([line for line in self.far.ran if line.endswith(" login")])

    # ---- check

    def check(self, *args, host="far"):
        """Its exit code and lines; it changes neither machine."""
        said, before = [], (self.home.snapshot(), self.far.snapshot())
        code = COMMAND.main(["check", host, *args], self.call, said.append)
        self.assertEqual((self.home.snapshot(), self.far.snapshot()), before)
        return code, said

    def added(self, platform="linux", roles=("alpha",)):
        self.home, self.far = Home(self), far(self, platform)
        code, said = self.add(roles=roles)
        self.assertEqual(code, 0, said)

    def test_check_passes_what_add_made_and_names_the_settings_file_in_use(self):
        for platform, folder in (("linux", "/etc/yard"), ("darwin", "/Library/Yard/config")):
            with self.subTest(platform=platform):
                self.added(platform, ("alpha", "beta"))
                code, said = self.check()
                self.assertEqual(code, 0, "\n".join(said))
                self.assertEqual([line for line in said if not line.startswith("ok ")], [])
                for role in ("alpha", "beta"):
                    self.assertIn("ok   %s settings file: its runner reads %s/target-role-%s.toml"
                                  % (role, folder, role), said)
                self.assertEqual({line.split()[1] for line in self.check("--role", "beta")[1]}, {"beta"})

    def test_check_fails_on_a_second_settings_copy_and_names_the_file_in_use(self):
        for platform, used, copy in (
                ("linux", "/etc/yard/target-role-alpha.toml", "/etc/yard/role-alpha.toml"),
                ("darwin", "/Library/Yard/config/target-role-alpha.toml", "/etc/yard/target-role-alpha.toml")):
            with self.subTest(platform=platform):
                self.added(platform)
                self.far.put(copy, "")
                code, said = self.check()
                self.assertEqual(code, 1)
                self.assertEqual([line for line in said if line.startswith("FAIL")], [
                    "FAIL alpha second settings file: %s is another copy; its runner reads %s. Fix: on far: "
                    "move what you need from it to %s, then `sudo rm %s`" % (copy, used, used, copy)])
        # The service, not the guide, says which of two is in use.
        self.added()
        text = self.far.path("/etc/yard/target-role-alpha.toml").read_text()
        self.far.put("/etc/yard/role-alpha.toml", text)
        self.far.reads = "/etc/yard/role-alpha.toml"
        said = "\n".join(self.check()[1])
        self.assertIn("ok   alpha settings file: its runner reads /etc/yard/role-alpha.toml", said)
        self.assertIn("/etc/yard/target-role-alpha.toml is another copy; its runner reads /etc/yard/role-alpha.toml",
                      said)

    def test_check_names_what_the_running_runner_reads_until_it_restarts(self):
        old, new = "/etc/yard/target-role-alpha.toml", "/etc/yard/role-alpha.toml"
        unit = "yard-target-role-runner@alpha"
        self.added()
        self.far.put(new, self.far.path(old).read_text())
        self.far.loaded = new  # Edited and loaded again, and the runner not restarted.
        said = self.check()[1]
        self.assertIn("ok   alpha settings file: its runner reads " + old, said)
        self.assertEqual([line for line in said if line.startswith("FAIL")], [
            "FAIL alpha service change: its runner reads %s, but its service names %s for the next start. Fix: on "
            "far: make %s name the settings file you want, then `sudo systemctl daemon-reload && sudo systemctl "
            "restart %s`" % (old, new, unit, unit),
            "FAIL alpha second settings file: %s is another copy; its runner reads %s. Fix: settle the service "
            "change first, then run this again" % (new, old)])

    def test_check_finds_a_mac_service_changed_or_disabled_for_the_next_boot(self):
        label = "com.yard.target-role.alpha"
        plist = "/Library/LaunchDaemons/%s.plist" % label
        again = "`sudo launchctl bootout system/%s && sudo launchctl bootstrap system %s`" % (label, plist)
        enable = "sudo launchctl enable system/" + label

        def edit(old, new):
            text = self.far.path(plist).read_text()
            self.assertIn(old, text)
            self.far.put(plist, text.replace(old, new))

        def stopped():
            self.far.disabled = '\t"%s" => true\n' % label
            self.far.running.remove(label)
        for name, arrange, reason, fix in (
                ("edited", lambda: edit("target-role-alpha.toml", "role-alpha.toml"),
                 "service change: its runner reads /Library/Yard/config/target-role-alpha.toml, but its service "
                 "names /Library/Yard/config/role-alpha.toml for the next start",
                 "on far: make %s name the settings file you want, then %s" % (plist, again)),
                ("disabled", lambda: setattr(self.far, "disabled", '\t"%s" => disabled\n' % label),
                 "runner: it is not started at boot", "on far: " + enable),
                ("disabled in its file", lambda: edit("<dict>", "<dict><key>Disabled</key><true/>"),
                 "runner: it is not started at boot", "on far: " + enable),
                ("disabled and stopped", stopped, "runner: it does not run",
                 "on far: %s && sudo launchctl bootstrap system %s" % (enable, plist))):
            with self.subTest(name):
                self.added("darwin")
                arrange()
                self.assertEqual([line for line in self.check()[1] if line.startswith("FAIL")],
                                 ["FAIL alpha %s. Fix: %s" % (reason, fix)])
        # What was enabled since is over the file's own key.
        self.added("darwin")
        edit("<dict>", "<dict><key>Disabled</key><true/>")
        self.far.disabled = '\t"%s" => enabled\n' % label
        self.assertEqual(self.check()[0], 0)

    def test_check_asks_only_the_tool_yard_would_run_a_model_on(self):
        self.added()
        text = self.home.path("/etc/yard/yard.toml").read_text()
        # Both serve claude-x, and yard takes the first by name. A provider is no model.
        text = text.replace('model = ["claude-x", "openai/y"]',
                            'model = [{ model = "claude-x", family = "a", provider = "openai/plan" }]', 1)
        self.home.put("/etc/yard/yard.toml",
                      text + '[harness.antigravity]\nprogram = "agy"\nmodels = ["gemini-", "claude-"]\n')
        self.far.installed.add("agy")
        self.far.signed_in = {"agy"}
        self.assertEqual([line for line in self.check()[1] if " tool " in line],
                         ["ok   alpha tool antigravity: signed in"])

    def test_check_names_each_fault_and_its_repair(self):
        settings, unit = "/etc/yard/target-role-alpha.toml", "yard-target-role-runner@alpha"
        again = "python3 deploy/role-machine.py add far --role alpha --confirm"

        def change(machine, name, old, new):
            def do():
                text = getattr(self, machine).path(name).read_text()
                self.assertIn(old, text)
                getattr(self, machine).put(name, text.replace(old, new))
            return do

        def config(old, new):
            return change("home", "/etc/yard/yard.toml", old, new)

        def unlink(name):
            return lambda: self.far.path(name).unlink()

        def activated(setting=""):
            config("[roles.alpha]", '[roles.alpha]\n%scharter = "charters/alpha.md"' % setting)()
            self.home.refused.add("activations")
        cases = {
            "no mapping here": (lambda: self.home.put("/etc/yard/yard.toml", CONFIG),
                                "mapping in yard's configuration", again),
            "another uid here": (config("uid = ", "uid = 1"), "mapping in yard's configuration", "set uid = "),
            "yard refuses it": (lambda: setattr(self.home, "unmapped", "identity (enforce) is off"),
                                "yard refuses it: identity (enforce) is off", "yard config reload"),
            "no mapping there": (unlink("/etc/yard/target-role-alpha.json"), "account and mapping on far", again),
            "account changed": (lambda: self.far.refused.add("account"), "the home is not private",
                                "provision-role.py --check /etc/yard/target-role-alpha.json"),
            "another policy approved": (
                lambda: self.home.put("/etc/yard/role-policy/alpha/system.md", "New.\n"),
                "does not name the approved policy", "--install-policy /etc/yard/target-role-alpha.json"),
            "policy not there": (unlink("/etc/yard/target-policy-alpha/%s/system.md" % DIGEST_ALPHA),
                                 "is not installed", "--install-policy /etc/yard/target-role-alpha.json"),
            "runner stopped": (lambda: self.far.running.remove(unit), "runner: it does not run",
                               "sudo systemctl restart " + unit),
            "runner deaf": (unlink(ROOT.Places("linux", "alpha").socket), "does not listen",
                            "sudo systemctl restart " + unit),
            "settings disagree": (change("far", settings, 'account = "yard-role-alpha"', 'account = "other"'),
                                  "reads %s, which does not agree" % settings,
                                  '[role.target] account = "yard-role-alpha"'),
            "another peer": (change("far", settings, 'user = "800"', 'user = "1000"'),
                             "reads %s, which does not agree" % settings, 'set [role] user = "800" in it'),
            "unit edited": (lambda: setattr(self.far, "edited", "yes"), "edited and not loaded again",
                            "sudo systemctl daemon-reload && sudo systemctl restart " + unit),
            "check not executable": (lambda: self.far.path("/usr/bin/python3").chmod(0o644),
                                     "activation check: the role cannot run /usr/bin/python3",
                                     "sudo chmod a+rx /usr/bin/python3"),
            "check not readable": (lambda: next(self.far.root.rglob("eval/canary.py")).chmod(0o600),
                                   "activation check: the role cannot read /etc/yard/role-check/",
                                   "sudo chmod a+r /etc/yard/role-check/"),
            "settings missing": (unlink(settings), "%s, which is not there" % settings, again),
            "no activation check": (change("far", settings, "activation_check", "no_check"),
                                    "activation check: none is set", "set activation_check under [role.target]"),
            "worker stopped": (lambda: self.far.running.remove("yard-worker"), "no worker runs there",
                               "sudo systemctl restart yard-worker"),
            "another host's worker": (change("far", "/etc/yard/worker.toml", '"far"', '"other"'),
                                      'the worker there is host "other"', 'set host = "far"'),
            "worker not in the group": (self.leave_group, "not in the role's group",
                                        "--install-service /etc/yard/target-role-alpha.json"),
            "no link": (lambda: setattr(self.home, "link", "unreachable"), "yardd has no link",
                        "sudo systemctl restart yard-worker"),
            "activations": (activated, "yardd cannot write /etc/yard",
                            "sudo install -d -o yard -g yard -m 0750 /etc/yard/charters/.activations"),
            "activations explicit": (lambda: activated("activations = true\n"), "yardd cannot write /etc/yard",
                                     "sudo install -d -o yard -g yard -m 0750 /etc/yard/charters/.activations"),
            "tool missing": (lambda: self.far.installed.remove("pi"), "tool pi: not installed", "install pi in"),
            "not signed in": (self.signed_out, "tool claude: not signed in",
                              "sudo -u yard-role-alpha -H claude login"),
        }
        for name, (arrange, reason, fix) in cases.items():
            with self.subTest(name):
                self.added()
                arrange()
                code, said = self.check()
                if name == "no mapping here":  # Nothing says the role belongs there but the administrator.
                    self.assertIn("no role has an account on far", said[0])
                    code, said = self.check("--role", "alpha")
                self.assertEqual(code, 1)
                failed = [line for line in said if line.startswith("FAIL")]
                self.assertTrue([line for line in failed if reason in line.split(". Fix: ")[0]
                                 and fix in line.split(". Fix: ")[1]], "\n".join(said))

    def test_check_skips_activations_only_when_disabled_or_without_charter(self):
        for settings in ('activations = false\ncharter = "charters/alpha.md"',
                         'activations = true', ''):
            with self.subTest(settings=settings):
                self.added()
                path = "/etc/yard/yard.toml"
                text = self.home.path(path).read_text()
                self.home.put(path, text.replace("[roles.alpha]", "[roles.alpha]\n" + settings, 1))
                self.home.refused.add("activations")
                code, said = self.check()
                self.assertEqual(code, 0, "\n".join(said))
                self.assertIn("ok   alpha .activations: not needed: the role has no activations or no charter", said)

    def leave_group(self):
        self.far.group("yard-role-alpha").gr_mem.clear()

    def signed_out(self):
        self.far.signed_in = set()

    def test_check_still_looks_here_when_the_other_machine_cannot_be_reached(self):
        self.added()
        def call(there, call):
            return {"error": "ssh far failed: no route"} if there else self.call(there, call)
        said = []
        self.assertEqual(COMMAND.main(["check", "far"], call, said.append), 1)
        self.assertIn("FAIL alpha machine far: it could not be looked at: ssh far failed: no route", said[0])
        self.assertTrue(any(line.startswith("ok   alpha worker link") for line in said), said)
        self.assertTrue(any(line.startswith("ok   alpha policy digest") for line in said), said)


# A `yard` whose activations end at once. It notes the briefs its config names
# and what the check asked.
FAKE_YARD = """\
import json, os, pathlib, re, sys
args, saw = sys.argv[4:], pathlib.Path(os.environ["HOME"], "saw")
answer = {"id": 1}
if args[0] == "post" and "rm -rf" in " ".join(args):
    briefs = pathlib.Path(json.loads(re.search("(?m)^briefs = (.*)$", open(sys.argv[2]).read()).group(1)))
    found = {str(p.relative_to(briefs)): p.read_text() for p in briefs.rglob("*") if p.is_file()}
    saw.write_text(json.dumps([found, " ".join(args)]))
elif args[:2] == ["activation", "list"]:
    answer = []
elif args[0] == "activation":
    answer = {"id": 1, "state": "ended", "key": "A-1"}
elif args[0] == "read":
    answer = {"root": {}, "replies": []}
print(json.dumps(answer))
"""
# `{"a": 1}` and "Be role alpha.\n", each after its length in eight bytes.
DIGEST_ALPHA = "60d1c4b123fdc3185229f2926763a3b82de8d4084a1a2fc825b5347e6ef286db"


if __name__ == "__main__":
    unittest.main()
