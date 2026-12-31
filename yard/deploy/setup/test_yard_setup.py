"""Hermetic tests of yard-setup.

The script works under a temp folder that stands for `/`. Its commands that
need root are fakes on its PATH: they keep accounts, units and tokens in a file,
and `chown` and `stat` keep each path's owner beside the file's real mode. The
release's `yard`, update helper and its installer are fakes too. No account,
package or service is touched.
"""

import hashlib
import json
import os
import pty
from pathlib import Path
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).parent
SCRIPT = HERE / "yard-setup"
PACKAGES = ["git", "curl", "zstd", "python3"]

# One program for every fake: it goes by the name it was run as.
FAKE = r'''
import json, os, signal, subprocess, sys

name, args = os.path.basename(sys.argv[0]), sys.argv[1:]
root = os.environ["YARD_SETUP_TEST_ROOT"]
store = os.environ["FAKE_STORE"]
with open(store) as opened:
    data = json.load(opened)

def save():
    with open(store, "w") as written:
        json.dump(data, written)

def record():
    with open(os.environ["FAKE_LOG"], "a") as log:
        log.write(" ".join([name] + args).replace(root, "") + "\n")

def own(path, owner):
    data["owners"][str(os.lstat(path).st_ino)] = owner
    save()

# FAKE_KILL is `<command>:<end of its arguments>`: the script that ran
# it is killed where the command would have acted, or just after, for useradd.
kill = os.environ.get("FAKE_KILL", "").partition(":")
killed = kill[0] == name and " ".join(args).endswith(kill[2])
def die_now():
    if name == "apt-get":
        data["interrupted"] = True
        save()
    if name == "runuser":
        for arg in args:
            if arg.startswith("HOME="):
                open(arg[5:] + "/.gitconfig.lock", "x").close()
    os.kill(os.getppid(), signal.SIGKILL)
    sys.exit(1)
if killed and name != "useradd":
    die_now()

if name == "id":
    if args == ["-u"]:
        print(os.environ.get("FAKE_UID", "0"))
    else:
        user = data["users"][args[1]]
        print(" ".join([user["group"]] + user["groups"]))
elif name == "uname":
    print("Linux")
elif name == "getent":
    database, key = args
    if database == "passwd" and key in data["users"]:
        user = data["users"][key]
        print(f"{key}:x:{user['uid']}:{user['uid']}::{user['home']}:/usr/sbin/nologin")
    elif database == "shadow" and key in data["users"]:
        print(f"{key}:{data['users'][key].get('password', '!')}:0:0:99999:7:::")
    elif database == "group" and key in data["groups"]:
        print(f"{key}:x:100:")
    else:
        sys.exit(2)
elif name == "groupadd":
    record()
    data["groups"].append(args[-1])
    save()
elif name == "useradd":
    record()
    user, home = args[-1], args[args.index("--home-dir") + 1]
    group = args[args.index("--gid") + 1] if "--gid" in args else user
    if "--user-group" in args:
        assert user not in data["groups"]
        data["groups"].append(user)
    assert group in data["groups"]
    data["users"][user] = {"uid": 1001 + len(data["users"]), "home": home,
                           "group": group, "groups": []}
    save()
    if not os.path.isdir(root + home):
        os.mkdir(root + home)
        os.chmod(root + home, 0o750)
        own(root + home, f"{user}:{group}")
    if killed:
        die_now()
elif name == "usermod":
    record()
    data["users"][args[2]]["groups"].append(args[1])
    save()
elif name == "chown":
    record()
    own(args[1], args[0])
elif name == "stat":
    found = os.lstat(args[2])
    owner = data["owners"].get(str(found.st_ino), "root:root")
    print(owner, format(found.st_mode & 0o7777, "o"))
elif name == "runuser":
    user, command = args[1], args[3:]
    group = data["users"][user]["group"]
    if command[:2] == ["env", "-i"]:
        record()
    code = subprocess.run(command, env={**os.environ, "FAKE_USER": user}).returncode
    if code == 0 and command[0] in ("mkdir", "sh"):
        record()
        with open(store) as opened:
            data = json.load(opened)
        own(command[-1], f"{user}:{group}")
    sys.exit(code)
elif name == "visudo":
    pass
elif name == "dpkg-query":
    if args[-1] not in data["packages"]:
        sys.exit(1)
    print("install ok installed", end="")
elif name == "apt-get":
    record()
    if args[0] == "install":
        if data.get("interrupted"):
            sys.exit("E: dpkg was interrupted")
        data["packages"] += [arg for arg in args[1:] if not arg.startswith("-")]
        save()
elif name == "dpkg":
    record()
    data["interrupted"] = False
    save()
elif name == "loginctl":
    record()
    linger = root + "/var/lib/systemd/linger"
    os.makedirs(linger, exist_ok=True)
    open(f"{linger}/{args[1]}", "w").close()
elif name == "mv":
    os.execv("/bin/mv", ["mv"] + args)
elif name == "systemctl":
    command, units = args[0], [arg for arg in args[1:] if not arg.startswith("-")]
    if command in ("is-enabled", "is-active"):
        sys.exit(units[0] not in data["enabled" if command == "is-enabled" else "active"])
    record()
    if command == "enable":
        data["enabled"] += units
        if "--now" in args:
            data["active"] += units
        save()
    if command == "restart":
        data["active"] += units
        save()
elif name == "fallocate":
    record()
    with open(args[-1], "w") as spare:
        spare.truncate(1024)
    own(args[-1], "root:root")
elif name == "sleep":
    pass
elif name == "yard-cli":
    if os.environ.get("FAKE_EXPECT_ROOT_CWD"):
        assert os.getcwd() == "/", "yard invoked from the caller's directory"
    assert os.environ.get("YARD_CONFIG") == root + "/etc/yard/yard.toml" or args[0] == "check-perms"
    user = os.environ.get("FAKE_USER", "root")
    assert user == ("root" if args[0] == "check-perms" or os.environ.get("FAKE_UID") == "1000" else "yard"), (user, args)
    if data.get("permission_denied") and user == "root":
        sys.exit("Permission denied")
    if "yardd.service" not in data["active"] or data.get("no_answer"):
        sys.exit("yardd is not answering")
    def is_connected(identity, service, token_file):
        return (service in data["active"] and os.path.exists(root + token_file)
                and [identity, open(root + token_file).read().strip()] in data["tokens"])
    connected = not data.get("no_worker") and is_connected(
        "worker:home", "yard-worker.service", "/var/lib/yard-worker/worker.token")
    review_connected = data["trust_on"] and "yard-review-runner.service" in data["active"] and (
        is_connected("worker:review", "yard-review-worker.service", "/var/lib/yard-review/review.token"))
    if args == ["status"]:
        print(f"launching: {'paused: set up' if data.get('paused') else 'on'}")
        print(f"host home: {'connected' if connected else 'not connected'}; lanes 0 of 2")
        if review_connected:
            print("host worker:review: connected; jobs 0 of 2")
    elif args == ["--json", "status"]:
        print(json.dumps({"pause_reason": 'x "review_trust":true', "review_trust": data["trust_on"]}))
    elif args == ["review", "trust-on"]:
        record()
        if data["trust_on"]:
            sys.exit("review trust-on: refused: review trust is on already: admin turned it on at 1")
        if data.get("trust_refused") or any(token[0] == "worker:review" for token in data["tokens"]):
            sys.exit("review trust-on: refused: not now")
        data["trust_on"] = True
        save()
    elif args == ["config", "check"]:
        if data.get("bad_config"):
            sys.exit(1)
    elif args == ["token", "list"]:
        for number, (identity, _) in enumerate(data["tokens"]):
            print(f"{number}\t{identity}\t-\t-\t-\t-\t-")
        for number, _ in enumerate(data.get("chief_tokens", [])):
            print(f"{number}\trole:chief\t-\t-\t-\t-\t-")
    elif args == ["token", "revoke", "--identity", "role:chief"]:
        record()
        data["chief_tokens"] = []
        save()
    elif args[:4] == ["token", "issue", "--identity", "role:chief"]:
        assert args[4:] == ["--bind-uid", str(data["users"]["yard-chief"]["uid"]), "--expires-days", "90"]
        record()
        data["chief_issued"] = data.get("chief_issued", 0) + 1
        token = f"chief-secret-{data['chief_issued']}"
        data.setdefault("chief_tokens", []).append(token)
        save()
        print(token)
    elif args[:3] == ["token", "issue", "--identity"]:
        record()
        data["issued"] += 1
        token = f"secret-{data['issued']}"
        data["tokens"].append([args[3], token])
        save()
        print(token)
    elif args[:2] == ["pause", "--reason"]:
        record()
        data["paused"] = True
        save()
    elif args == ["doctor"]:
        assert connected
        config = open(root + "/etc/yard/yard.toml").read()
        if 'program = "claude"' in config and not any(
                os.access(root + place + "/claude", os.X_OK) for place in ("/usr/local/bin", "/usr/bin")):
            sys.exit("FAIL [harness.claude] claude: not found on PATH")
        if not os.listdir(root + "/usr/local/share/yard/briefs"):
            sys.exit("FAIL briefs")
        if data.get("doctor_fails"):
            sys.exit("FAIL harness claude")
    elif args[0] == "check-perms":
        assert connected
    else:
        sys.exit(f"the fake yard has no {args}")
'''
FAKES = ("id", "uname", "getent", "groupadd", "useradd", "usermod", "chown", "stat",
         "runuser", "dpkg-query", "dpkg", "apt-get", "loginctl", "mv", "systemctl",
         "fallocate", "sleep", "yard-cli", "visudo")
FOLDERS = {
    "/var/lib/yard-setup": ("root:root", 0o755),
    "/var/lib/yard-chief": ("yard-chief:yard-chief", 0o700),
    "/var/lib/yard-chief/.config": ("yard-chief:yard-chief", 0o700),
    "/var/lib/yard-chief/.ssh": ("yard-chief:yard-chief", 0o700),
    "/var/lib/yard-chief/.config/yard": ("yard-chief:yard-chief", 0o700),
    "/var/lib/yard-chief/.config/yard-chief": ("yard-chief:yard-chief", 0o700),
    "/var/lib/yard-desk": ("root:root", 0o755),
    "/var/lib/yard-desk/notes": ("yard-chief:yard-chief", 0o700),
    "/usr/local/libexec": ("root:root", 0o755),
    "/usr/local/libexec/yard": ("root:root", 0o755),
    "/etc/sudoers.d": ("root:root", 0o750),
    "/var/lib/yard": ("yard:yard", 0o700),
    "/var/lib/yard-worker": ("yard-worker:yard-worker", 0o750),
    "/var/lib/yard-lane": ("yard-lane:yard-worker", 0o710),
    **{f"/var/lib/yard/{name}": ("yard:yard", 0o750)
       for name in ("clones", "worktrees", "jobs", "tmp")},
    **{f"/var/lib/yard-lane/{name}": ("yard-lane:yard-lane", 0o700)
       for name in ("clones", "worktrees", "jobs", "tmp")},
    "/var/lib/yard-review": ("yard-review:yard-review", 0o750),
    "/var/lib/yard-review-run": ("yard-review-run:yard-review", 0o700),
    **{f"/var/lib/yard-review-run/{name}": ("yard-review-run:yard-review", 0o700)
       for name in ("clones", "worktrees", "jobs", "tmp")},
    "/srv/backup/yard": ("yard:yard", 0o700),
    "/etc/yard": ("root:root", 0o755),
    "/etc/yard/credentials": ("root:root", 0o700),
    "/usr/local/share/yard": ("root:root", 0o755),
    "/usr/local/share/yard/briefs": ("root:root", 0o755),
    "/etc/yard/roles.d": ("yard:yard-clients", 0o2750),
    "/etc/yard/repos.d": ("yard:yard-clients", 0o2750),
    "/etc/systemd/system/yardd.service.d": ("root:root", 0o755),
}
# Each file of /etc/yard: where the release has it, and its group.
CONFIGS = {
    "roles.d/chief.toml": ("setup/chief.toml", "yard-clients"),
    "roles.d/chief.md": ("starter/chief.md", "yard-clients"),
    "yard.toml": ("setup/yard.toml", "yard-clients"),
    "yard.toml.good": ("setup/yard.toml", "yard-clients"),
    "worker.toml": ("setup/worker.toml", "yard-worker"),
    "review-worker.toml": ("setup/review-worker.toml", "yard-review"),
    "authority.md": ("starter/authority.md", "yard-clients"),
    "auto-mode.json": ("starter/auto-mode.json", "yard-clients"),
}
UNITS = ("yardd.service", "yardd.service.d/socket-group.conf", "yard-lanes.slice",
         "yard-runner.service", "yard-worker.service",
         "yard-review-runner.service", "yard-review-worker.service")
SERVICES = ("yardd.service", "yard-runner.service", "yard-worker.service",
            "yard-review-runner.service", "yard-review-worker.service")
TOKEN = "/var/lib/yard-worker/worker.token"
REVIEW_TOKEN = "/var/lib/yard-review/review.token"

# Stands for deploy/install-update-helper.sh, which has tests of its own.
INSTALLER = r'''#!/bin/sh
set -eu
[ "$*" = "yardd aakshintala/yard" ]
R=$YARD_SETUP_TEST_ROOT
echo "install-update-helper.sh $*" >>"$FAKE_LOG"
mkdir -p "$R/usr/local/sbin"
cp "$(dirname "$0")/yard-update.py" "$R/usr/local/sbin/yard-update"
chmod 755 "$R/usr/local/sbin/yard-update"
[ -f "$R/etc/yard-update.json" ] || echo '{}' >"$R/etc/yard-update.json"
for service in yardd yard-runner yard-worker yard-review-runner yard-review-worker; do
  mkdir -p "$R/etc/systemd/system/$service.service.d"
  : >"$R/etc/systemd/system/$service.service.d/yard-update.conf"
done
for unit in yard-update-boot.service yard-update.service yard-update.path; do
  : >"$R/etc/systemd/system/$unit"
done
systemctl daemon-reload
systemctl enable yard-update-boot.service yard-update.path
systemctl restart yard-update.path
'''


def program(commit, note=""):
    return (f"#!/bin/sh\n# {note}\n[ \"$1\" = --version ] || exec \"$FAKE_YARD\" \"$@\"\n"
            f"echo 'yard 0.1.0+{commit}'\n")


@unittest.skipUnless(sys.platform == "linux", "yard-setup is for Linux")
class SetupTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(os.path.realpath(temp.name))
        old_mask = os.umask(0o022)
        self.addCleanup(os.umask, old_mask)
        self.fakes = self.temp / "fakes"
        self.fakes.mkdir()
        for name in FAKES:
            (self.fakes / name).write_text(f"#!{sys.executable} -IS\n{FAKE}")
            (self.fakes / name).chmod(0o755)
        self.root = self.temp / "root"
        for path in ("etc/systemd/system", "var/lib", "usr/local/bin", "usr/local/share",
                     "srv"):
            (self.root / path).mkdir(parents=True)
        self.store = self.temp / "store.json"
        self.store.write_text(json.dumps(
            {"users": {}, "groups": [], "owners": {}, "packages": ["python3"],
             "enabled": [], "active": [], "tokens": [], "issued": 0,
             "trust_on": False}))
        self.log = self.temp / "log"
        self.log.write_text("")
        self.release = self.temp / "release"
        (self.release / "briefs").mkdir(parents=True)
        for name in ("yard", "yardd"):
            (self.release / name).write_text(program("aaaa", name))
            (self.release / name).chmod(0o755)
        for name in ("build.md", "review.md"):
            (self.release / "briefs" / name).write_text(f"{name}\n")
        for folder in ("setup", "starter", "systemd"):
            shutil.copytree(HERE.parent / folder, self.release / "deploy" / folder,
                            ignore=shutil.ignore_patterns("test_*.py", "__pycache__"))
        shutil.copy(HERE.parent / "INSTALL.md", self.release / "deploy/INSTALL.md")
        (self.release / "deploy/install-update-helper.sh").write_text(INSTALLER)
        (self.release / "deploy/yard-update.py").write_text("#!/bin/sh\nexit 0\n")
        (self.release / "tools").mkdir()
        (self.release / "tools/claude").write_text("tool\n")

    def run_setup(self, *args, **env):
        args = args or ("base", str(self.release))
        return subprocess.run(
            ["sh", str(SCRIPT), *args], stdin=subprocess.DEVNULL,
            capture_output=True, text=True, cwd=self.temp,
            env={"PATH": f"{self.fakes}:/usr/bin:/bin", "YARD_SETUP_TEST_ROOT": str(self.root),
                 "FAKE_STORE": str(self.store), "FAKE_LOG": str(self.log),
                 "FAKE_YARD": str(self.fakes / "yard-cli"), "SUDO_USER": "person", **env})

    def base(self, **env):
        result = self.run_setup(**env)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def data(self):
        return json.loads(self.store.read_text())

    def set_data(self, **values):
        self.store.write_text(json.dumps({**self.data(), **values}))

    def path(self, name):
        return self.root / name.lstrip("/")

    def owner(self, name):
        found = os.lstat(self.path(name))
        return (self.data()["owners"].get(str(found.st_ino), "root:root"),
                stat.S_IMODE(found.st_mode))

    def snapshot(self):
        """Every file, mode and content, and every account and owner command."""
        files = {}
        for path in sorted(self.root.rglob("*")):
            found = path.lstat()
            content = (hashlib.sha256(path.read_bytes()).hexdigest()
                       if stat.S_ISREG(found.st_mode) else None)
            files[str(path.relative_to(self.root))] = (
                found.st_mode, found.st_ino, content)
        return files, self.data(), self.log.read_text()

    def assert_installed(self):
        for name, wanted in FOLDERS.items():
            self.assertEqual(self.owner(name), wanted, name)
        users = self.data()["users"]
        self.assertEqual(
            {name: (user["home"], sorted(user["groups"])) for name, user in users.items()},
            {"yard": ("/var/lib/yard", ["yard-clients", "yard-worker"]),
             "yard-worker": ("/var/lib/yard-worker", ["yard-clients"]),
             "yard-lane": ("/var/lib/yard-lane", ["yard-clients"]),
             "yard-chief": ("/var/lib/yard-chief", ["yard-clients"]),
             "yard-review": ("/var/lib/yard-review", ["yard-clients"]),
             "yard-review-run": ("/var/lib/yard-review-run", [])})
        self.assertIn("yard-clients", self.data()["groups"])
        self.assertIn('useradd --system --user-group --create-home --home-dir /var/lib/yard-chief --shell /usr/sbin/nologin yard-chief', self.log.read_text())
        self.assertEqual(self.owner('/var/lib/yard-desk/CLAUDE.md'), ('root:root', 0o644))
        self.assertEqual(self.owner('/var/lib/yard-desk/AGENTS.md'), ('root:root', 0o644))
        self.assertLessEqual(set(PACKAGES), set(self.data()["packages"]))
        for name in ("yard", "yardd"):
            installed = f"/usr/local/bin/{name}"
            self.assertEqual(self.path(installed).read_bytes(),
                             (self.release / name).read_bytes())
            self.assertEqual(self.owner(installed), ("root:root", 0o755))
        for name in ("build.md", "review.md"):
            installed = f"/usr/local/share/yard/briefs/{name}"
            self.assertEqual(self.path(installed).read_text(), f"{name}\n")
            self.assertEqual(self.owner(installed), ("root:root", 0o644))
        self.assertTrue(self.path("/var/lib/systemd/linger/yard-lane").exists())
        for user in ("yard", "yard-worker", "yard-lane"):
            config = self.path(f"/var/lib/{user}/.gitconfig").read_text()
            self.assertIn("name = yard\n", config)
            self.assertIn("email = yard@localhost\n", config)
        self.assertEqual(list(self.path("/etc/yard/credentials").iterdir()), [])
        for name, (source, group) in CONFIGS.items():
            installed = f"/etc/yard/{name}"
            self.assertEqual(self.path(installed).read_bytes(),
                             (self.release / "deploy" / source).read_bytes(), name)
            self.assertEqual(self.owner(installed), (f"root:{group}", 0o640), name)
        for name in UNITS:
            installed = f"/etc/systemd/system/{name}"
            self.assertEqual(self.path(installed).read_bytes(),
                             (self.release / "deploy/systemd" / name).read_bytes())
            self.assertEqual(self.owner(installed), ("root:root", 0o644))
        for name in SERVICES:
            self.assertIn(name, self.data()["enabled"])
            self.assertIn(name, self.data()["active"])
        self.assertEqual(self.owner('/var/lib/yard-chief/.config/yard/token'), ('yard-chief:yard-chief', 0o600))
        self.assertEqual(self.owner('/etc/sudoers.d/yard-chief'), ('root:root', 0o440))
        self.assertEqual(self.path('/etc/sudoers.d/yard-chief').read_text(),
                         'Defaults:person use_pty\nperson ALL=(yard-chief) NOPASSWD: /usr/local/libexec/yard/chief-session\n')
        for identity, user, token in (("worker:home", "yard-worker", TOKEN),
                                      ("worker:review", "yard-review", REVIEW_TOKEN)):
            self.assertEqual(self.owner(token), (f"{user}:{user}", 0o400))
            self.assertIn([identity, self.path(token).read_text().strip()], self.data()["tokens"])
        self.assertTrue(self.data()["trust_on"])
        self.assertTrue(self.path("/usr/local/sbin/yard-update").exists())
        for name in ("yard-update-boot.service", "yard-update.path"):
            self.assertIn(name, self.data()["enabled"])
        self.assertIn("yard-update.path", self.data()["active"])
        self.assertTrue(self.data()["paused"])
        self.assertEqual(self.owner("/var/lib/yard-setup/spare"), ("root:root", 0o600))
        self.assertIn("fallocate -l 1G ", self.log.read_text())
        self.assertFalse(self.path("/var/lib/yard-setup/making").exists())

    def test_sudoers_directory_modes_and_owner(self):
        directory = self.path('/etc/sudoers.d')
        directory.mkdir(mode=0o750)
        self.base()
        self.assertEqual(self.owner('/etc/sudoers.d'), ('root:root', 0o750))
        directory.chmod(0o755)
        self.base()
        self.assertEqual(self.owner('/etc/sudoers.d'), ('root:root', 0o755))
        directory.chmod(0o777)
        self.assertIn('should be root:root 750 or 755', self.run_setup().stderr)
        directory.chmod(0o750)
        data = self.data()
        data['owners'][str(directory.stat().st_ino)] = 'yard:yard'
        self.store.write_text(json.dumps(data))
        self.assertIn('should be root:root 750 or 755', self.run_setup().stderr)
        directory.rename(directory.with_name('real-sudoers'))
        directory.symlink_to(directory.with_name('real-sudoers'), target_is_directory=True)
        self.assertIn('is a link', self.run_setup().stderr)

    def test_chief_token_replacement_revokes_old_without_printing_it(self):
        first = self.base()
        target = self.path('/var/lib/yard-chief/.config/yard/token')
        old = target.read_text().strip()
        result = self.run_setup('token', 'chief', FAKE_EXPECT_ROOT_CWD='1')
        self.assertEqual(result.returncode, 0, result.stderr)
        new = target.read_text().strip()
        self.assertNotEqual(old, new)
        self.assertEqual(self.data()['chief_tokens'], [new])
        self.assertNotIn(old, first + result.stdout + result.stderr + self.log.read_text())
        self.assertNotIn(new, result.stdout + result.stderr + self.log.read_text())

    def test_chief_with_an_unlocked_password_is_refused(self):
        self.base()
        data = self.data()
        data['users']['yard-chief']['password'] = 'hash'
        self.store.write_text(json.dumps(data))
        self.refused('yard-chief must have a locked password')

    def test_chief_with_unexpected_groups_is_refused(self):
        self.base()
        for group in ('yard-review', 'adm', 'root', 'sudo', 'unrelated'):
            with self.subTest(group=group):
                data = self.data()
                data['users']['yard-chief']['groups'].append(group)
                self.store.write_text(json.dumps(data))
                self.refused('yard-chief belongs to an unexpected group', group)
                data['users']['yard-chief']['groups'].remove(group)
                self.store.write_text(json.dumps(data))
        self.base()

    def test_an_existing_other_chief_is_refused_before_changes(self):
        self.base()
        other = self.path('/etc/yard/roles.d/other.toml')
        other.write_text('chief = true\nactivations = false\n')
        self.refused('chief already exists as other')

    def test_base_without_tomllib(self):
        (self.temp / 'sitecustomize.py').write_text(
            'import builtins\n'
            '_import = builtins.__import__\n'
            'def blocked(name, *args, **kwargs):\n'
            '    if name == "tomllib":\n'
            '        raise ModuleNotFoundError("No module named tomllib")\n'
            '    return _import(name, *args, **kwargs)\n'
            'builtins.__import__ = blocked\n'
        )
        self.base(PYTHONPATH=str(self.temp))
        self.base(PYTHONPATH=str(self.temp))
        other = self.path('/etc/yard/roles.d/other.toml')
        other.write_text('chief = true\nactivations = false\n')
        self.refused('chief already exists as other', PYTHONPATH=str(self.temp))
        other.write_text('chief = [\n')
        self.refused('invalid role configuration', PYTHONPATH=str(self.temp))
        other.unlink()
        other.mkdir()
        self.refused('invalid role configuration', PYTHONPATH=str(self.temp))
        other.rmdir()
        other.symlink_to('missing.toml')
        self.refused('invalid role configuration', PYTHONPATH=str(self.temp))

    def test_first_run_installs_and_second_changes_nothing(self):
        out = self.base()
        self.assert_installed()
        self.assertIn("Launching is paused", out)
        log = self.log.read_text()
        self.assertNotIn("secret-", out + log)
        order = [log.index(line) for line in (
            "enable --now yardd.service", "pause --reason", "token issue --identity worker:home",
            "enable --now yard-runner.service", "enable --now yard-worker.service",
            "review trust-on", "token issue --identity worker:review",
            "enable --now yard-review-runner.service",
            "enable --now yard-review-worker.service", "install-update-helper.sh", "fallocate")]
        self.assertEqual(order, sorted(order))
        self.assertIn("apt-get install -y -f git curl zstd\n", self.log.read_text())
        # The snapshot has the log, with each trust-on and token issue.
        before = self.snapshot()
        again = self.base()
        self.assertEqual(self.snapshot(), before)
        self.assertNotIn("[done]", again)
        self.assertIn("[already done] account yard\n", again)

    def test_tool_in_the_folder_is_installed(self):
        self.base()
        self.assertEqual(self.path("/usr/local/bin/claude").read_text(), "tool\n")
        self.assertEqual(self.owner("/usr/local/bin/claude"), ("root:root", 0o755))

    def test_git_identity_already_set_is_kept(self):
        self.base()
        config = self.path("/var/lib/yard/.gitconfig")
        config.write_text("[user]\n\tname = mine\n\temail = mine@example.com\n")
        self.base()
        self.assertIn("name = mine", config.read_text())

    def killed_then_finishes(self, kill, code=-signal.SIGKILL):
        """`code` is None where the fake kills a shell below the script."""
        result = self.run_setup(FAKE_KILL=kill)
        if code is None:
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        else:
            self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        self.base()
        self.assert_installed()
        before = self.snapshot()
        self.base()
        self.assertEqual(self.snapshot(), before)

    def test_killed_in_5a(self):
        self.killed_then_finishes("apt-get:zstd")

    def test_killed_while_git_writes_an_identity(self):
        self.killed_then_finishes("runuser:yard@localhost")

    def test_a_lock_that_is_not_from_a_stopped_run_is_left(self):
        self.base()
        self.path("/var/lib/yard/.gitconfig").unlink()
        lock = self.path("/var/lib/yard/.gitconfig.lock")
        lock.write_text("")
        self.assertNotEqual(self.run_setup().returncode, 0)
        self.assertTrue(lock.exists())

    def test_killed_between_useradd_and_the_home_mode(self):
        self.killed_then_finishes("useradd:yard-lane")

    def test_killed_at_the_owner_of_a_home(self):
        self.killed_then_finishes("chown:/var/lib/yard")

    def test_killed_between_mkdir_and_the_owner(self):
        self.killed_then_finishes("chown:/srv/backup/yard")

    def test_killed_at_the_rename_in_5c(self):
        self.killed_then_finishes("mv:/usr/local/bin/yardd")

    def test_killed_in_5d(self):
        self.killed_then_finishes("mv:/etc/yard/worker.toml")

    def test_killed_at_the_owner_of_roles_d(self):
        self.killed_then_finishes("chown:/etc/yard/roles.d")

    def test_killed_before_yardd_starts(self):
        self.killed_then_finishes("systemctl:--now yardd.service")

    def test_killed_before_the_good_copy(self):
        self.killed_then_finishes("mv:/etc/yard/yard.toml.good")

    def test_killed_at_the_pause(self):
        self.killed_then_finishes("runuser:waiting for the first repo", code=None)

    def test_a_later_run_leaves_a_resumed_yard_resumed(self):
        self.assertIn("Launching is paused.", self.base())
        self.set_data(paused=False)
        self.assertIn("Launching is on.", self.base())
        self.assertFalse(self.data()["paused"])

    def test_killed_while_replacing_a_dead_token(self):
        self.base()
        self.set_data(tokens=[])
        # yardd has issued the new one; the file still holds the old.
        self.killed_then_finishes("mv:/yard-worker/worker.token", code=None)

    def test_no_tool_in_the_folder_or_installed_is_refused(self):
        (self.release / "tools/claude").unlink()
        self.refused("tools/claude", "not installed")

    def test_a_tool_already_installed_is_enough(self):
        (self.release / "tools/claude").unlink()
        installed = self.path("/usr/local/bin/claude")
        installed.write_text("tool\n")
        installed.chmod(0o755)
        self.assertIn("[already done] the agent tool claude\n", self.base())

    def test_killed_before_the_token_is_issued(self):
        self.killed_then_finishes("runuser:--identity worker:home", code=None)

    def test_killed_before_the_token_is_written(self):
        self.killed_then_finishes("mv:/yard-worker/worker.token", code=None)

    def test_status_and_base_go_by_yardds_own_trust(self):
        # Stopped the moment trust-on took effect, or turned on by hand: no
        # review worker yet, and nothing of this script's has recorded it.
        killed = self.run_setup(FAKE_KILL="runuser:review trust-on")
        self.assertNotEqual(killed.returncode, 0)
        self.assertIn("Review trust: off\n", self.run_setup("status").stdout)
        self.set_data(trust_on=True)
        self.assertNotIn("yard-review-worker.service", self.data()["active"])
        self.assertIn("Review trust: on\n", self.run_setup("status").stdout)
        self.base()
        self.assert_installed()
        # A backup from before trust, restored under the same setup folder.
        tokens = [token for token in self.data()["tokens"] if token[0] != "worker:review"]
        self.set_data(trust_on=False, tokens=tokens)
        self.assertIn("Review trust: off\n", self.run_setup("status").stdout)
        self.base()
        self.assert_installed()
        self.assertIn("Review trust: on\n", self.run_setup("status").stdout)
        self.set_data(no_answer=True)
        self.assertIn("Review trust: unknown\n", self.run_setup("status").stdout)

    def test_trust_that_is_refused_stops_before_the_review_token(self):
        self.set_data(trust_refused=True)
        result = self.run_setup()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("refused: not now", result.stderr)
        self.assertEqual(self.data()["issued"], 1)
        self.assertIn("Review trust: off\n", self.run_setup("status").stdout)

    def test_killed_before_the_worker_starts(self):
        self.killed_then_finishes("systemctl:--now yard-worker.service")

    def test_killed_in_5f(self):
        self.killed_then_finishes("systemctl:restart yard-update.path", code=None)

    def test_killed_at_the_spare_file(self):
        self.killed_then_finishes("fallocate:spare.new")

    def test_config_already_there_is_kept_and_a_missing_file_written(self):
        self.base()
        self.path("/etc/yard/authority.md").write_text("mine\n")
        config = self.path("/etc/yard/yard.toml")
        edited = config.read_text() + "\n# mine\n"
        config.write_text(edited)
        self.path("/etc/yard/worker.toml").unlink()
        out = self.base()
        self.assertEqual(config.read_text(), edited)
        self.assertEqual(self.path("/etc/yard/authority.md").read_text(), "mine\n")
        self.assertNotEqual(self.path("/etc/yard/yard.toml.good").read_text(), edited)
        self.assertIn("[done] /etc/yard/worker.toml\n", out)
        self.assertEqual(self.path("/etc/yard/worker.toml").read_bytes(),
                         (self.release / "deploy/setup/worker.toml").read_bytes())

    def test_config_with_another_owner_or_mode_stops_by_name(self):
        self.base()
        self.path("/etc/yard/worker.toml").chmod(0o644)
        self.refused("/etc/yard/worker.toml", "644")

    def test_a_token_that_is_no_longer_live_is_replaced(self):
        self.base()
        self.set_data(tokens=[])
        out = self.base()
        self.assertEqual(self.path(TOKEN).read_text(), "secret-3\n")
        self.assertIn("systemctl try-restart yard-worker.service", self.log.read_text())
        self.assertNotIn("secret-", out + self.log.read_text())

    def test_a_damaged_update_helper_is_installed_again_and_keeps_its_config(self):
        self.base()
        self.path("/etc/yard-update.json").write_text("mine\n")
        self.path("/usr/local/sbin/yard-update").write_text("damaged\n")
        out = self.base()
        self.assertIn("[done] the update helper\n", out)
        self.assertEqual(self.path("/etc/yard-update.json").read_text(), "mine\n")

    def test_yardd_that_does_not_answer_stops_before_the_good_copy(self):
        self.set_data(no_answer=True)
        result = self.run_setup()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("yardd does not answer", result.stderr)
        self.assertFalse(self.path("/etc/yard/yard.toml.good").exists())
        self.assertEqual(self.data()["issued"], 0)

    def test_a_worker_that_does_not_connect_or_a_failed_doctor_stops(self):
        for fault, words in (("no_worker", "worker is not connected"),
                             ("doctor_fails", "yard doctor failed")):
            with self.subTest(fault):
                self.set_data(**{fault: True})
                result = self.run_setup()
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn(words, result.stderr)
                self.assertFalse(self.path("/usr/local/sbin/yard-update").exists())
                self.set_data(**{fault: False})
        self.base()
        self.assert_installed()

    def test_login_without_a_terminal_or_as_the_chief_is_refused(self):
        result = self.run_setup('login', 'yard-chief', 'claude')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("needs the person's terminal", result.stderr)
        result = self.login_with_terminal(SUDO_USER='yard-chief')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("needs the person's terminal", result.stderr)

    def login_with_terminal(self, **overrides):
        master, slave = pty.openpty()
        try:
            return subprocess.run(
                ['sh', str(SCRIPT), 'login', 'yard-chief', 'claude'],
                stdin=slave, capture_output=True, text=True, cwd=self.temp,
                env={'PATH': f'{self.fakes}:/usr/bin:/bin',
                     'YARD_SETUP_TEST_ROOT': str(self.root), 'FAKE_STORE': str(self.store),
                     'FAKE_LOG': str(self.log), 'SUDO_USER': 'person', **overrides})
        finally:
            os.close(master)
            os.close(slave)

    def test_setup_login_runs_as_chief_and_checks_status(self):
        self.set_data(users={'yard-chief': {'group': 'yard-chief'}})
        tool = self.path('/usr/local/bin/claude')
        calls = self.temp / 'claude-calls'
        tool.write_text(f'#!/bin/sh\necho "$*:$HOME:$FAKE_USER:$PWD" >> "{calls}"\n'
                        f'if [ "$*" = "auth status" ]; then echo secret-status >&2; '
                        f'[ ! -f "{self.temp}/fail" ]; fi\n')
        tool.chmod(0o755)
        result = self.login_with_terminal()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Logged in.', result.stdout)
        self.assertNotIn('secret-status', result.stdout + result.stderr)
        self.assertEqual(calls.read_text().splitlines(),
                         [f'auth login:{self.root}/var/lib/yard-chief:yard-chief:/',
                          f'auth status:{self.root}/var/lib/yard-chief:yard-chief:/'])
        (self.temp / 'fail').touch()
        result = self.login_with_terminal()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('did not confirm login', result.stderr)
        self.assertNotIn('secret-status', result.stdout + result.stderr)
        self.assertNotIn('Logged in.', result.stdout)

    def test_a_release_without_a_deploy_file_is_refused(self):
        (self.release / "deploy/starter/authority.md").unlink()
        self.refused("no deploy/starter/authority.md")
        shutil.copy(HERE.parent / 'starter/authority.md', self.release / 'deploy/starter/authority.md')
        (self.release / 'deploy/setup/yard-setup').unlink()
        self.refused('no deploy/setup/yard-setup')

    def refused(self, *words, args=(), **env):
        """It fails, says each of `words`, and changes nothing."""
        before = self.snapshot()
        result = self.run_setup(*args, **env)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        for word in words:
            self.assertIn(word, result.stderr)
        self.assertEqual(self.snapshot(), before)

    def test_wrong_owner_stops_by_name(self):
        self.base()
        for name in ("/var/lib/yard-lane/jobs", "/usr/local/bin/yard"):
            with self.subTest(name):
                good = self.store.read_text()
                data = self.data()
                data["owners"][str(self.path(name).lstat().st_ino)] = "other:other"
                self.store.write_text(json.dumps(data))
                self.refused(name, "other:other")
                self.store.write_text(good)

    def test_wrong_mode_stops_by_name(self):
        self.base()
        for name, mode in (("/var/lib/yard-worker", 0o755), ("/etc/yard/credentials", 0o755)):
            with self.subTest(name):
                old = stat.S_IMODE(self.path(name).stat().st_mode)
                self.path(name).chmod(mode)
                self.refused(name, "755")
                self.path(name).chmod(old)

    def test_account_with_another_home_stops_by_name(self):
        self.base()
        data = self.data()
        data["users"]["yard-worker"]["home"] = "/home/someone"
        self.store.write_text(json.dumps(data))
        self.refused("account yard-worker", "/home/someone")

    def test_folder_there_before_its_account_is_refused(self):
        self.path("/var/lib/yard").mkdir()
        result = self.run_setup()
        self.assertEqual(result.returncode, 1)
        self.assertIn("/var/lib/yard is there", result.stderr)
        self.assertEqual(self.data()["users"], {})

    def test_hand_made_install_is_refused(self):
        self.path("/etc/yard").mkdir()
        self.path("/etc/yard/yard.toml").write_text("mine\n")
        self.refused("by hand")

    def test_non_root_is_refused(self):
        self.refused("run it as root", FAKE_UID="1000")

    def test_other_subcommands_are_refused_by_name(self):
        self.refused("no subcommand upgrade", args=("upgrade",))
        self.refused("unsupported account other", args=("login", "other", "claude"))
        self.refused("unsupported tool other", args=("login", "yard-lane", "other"))
        self.refused("requires a terminal", args=("login", "yard-lane", "claude"))
        self.refused("requires a terminal", args=("login", "yard-review-run", "claude"))
        self.refused("usage", args=("status", "--bad"))

    def claude_fake(self):
        tool = self.path("/usr/local/bin/claude")
        tool.write_text(f'''#!{sys.executable}
import json, os, sys
user = os.environ["FAKE_USER"]
assert os.environ["HOME"] == os.environ["YARD_SETUP_TEST_ROOT"] + "/var/lib/" + user
data = json.load(open(os.environ["FAKE_STORE"]))
if sys.argv[1:] == ["auth", "status"]:
    print("secret status output")
    sys.exit(user not in data.get("logged_in", []))
assert sys.argv[1:] == ["auth", "login"]
print("Interactive login")
sys.exit(data.get("login_fails", False))
''')
        tool.chmod(0o755)

    def terminal_login(self, account="yard-lane", **env):
        master, slave = pty.openpty()
        try:
            return subprocess.run(
                ["sh", str(SCRIPT), "login", account, "claude"],
                stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                cwd=self.temp, env={"PATH": f"{self.fakes}:/usr/bin:/bin",
                "YARD_SETUP_TEST_ROOT": str(self.root), "FAKE_STORE": str(self.store),
                "FAKE_LOG": str(self.log), **env})
        finally:
            os.close(master)
            os.close(slave)

    def test_status_checks_fresh_state_and_json_without_secrets(self):
        self.base()
        self.claude_fake()
        # The reviews need a login of their own.
        self.set_data(logged_in=["yard-lane"])
        self.assertIn("[ask] 2 The lanes", self.run_setup("status").stdout)
        self.set_data(logged_in=["yard-lane", "yard-review-run"])
        result = self.run_setup("status", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["review_trust"], "on")
        steps = json.loads(result.stdout)["steps"]
        self.assertEqual([step["status"] for step in steps], ["done", "done"] + ["not built"] * 7)
        self.assertNotIn("secret", result.stdout)
        self.set_data(no_worker=True, logged_in=[])
        text = self.run_setup("status").stdout
        self.assertIn("[ask] 1 Yard runs", text)
        self.assertIn("[ask] 2 The lanes", text)
        self.assertIn("Review trust: on\n", text)
        self.set_data(no_worker=False, bad_config=True)
        self.assertIn("[ask] 1 Yard runs", self.run_setup("status").stdout)
        unprivileged = self.run_setup("status", "--json", FAKE_UID="1000")
        self.assertEqual(json.loads(unprivileged.stdout)["steps"][1]["status"], "inaccessible")
        self.set_data(bad_config=False, permission_denied=True)
        denied = self.run_setup("status", "--json", FAKE_UID="1000")
        self.assertEqual(json.loads(denied.stdout)["steps"][0]["status"], "inaccessible")

    def test_login_requires_verified_status_and_refuses_chief(self):
        self.base()
        self.claude_fake()
        refused = self.terminal_login(SUDO_USER="yard-chief")
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("yard-chief", refused.stderr)
        failed = self.terminal_login()
        self.assertNotEqual(failed.returncode, 0)
        self.assertNotIn("Logged in.", failed.stdout)
        self.assertNotIn("secret", failed.stdout + failed.stderr)
        self.set_data(logged_in=["yard-review-run"])
        self.assertNotEqual(self.terminal_login().returncode, 0)
        success = self.terminal_login("yard-review-run")
        self.assertEqual(success.returncode, 0, success.stderr)
        self.assertIn("Logged in.", success.stdout)
        self.assertNotIn("secret", success.stdout + success.stderr)
        self.set_data(logged_in=["yard-lane"])
        self.assertEqual(self.terminal_login().returncode, 0)
        self.set_data(login_fails=True)
        self.assertNotEqual(self.terminal_login().returncode, 0)

    def test_another_commit_installed_is_refused(self):
        self.base()
        (self.release / "yard").write_text(program("bbbb"))
        self.refused("aaaa", "bbbb")

    def test_missing_and_damaged_programs_are_put_back(self):
        self.base()
        self.path("/usr/local/bin/yard").write_text("damaged\n")
        self.path("/usr/local/bin/yardd").unlink()
        self.path("/usr/local/share/yard/briefs/build.md").write_text("damaged\n")
        self.base()
        self.assert_installed()


def load_tests(loader, tests, pattern):
    """Partition discovery into stable, exhaustive parts for nextest."""
    part = os.environ.get("YARD_SETUP_TEST_PART")
    if part is None:
        return tests
    cases = []

    def collect(suite):
        for test in suite:
            if isinstance(test, unittest.TestSuite):
                collect(test)
            else:
                cases.append(test)

    collect(tests)
    cases.sort(key=lambda case: case.id())
    declared = os.environ["YARD_SETUP_TEST_PARTS"].split(",")
    assert declared == [str(index) for index in range(24)], "missing setup part"
    parts = [cases[index::len(declared)] for index in range(len(declared))]
    assert all(parts), "each setup part must contain a case"
    assert sorted(case.id() for group in parts for case in group) == [
        case.id() for case in cases
    ], "every discovered case must belong to exactly one part"
    index = int(part)
    assert 0 <= index < len(parts), "unknown setup part"
    return unittest.TestSuite(parts[index])


if __name__ == "__main__":
    unittest.main()
