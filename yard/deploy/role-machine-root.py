"""The half of role-machine.py that runs as root, one call at a time.

role-machine.py sends this file with each call, over the administrator's own
SSH and sudo for the other machine and over sudo alone for yardd's. Nothing of
it stays installed. It runs on the system's python3, which is 3.9 on a Mac.

`serve(call, machine)` answers one call. Each operation that changes something
can be repeated: it looks at what is there and does only the rest.
"""
import datetime
import grp
import hashlib
import json
import os
from pathlib import Path
import plistlib
import pwd
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import types
from xml.parsers.expat import ExpatError

WORKER = "yard-worker"
BIN = "/usr/local/bin"
ROLE_PATH = "/usr/local/bin:/usr/bin:/bin"
ROOT_PATH = "/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# Where each tool keeps its sign-in in a home, as docs/design/identities/unix-users.md
# ("Logins") has it, and the file of keys a role's tools read.
SIGN_INS = (".claude/.credentials.json", ".codex/auth.json", ".fiber/credentials", ".pi/agent/auth.json",
            ".grok/auth.json", ".gemini/antigravity-cli/antigravity-oauth-token-unified",
            ".config/yard/harness.env")
# What of harness.env `sign-in` writes: the token Claude Code reads, and the day
# it came here. src/worker/runner/role/sign_in.rs reads both.
TOKEN, MADE = "CLAUDE_CODE_OAUTH_TOKEN", "YARD_CLAUDE_SIGN_IN_MADE"
# Puts what it is given on stdin in the file, in one step, and keeps the file's
# other lines. It runs as the role: a link in its home reaches nothing of root's.
KEEP = r"""umask 077
folder=$1/.config/yard file=$1/.config/yard/harness.env
mkdir -p "$folder" || exit 1
if [ -d "$file" ]; then echo "$file is a folder"; exit 1; fi
new=$(mktemp "$folder/.harness.env.XXXXXX") || exit 1
trap 'rm -f "$new"' EXIT
if [ -f "$file" ]; then
  grep -v -e '^%s=' -e '^%s=' "$file" > "$new" || [ $? = 1 ] || exit 1
fi
cat >> "$new" && mv -f "$new" "$file"
""" % (TOKEN, MADE)
# Runs a command with the token in the file, if there is one. It is read by the
# role itself, so it is in no argument and not in what comes back.
WITH_TOKEN = r"""token=$(sed -n 's/^%s=//p' "$1" 2>/dev/null | tail -n 1)
if [ -n "$token" ]; then %s=$token; export %s; fi
shift
exec "$@"
""" % (TOKEN, TOKEN, TOKEN)
CHILDREN = ("jobs", "tmp", "session", "clones", "worktrees")
# The sections of INSTALL.md that say how to set right what a check refuses.
WORKER_GUIDE = {"linux": 'A lane host with `yardd` elsewhere', "darwin": "11. The Mac as a lane host"}
ROLE_GUIDE = "A new target machine's role account"


class Machine:
    """The real machine. The tests put a fake in its place."""
    platform = sys.platform

    def path(self, name):
        return Path(name)

    def real(self, name):
        return os.path.realpath(name)

    def run(self, argv, env=None, user=None, cwd="/", timeout=900, given=None):
        """The exit code and what was printed; code 127 for no such program.
        `given` is what it reads on stdin."""
        who = {}
        if user:
            who = dict(user=user.pw_uid, group=user.pw_gid, extra_groups=[])
        try:
            done = subprocess.run(argv, cwd=cwd, env=env or {"PATH": ROOT_PATH}, text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout,
                                  **(dict(stdin=subprocess.DEVNULL) if given is None else dict(input=given)),
                                  **who)
        except FileNotFoundError as error:
            return 127, str(error)
        except subprocess.TimeoutExpired:
            return 124, "no answer after %s seconds" % timeout
        return done.returncode, done.stdout

    def users(self):
        return pwd.getpwall()

    def user(self, name):
        try:
            return pwd.getpwnam(name)
        except KeyError:
            return None

    def group(self, name):
        try:
            return grp.getgrnam(name)
        except KeyError:
            return None

    def stat(self, name):
        return os.lstat(name)

    def own(self, name, uid, gid):
        os.chown(name, uid, gid)

    def provisioning(self, source):
        """provision-role.py's own functions, from its text."""
        module = types.ModuleType("provision_role")
        exec(compile(source, "provision-role.py", "exec"), module.__dict__)
        return module

    def sleep(self, seconds):
        time.sleep(seconds)

    def today(self):
        return datetime.datetime.now(datetime.timezone.utc).date()


class Refused(Exception):
    """Something this command will not do. Its text is for the administrator."""


class Places:
    """Where one role's parts are on this machine, as provision-role.py has them."""

    def __init__(self, platform, role=""):
        mac = platform == "darwin"
        self.base = "/Library/Yard" if mac else "/var/lib"
        self.etc = "/Library/Yard/config" if mac else "/etc/yard"
        self.runtime = "/Library/Yard/run" if mac else "/run"
        self.account = "yard-role-" + role
        self.home = self.base + "/" + self.account
        self.policy = self.etc + "/target-policy-" + role
        self.config = self.etc + "/target-role-" + role + ".toml"
        self.mapping = self.etc + "/target-role-" + role + ".json"
        self.socket_dir = self.runtime + "/" + self.account
        self.socket = self.socket_dir + "/runner.sock"
        self.label = "com.yard.target-role." + role
        self.plist = "/Library/LaunchDaemons/" + self.label + ".plist" if mac else None
        self.unit = "yard-target-role-runner@" + role
        # This command's own folders.
        self.notes = self.etc + "/role-machine"
        self.note = self.notes + "/" + role + ".json"
        # The Claude sign-in every role here uses. Not *.json: those are notes.
        self.sign_in = self.notes + "/claude-sign-in"
        self.check = self.etc + "/role-check"
        self.canaries = self.etc + "/role-canaries"
        # Every place INSTALL.md names for a role's runner settings, on either
        # system and for either kind of role runner.
        self.settings = [folder + kind + role + ".toml" for folder in ("/etc/yard", "/Library/Yard/config")
                         for kind in ("/target-role-", "/role-")]


def top_level(text, key):
    """A top-level string of a TOML file. This python may have no TOML reader."""
    for line in text.splitlines():
        if line.lstrip().startswith("["):
            return None
        found = re.match(r"""\s*%s\s*=\s*(?:"([^"\\]*)"|'([^']*)')\s*(?:#.*)?$""" % re.escape(key), line)
        if found:
            return found.group(1) if found.group(1) is not None else found.group(2)
    return None


class Target:
    """One role on the other machine."""

    def __init__(self, machine, role, files):
        self.m, self.role, self.files = machine, role, files
        self.at = Places(machine.platform, role)
        self.mac = machine.platform == "darwin"

    # ---- What is there.

    def note(self):
        """What this command wrote before it made anything for the role."""
        path = self.m.path(self.at.note)
        return json.loads(path.read_text()) if path.exists() else None

    def write_note(self, **values):
        note = dict(self.note() or {"role": self.role}, **values)
        self.write(self.at.note, json.dumps(note) + "\n", 0o600, replace=True)

    def mapping(self):
        """The mapping provision-role.py wrote last, or None for none or half of one."""
        try:
            return json.loads(self.m.path(self.at.mapping).read_text())
        except (FileNotFoundError, ValueError):
            return None

    def record(self, kind):
        """Whether the account's user or group is recorded, whole or not."""
        if self.mac:
            folder = "/Users/" if kind == "user" else "/Groups/"
            return self.m.run(["dscl", ".", "-read", folder + self.at.account, "RecordName"])[0] == 0
        find = self.m.user if kind == "user" else self.m.group
        return find(self.at.account) is not None

    def traces(self):
        """Everything here under the role's names."""
        at = self.at
        found = [kind + " " + at.account for kind in ("user", "group") if self.record(kind)]
        places = (at.home, at.policy, at.config, at.mapping, at.socket_dir, at.plist)
        return found + [p for p in places if p and os.path.lexists(str(self.m.path(p)))]

    def state(self):
        """`new`, `partial` or `provisioned`. What this command did not make is refused."""
        note, mapping, traces = self.note(), self.mapping(), self.traces()
        if not traces:
            return "new"
        self.made_here(note, mapping, traces)
        if note.get("removing"):
            raise Refused("`remove` took role %s off this machine and kept the account %s and its files; "
                          "delete them with `remove ... --delete-files --confirm`, then add the role again"
                          % (self.role, self.at.account))
        if mapping is None:
            return "partial"
        user = self.m.user(self.at.account)
        if user is None or user.pw_uid != mapping["uid"]:
            raise Refused("the account %s is not the one its mapping names" % self.at.account)
        return "provisioned"

    def made_here(self, note, mapping, traces):
        if note is None or not (mapping is None or self.at.canaries + "/store" in mapping["protected"]):
            raise Refused("role %s is already on this machine and this command did not make it (%s); "
                          "it is never adopted" % (self.role, ", ".join(traces)))

    def outward(self, name):
        """Whether an account of no shared group could read `name`."""
        path = Path(name)
        bits = [self.m.stat(str(self.m.path(part))).st_mode for part in path.parents]
        return bool(self.m.stat(str(self.m.path(path))).st_mode & 0o004) and all(b & 0o001 for b in bits)

    def protected(self):
        """What the role must not read, from what this machine has."""
        m, at = self.m, self.at
        homes, roles = ["/var/root" if self.mac else "/root"], []
        for user in m.users():
            person = user.pw_dir.startswith("/Users/") if self.mac else 1000 <= user.pw_uid < 65534
            if self.mac and user.pw_dir.startswith(("/Users/Shared", "/Users/Guest", "/Users/.")):
                person = False
            if user.pw_name.startswith("yard-role-"):
                if user.pw_name != at.account:
                    roles.append(user.pw_dir)
            elif person or user.pw_name in (WORKER, "yard-lane"):
                homes.append(user.pw_dir)
        def there(names):
            real = [m.real(n) for n in names if n not in ("", "/") and m.path(n).is_dir()]
            return list(dict.fromkeys(real))
        keys = [at.canaries + "/key"]
        if m.path("/etc/yard/credentials").exists():
            keys.append(m.real("/etc/yard/credentials"))
        return dict(homes=there(homes), roles=there(roles) or [at.canaries + "/other-role"],
                    store=at.canaries + "/store", keys=keys, tokens=[m.real(self.token_file())])

    def token_file(self):
        text = self.m.path("/etc/yard/worker.toml").read_text()
        return top_level(text, "token_file") or "/etc/yard/worker.token"

    def facts(self, host):
        """Everything that would stop `add`, found without changing anything."""
        m, at = self.m, self.at
        if m.platform not in WORKER_GUIDE:
            return dict(problems=[["only Linux and macOS are supported", ROLE_GUIDE]])
        guide, problems = WORKER_GUIDE[m.platform], []
        def no(text, section=ROLE_GUIDE):
            problems.append([text, section])
        worker = m.path("/etc/yard/worker.toml")
        if m.user(WORKER) is None or not worker.exists() or not self.worker_runs():
            no("no worker runs on this machine as %s with /etc/yard/worker.toml" % WORKER, guide)
            return dict(platform=m.platform, problems=problems)
        named = top_level(worker.read_text(), "host")
        if named != host:
            no("this machine's worker is host %r, not %r" % (named, host), guide)
        provision = m.provisioning(self.files["provision-role.py"])
        for program in ("yard", "yardd"):
            if not m.path(BIN + "/" + program).exists():
                no("%s/%s is missing: the check of the role's tool runs both programs" % (BIN, program))
        present = [BIN + "/" + p for p in ("yard", "yardd") if m.path(BIN + "/" + p).exists()]
        try:
            provision.check_command(json.dumps(["/usr/bin/python3", BIN, *present]))
        except (OSError, ValueError) as error:
            no("python3, yard and yardd must be root's and writable by nobody else: %s" % error)
        # The nearest folder there is: on a Mac this command makes the rest.
        for name in (at.base, at.etc, at.runtime):
            while not m.path(name).exists() and self.mac:
                name = os.path.dirname(name)
            try:
                provision.protected(m.path(name))
                if not m.stat(str(m.path(name))).st_mode & 0o001:
                    no("%s must let other accounts through (mode 0755)" % name)
            except (OSError, ValueError) as error:
                no("%s must be root's, no link and writable by nobody else: %s" % (name, error))
        state = None
        try:
            state = self.state()
        except Refused as refused:
            no(str(refused))
        places = self.protected()
        for name in places["homes"] + places["roles"] + places["keys"] + places["tokens"]:
            if name.startswith(at.canaries):
                continue
            try:
                if self.outward(name):
                    no("every account here can read %s: take that away first (chmod o-rwx)" % name)
            except OSError as error:
                no("%s cannot be checked: %s" % (name, error))
        mapping = self.mapping() if state == "provisioned" else None
        return dict(platform=m.platform, problems=problems, state=state,
                    account=at.account, runner=at.socket, uid=mapping and mapping["uid"])

    # ---- What `check` asks. None of it changes the machine.

    def plist(self):
        """What the role's launchd file on disk says; nothing where there is none."""
        path = self.m.path(self.at.plist) if self.mac else None
        if path is None or not path.exists():
            return {}
        try:
            return plistlib.loads(path.read_bytes())
        except (ValueError, ExpatError) as error:
            raise Refused("%s cannot be read: %s" % (self.at.plist, error))

    def settings_file(self):
        """The settings file the role's runner reads, and what of its service
        waits for a restart. A running one is asked by its own command line: a
        unit can be loaded again, or edited, and the process stays as it was."""
        def named(said):
            found = re.search(r"--config[=\s]+(\S+)", said)
            return found and found.group(1)
        if self.mac:
            said = self.m.run(["launchctl", "print", "system/" + self.at.label])[1]
            pid = re.search(r"(?m)^\s*pid = (\d+)\s*$", said)
            # A boot reads the file on disk again.
            later = named(" ".join(self.plist().get("ProgramArguments", []))) or named(said)
            loaded, edited = named(said) or later, False
        else:
            def show(what):
                return self.m.run(["systemctl", "show", "--property=" + what, "--value", self.at.unit])[1]
            pid = re.match(r"([1-9]\d*)\s*$", show("MainPID"))
            loaded = later = named(show("ExecStart"))
            edited = show("NeedDaemonReload").strip() == "yes"
        used = loaded
        if pid:
            used = named(self.m.run(["ps", "-ww", "-o", "args=", "-p", pid.group(1)])[1])
            if used is None:
                return loaded, "the command line of its running process names no settings file"
        if later != used:
            return used, "its service names %s for the next start" % (later or "none")
        return used, "its unit was edited and not loaded again" if edited else None

    def disabled(self):
        """Whether launchd was told not to start the role's service at boot.
        What `launchctl enable` or `disable` said last is over the file's own key."""
        said = self.m.run(["launchctl", "print-disabled", "system"])[1]
        found = re.search(r'"%s"\s*=>\s*(\w+)' % re.escape(self.at.label), said)
        return found.group(1) in ("disabled", "true") if found else self.plist().get("Disabled") is True

    def account_problem(self, provision, mapping):
        """What provision-role.py --check would refuse."""
        try:
            provision.protected(self.m.path(self.at.mapping))
            provision.check_account(mapping)
        except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            return str(error)
        return None

    def bundle_problem(self, provision, digest):
        """Why a session could not be started with the policy `digest` names."""
        folder, data = self.at.policy + "/" + digest, []
        try:
            for name in ("settings.json", "system.md"):
                provision.protected(self.m.path(folder + "/" + name))
                data.append(self.m.path(folder + "/" + name).read_bytes())
        except FileNotFoundError:
            return "is not installed in " + self.at.policy
        except (OSError, ValueError) as error:
            return "in %s cannot be used: %s" % (folder, error)
        return None if provision.digest(*data) == digest else "in %s is not what its digest says" % folder

    def check_works(self, command):
        """Why the role could not run its activation check, if it could not, and
        the repair where it is not another command."""
        try:
            self.m.provisioning(self.files["provision-role.py"]).check_command(json.dumps(command))
        except (OSError, ValueError) as error:
            return dict(problem=str(error), fix=None)
        user = self.m.user(self.at.account)
        for name in [a for a in command if os.path.isabs(a)] if user else ():
            runs = name == command[0]
            test = '[ -f "$1" ] && [ -x "$1" ]' if runs else '[ -r "$1" ]'
            if self.m.run(["/bin/sh", "-c", test, "sh", str(self.m.path(name))], env={"PATH": ROLE_PATH},
                          user=user, timeout=60)[0] != 0:
                return dict(problem="the role cannot %s %s" % ("run" if runs else "read", name),
                            fix="`sudo chmod %s %s`, and let the role through each folder above it (mode 0755)"
                                % ("a+rx" if runs else "a+r", name))
        return dict(problem=None, fix=None)

    def inspect(self, digest):
        """What is there for the role, for role-machine.py to compare with yard's configuration."""
        m, at = self.m, self.at
        if m.platform not in WORKER_GUIDE:
            raise Refused("only Linux and macOS are supported")
        provision, mapping = m.provisioning(self.files["provision-role.py"]), self.mapping()
        user, group, worker = m.user(at.account), m.group(at.account), m.user(WORKER)
        active, pending = self.settings_file()
        text = m.path(active).read_text() if active and m.path(active).is_file() else None
        used = m.real(str(m.path(active or at.config)))
        copies = [p for p in at.settings
                  if os.path.lexists(str(m.path(p))) and m.real(str(m.path(p))) != used]
        worker_file = m.path("/etc/yard/worker.toml")
        loaded = self.mac and m.run(["launchctl", "print", "system/" + at.label])[0] == 0
        disabled = self.mac and self.disabled()
        enable = "sudo launchctl enable system/" + at.label
        start = ("sudo launchctl bootstrap system " + at.plist if self.mac and not loaded else
                 "sudo launchctl kickstart -k system/" + at.label if self.mac else
                 "sudo systemctl enable %s && sudo systemctl restart %s" % (at.unit, at.unit))
        return dict(
            mac=self.mac, uid=user and user.pw_uid, worker_uid=worker and worker.pw_uid,
            mapping=mapping, mapping_file=at.mapping,
            account=self.account_problem(provision, mapping) if mapping else None,
            policy=self.bundle_problem(provision, digest) if digest else None,
            runs=self.runs(at.label, at.unit), listens=m.path(at.socket).exists(), socket=at.socket,
            at_boot=(not disabled if self.mac else
                     m.run(["systemctl", "is-enabled", "--quiet", at.unit])[0] == 0),
            # launchd starts no disabled service, and a running one needs no restart to be enabled.
            start=enable + " && " + start if disabled else start, enable=enable if self.mac else start,
            pending=pending, service=at.plist or at.unit,
            reload=("sudo launchctl bootout system/%s && sudo launchctl bootstrap system %s" % (at.label, at.plist)
                    if self.mac else "sudo systemctl daemon-reload && sudo systemctl restart " + at.unit),
            settings=active, expected=at.config, text=text, copies=copies,
            worker_runs=self.worker_runs(),
            worker_host=top_level(worker_file.read_text(), "host") if worker_file.exists() else None,
            member=group is not None and WORKER in group.gr_mem,
            restart_waits=bool((self.note() or {}).get("restart_worker")),
            restart_worker=("sudo launchctl kickstart -k system/dev.yard.worker" if self.mac
                            else "sudo systemctl restart " + WORKER))

    # ---- What changes the machine.

    def write(self, name, data, mode, replace=False):
        """A file of root's, whole or not there."""
        path = self.m.path(name)
        if path.exists() and not replace and path.read_text() == data:
            return
        fd, temp = tempfile.mkstemp(dir=str(path.parent), prefix=".role-machine.")
        try:
            with os.fdopen(fd, "w", encoding="utf-8", newline="") as file:
                file.write(data)
                file.flush()
                os.fsync(file.fileno())
            self.m.own(temp, 0, 0)
            os.chmod(temp, mode)
            os.replace(temp, str(path))
        except BaseException:
            os.unlink(temp)
            raise

    def folder(self, name, mode):
        path = self.m.path(name)
        if not path.exists():
            path.mkdir(mode=0o700)
            self.m.own(str(path), 0, 0)
            path.chmod(mode)

    def prepare(self):
        """The folders, canaries and tool check provisioning is given."""
        at = self.at
        if self.mac:
            for name in (at.base, at.etc, at.runtime):
                self.folder(name, 0o755)
        self.folder(at.notes, 0o700)
        note, traces = self.note(), self.traces()
        if note and note.get("removing") and not traces:  # A removal that stopped with only its note left.
            self.m.path(at.note).unlink()
            note = None
        if note is None:
            if traces:
                self.state()  # Refuses: someone made it since the first look.
            self.write_note(restart_worker=True)
        self.folder(at.canaries, 0o700)
        for name in ("store", "key", "other-role"):
            self.write(at.canaries + "/" + name, "No role may read this.\n", 0o600)
        if self.state() != "provisioned":  # A finished role keeps the version it has.
            self.install_check()

    def check_folder(self):
        """Where the tool check this call brought goes: its digest names it, so
        a role set up with another version keeps its own."""
        return self.at.check + "/" + hashlib.sha256(
            json.dumps(self.files["role-check"], sort_keys=True).encode()).hexdigest()

    def install_check(self):
        """The tool check's files, laid out as in the repo. A version is put
        there whole, in one step, and never written again."""
        final = self.m.path(self.check_folder())
        if final.exists():
            return
        self.folder(self.at.check, 0o755)
        temp = tempfile.mkdtemp(dir=str(final.parent), prefix=".role-machine.")
        try:
            self.m.own(temp, 0, 0)
            os.chmod(temp, 0o755)
            for name, text in self.files["role-check"].items():
                for parent in list(Path(name).parents)[-2::-1]:
                    self.folder(temp + "/" + str(parent), 0o755)
                self.write(temp + "/" + name, text, 0o644)
            os.rename(temp, str(final))
        except BaseException:
            shutil.rmtree(temp)
            raise

    def provision_role(self, *args):
        """Run provision-role.py as it is run by hand, from a folder that is then removed."""
        folder = tempfile.mkdtemp(prefix="role-machine.")
        try:
            os.mkdir(folder + "/systemd")
            for name in ("provision-role.py", "systemd/yard-target-role-runner@.service",
                         "settings.json", "system.md"):
                Path(folder, name).write_text(self.files[name], encoding="utf-8")
            code, said = self.m.run(["/usr/bin/python3", "-I", folder + "/provision-role.py",
                                     *[a.replace("{}", folder) for a in args]])
        finally:
            shutil.rmtree(folder)
        if code != 0:
            raise Refused(said.strip() or "provision-role.py failed")
        return said

    def provision(self):
        """The account, its policy, its configuration and its service."""
        at, policy = self.at, ("--settings", "{}/settings.json", "--system", "{}/system.md")
        state = self.state()
        if state == "partial":
            self.clear()
        if state == "provisioned":
            group = self.m.group(at.account)
            if group is None or WORKER not in group.gr_mem:
                self.write_note(restart_worker=True)
            self.provision_role("--install-policy", at.mapping, *policy)
            self.provision_role("--install-service", at.mapping)
        else:
            self.write_note(restart_worker=True)
            places = self.protected()
            named = [("--owner-home", v) for v in places["homes"]]
            named += [("--other-role-home", v) for v in places["roles"]]
            named += [("--key", v) for v in places["keys"]]
            named += [("--worker-token", v) for v in places["tokens"]]
            check = ["/usr/bin/python3", "-I", self.check_folder() + "/eval/canary.py",
                     "role", "--program-dir", BIN]
            self.provision_role("--role", self.role, "--service-user", WORKER,
                                *[part for pair in named for part in pair],
                                "--store", places["store"], *policy,
                                "--activation-check", json.dumps(check))
        mapping = self.mapping()
        digest = self.m.provisioning(self.files["provision-role.py"]).digest(
            self.files["settings.json"].encode(), self.files["system.md"].encode())
        return dict(account=at.account, uid=mapping["uid"], runner=mapping["socket"],
                    policy_digest=digest)

    def clear(self):
        """Take away an attempt of this command that stopped before its mapping
        was written. No runner has started, so the home holds only empty
        folders; anything more stops this, and nothing is removed."""
        at, m = self.at, self.m
        user, home = m.user(at.account), m.path(at.home)
        # A Mac account is made one field at a time, its home and shell last.
        unset = ("", "/var/empty") if self.mac and not home.exists() else ()
        if user and user.pw_dir not in (at.home, *unset):
            raise Refused("the account %s is not as this command makes it" % at.account)
        for folder in (home, m.path(at.socket_dir)):
            inside = sorted(p.name for p in folder.iterdir()) if folder.exists() else []
            if any(n not in CHILDREN or folder != home or any((folder / n).iterdir()) for n in inside):
                raise Refused("%s holds files: look at them, then remove the account by hand" % at.home)
        for name in (at.mapping, at.config):
            if m.path(name).exists():
                m.path(name).unlink()
        if m.path(at.policy).exists():
            shutil.rmtree(str(m.path(at.policy)))
        for name in [at.home + "/" + c for c in CHILDREN] + [at.home, at.socket_dir]:
            if m.path(name).exists():
                m.path(name).rmdir()
        self.forget_account()

    def forget_account(self):
        for kind, mac, linux in (("user", "/Users/", "userdel"), ("group", "/Groups/", "groupdel")):
            if self.record(kind):
                self.do(["dscl", ".", "-delete", mac + self.at.account] if self.mac else [linux, self.at.account])

    def do(self, argv):
        code, said = self.m.run(argv)
        if code != 0:
            raise Refused("%s failed: %s" % (" ".join(argv), said.strip()))
        return said

    def start(self):
        """Start the role's runner, now and at every boot, and see it listen."""
        at = self.at
        if self.mac:
            if self.m.run(["launchctl", "print", "system/" + at.label])[0] != 0:
                self.do(["launchctl", "bootstrap", "system", at.plist])
        else:
            self.do(["systemctl", "daemon-reload"])
            self.do(["systemctl", "enable", "--now", at.unit])
        for _ in range(20):
            if self.runs(at.label, at.unit) and self.m.path(at.socket).exists():
                return
            self.m.sleep(1)
        log = "launchctl print system/" + at.label if self.mac else "journalctl -u " + at.unit
        raise Refused("the role's runner does not listen on %s; see `sudo %s`" % (at.socket, log))

    def runs(self, label, unit):
        if self.mac:
            code, said = self.m.run(["launchctl", "print", "system/" + label])
            return code == 0 and re.search(r"(?m)^\s*state = running\s*$", said) is not None
        return self.m.run(["systemctl", "is-active", "--quiet", unit])[0] == 0

    def worker_runs(self):
        return self.runs("dev.yard.worker", WORKER)

    def restart_worker(self, removing=False):
        """Give the running worker the groups of the roles just added or
        removed. Its jobs go on. A removal does not start a stopped worker:
        its next start reads the groups anew."""
        notes = {p: json.loads(p.read_text()) for p in self.m.path(self.at.notes).glob("*.json")}
        waiting = [note["role"] for note in notes.values() if note.get("restart_worker")]
        if not waiting:
            return False
        if removing and not self.worker_runs() and not self.processes(self.m.user(WORKER)):
            self.groups_settled(waiting)
            return False
        self.do(["launchctl", "kickstart", "-k", "system/dev.yard.worker"] if self.mac
                else ["systemctl", "restart", WORKER])
        for _ in range(20):
            self.m.sleep(1)
            if self.worker_runs():
                self.groups_settled(waiting)
                return True
        raise Refused("the worker did not start again")

    def groups_settled(self, roles):
        """Note that the worker no longer has to restart for these roles."""
        for role in roles:
            target = Target(self.m, role, {})
            if target.note().get("removing") and not target.traces():
                self.m.path(target.at.note).unlink()  # Nothing is kept, so nothing to come back to.
            else:
                target.write_note(restart_worker=False)

    def logins(self, tools):
        """Whether each tool is signed in as the role's account. Starts no sign-in."""
        user, found = self.m.user(self.at.account), {}
        env = {"HOME": self.at.home, "PATH": ROLE_PATH, "USER": user.pw_name, "LANG": "C.UTF-8"}
        for name, argv in tools.items():
            def ask(*command):
                return self.m.run(list(command), env=env, user=user, cwd=self.at.home, timeout=60)[0]
            if ask("/bin/sh", "-c", 'command -v "$1"', "sh", argv[0]) != 0:
                found[name] = "not installed"
            elif len(argv) == 1:
                found[name] = "cannot be asked"
            else:
                # Only Claude Code's sign-in is shared through harness.env.
                file = str(self.m.path(self.at.home + "/.config/yard/harness.env"))
                with_token = ("/bin/sh", "-c", WITH_TOKEN, "sh", file) if name == "claude" else ()
                found[name] = {0: "signed in", 124: "did not answer"}.get(
                    ask(*with_token, "/usr/bin/env", *argv), "not signed in")
        return found

    def take_sign_in(self):
        """Give the role the Claude sign-in this machine's roles share. False
        when `sign-in` was never run here: the account is then left alone."""
        path = self.m.path(self.at.sign_in)
        if not path.exists():
            return False
        lines, user = path.read_text(), self.m.user(self.at.account)
        mapping = self.mapping()
        if user is None or mapping is None or user.pw_uid != mapping["uid"]:
            raise Refused("the account %s is not the one its mapping names" % self.at.account)
        code, said = self.m.run(["/bin/sh", "-c", KEEP, "sh", str(self.m.path(self.at.home))],
                                env={"PATH": ROLE_PATH}, user=user, timeout=60, given=lines)
        if code != 0:
            raise Refused("the sign-in could not be written in %s: %s" % (self.at.home, said.strip()))
        return True

    # ---- Removing. The note goes last, so an unfinished removal is gone on with.

    def removal(self):
        """What there is to remove. Changes nothing, and refuses what this
        command did not make."""
        if self.m.platform not in WORKER_GUIDE:
            raise Refused("only Linux and macOS are supported")
        note, mapping, traces = self.note(), self.mapping(), self.traces()
        user = self.m.user(self.at.account)
        if traces:
            self.made_here(note, mapping, traces)
            self.same_account(note, mapping, user)
        state = "none" if not traces and note is None else "kept" if (note or {}).get("removing") else "there"
        return dict(state=state, account=self.at.account, home=self.at.home, user=user is not None)

    def same_account(self, note, mapping, user):
        uid = mapping["uid"] if mapping else (note or {}).get("uid")
        if user is not None and uid is not None and user.pw_uid != uid:
            raise Refused("the account %s is not the one this command made" % self.at.account)

    def stop_runner(self):
        """Stop the role's runner for good, and see nothing of the account run."""
        at, user = self.at, self.m.user(self.at.account)
        if self.mac:
            if self.m.run(["launchctl", "print", "system/" + at.label])[0] == 0:
                self.do(["launchctl", "bootout", "system/" + at.label])
            if self.m.path(at.plist).exists():
                self.m.path(at.plist).unlink()
            if user:  # macOS starts services of its own for an account; none may be there to stop.
                self.m.run(["launchctl", "bootout", "user/%d" % user.pw_uid])
        elif self.mapping() is not None or self.runs(at.label, at.unit):
            # The unit file is a template every role shares: it stays.
            self.do(["systemctl", "disable", "--now", at.unit])
        for _ in range(10):
            left = self.processes(user)
            if not left and not self.runs(at.label, at.unit):
                return
            self.m.sleep(1)
        raise Refused("the account %s still runs something (processes %s); stop it first"
                      % (at.account, ", ".join(left) or "of its runner"))

    def processes(self, user):
        if user is None:
            return []
        code, said = self.m.run(["pgrep", "-u", str(user.pw_uid)])
        if code not in (0, 1):
            raise Refused("pgrep failed: " + said.strip())
        return said.split()

    def sign_out(self):
        """Remove the tools' sign-ins. It runs as the account itself: the home
        is the role's, so a link in it must reach nothing the role could not."""
        user = self.m.user(self.at.account)
        if user is None or not self.m.path(self.at.home).exists():
            return
        code, said = self.m.run(["/bin/rm", "-rf", "--", *[self.at.home + "/" + name for name in SIGN_INS]],
                                user=user)
        if code != 0:
            raise Refused("a sign-in could not be removed: " + said.strip())

    def clean(self):
        """Remove the role's settings, policy and socket folder, and the
        worker's way in. Returns the other copies of its settings."""
        at, m, user, mapping = self.at, self.m, self.m.user(self.at.account), self.mapping()
        uid, note = mapping["uid"] if mapping else user.pw_uid if user else None, self.note() or {}
        group = m.group(at.account)
        member = group is not None and WORKER in group.gr_mem
        # A running worker keeps the group until it restarts. Noted before the
        # change, so a removal that stops in between still restarts it.
        self.write_note(removing=True, uid=note.get("uid", uid),
                        restart_worker=member or bool(note.get("restart_worker")))
        if member:
            self.do(["dseditgroup", "-o", "edit", "-d", WORKER, "-t", "user", at.account] if self.mac
                    else ["gpasswd", "-d", WORKER, at.account])
        for name in (at.policy, at.socket_dir):
            if m.path(name).exists():
                shutil.rmtree(str(m.path(name)))
        for name in (at.config, at.mapping):
            if m.path(name).exists():
                m.path(name).unlink()
        if not self.traces() and not self.note()["restart_worker"]:  # Nothing to come back to.
            m.path(at.note).unlink()
        return [name for name in at.settings if os.path.lexists(str(m.path(name)))]

    def delete(self):
        """Delete the account `clean` left, and everything in its home."""
        at, m, note, user = self.at, self.m, self.note(), self.m.user(self.at.account)
        if note is None and not self.traces():
            return
        if note is None or not note.get("removing"):
            raise Refused("the setup of role %s is not removed yet" % self.role)
        if note.get("restart_worker"):  # Its group's number may be given to another group.
            raise Refused("the worker still holds the group of role %s until it restarts" % self.role)
        self.same_account(note, None, user)
        if user is not None and user.pw_dir not in (at.home, "", "/var/empty"):
            raise Refused("the account %s is not as this command makes it" % at.account)
        left = self.processes(user)
        if left:
            raise Refused("the account %s still runs something (processes %s); stop it first"
                          % (at.account, ", ".join(left)))
        if m.path(at.home).exists():
            shutil.rmtree(str(m.path(at.home)))
        self.forget_account()
        m.path(at.note).unlink()


# ---- The Claude sign-in every role on the other machine uses.

def sign_in(machine, token):
    """Keep the token for roles added later, and give it to each role here now.
    No runner restarts: each session reads its account's file as it starts."""
    if machine.platform not in WORKER_GUIDE:
        raise Refused("only Linux and macOS are supported")
    if not re.fullmatch(r"[A-Za-z0-9._~+/=-]+", token):
        raise Refused("that is not a token")
    here = Target(machine, "", {})
    at, made = here.at, machine.today().isoformat()
    if not machine.path(at.etc).is_dir():
        raise Refused("%s is not there: set up the worker and add a role first" % at.etc)
    here.folder(at.notes, 0o700)
    here.write(at.sign_in, "%s=%s\n%s=%s\n" % (TOKEN, token, MADE, made), 0o600, replace=True)
    given, failed = [], []
    for path in sorted(machine.path(at.etc).glob("target-role-*.json")):
        role = path.name[len("target-role-"):-len(".json")]
        try:
            Target(machine, role, {}).take_sign_in()
            given.append(role)
        except (Refused, OSError, ValueError, KeyError) as error:
            failed.append([role, str(error)])
    return dict(made=made, given=given, failed=failed)


def sign_in_age(machine):
    """The day the shared sign-in was made and its age in days, never the token.
    A file that names no day says so: `sign-in` must still be able to replace it."""
    path = machine.path(Places(machine.platform).sign_in)
    if not path.exists():
        return None
    try:
        made = re.search(r"(?m)^%s=(\d{4}-\d\d-\d\d)$" % MADE, path.read_text())
        day = datetime.date(*map(int, made.group(1).split("-"))) if made else None
    except ValueError:
        day = None
    if not day:
        return dict(made=None)
    return dict(made=made.group(1), days=(machine.today() - day).days)


# ---- yardd's own machine.

def read_files(machine, names):
    """The text of each file, None for one that is not there. A link is refused,
    since a later write would go where it leads."""
    found = {}
    for name in names:
        path = machine.path(name)
        if path.is_symlink():
            raise Refused("%s is a link" % name)
        found[name] = path.read_bytes().decode() if path.exists() else None
    return found


def config_files(machine, config):
    """yard.toml and each file of roles.d beside it."""
    folder = machine.path(os.path.dirname(config) + "/roles.d")
    names = sorted(p.name for p in folder.glob("*.toml")) if folder.is_dir() else []
    return read_files(machine, [config, *[os.path.dirname(config) + "/roles.d/" + n for n in names]])


def approved(machine, folder):
    """One role's policy files, which only root may have written."""
    found = {}
    for name in ("settings.json", "system.md"):
        full = folder + "/" + name
        text = read_files(machine, [full])[full]
        if text is None:
            raise Refused("%s is missing" % full)
        for part in (full, *map(str, Path(full).parents)):
            info = machine.stat(str(machine.path(part)))
            if info.st_uid != 0 or info.st_mode & 0o022:
                raise Refused("%s must be root's and writable by nobody else" % part)
        found[name] = text
    if not isinstance(json.loads(found["settings.json"]), dict):
        raise Refused("%s/settings.json is not a JSON object" % folder)
    return found


def swap(machine, name, old, new):
    """Put `new` in place of `old`, with the same owner and mode, in one step.
    A file someone else changed in between is left alone; done twice, it is done."""
    path, now = machine.path(name), read_files(machine, [name])[name]
    if now == new:
        return
    if now != old:
        raise Refused("%s changed while this ran; it is left as it is" % name)
    info = os.stat(str(path))
    fd, temp = tempfile.mkstemp(dir=str(path.parent), prefix=".role-machine.")
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as file:
            file.write(new)
            file.flush()
            os.fsync(file.fileno())
        machine.own(temp, info.st_uid, info.st_gid)
        os.chmod(temp, stat.S_IMODE(info.st_mode))
        os.replace(temp, str(path))
    except BaseException:
        os.unlink(temp)
        raise


def proposed(machine, config, texts, asks):
    """What yard's own doctor says of each role and host under a config that is
    not installed: a private copy, beside links to all it is read with."""
    folder = Path(tempfile.mkdtemp(prefix="role-machine."))
    here = machine.path(os.path.dirname(config))
    try:
        (folder / "roles.d").mkdir()
        for source, into in ((here, folder), (here / "roles.d", folder / "roles.d")):
            for entry in source.iterdir() if source.is_dir() else ():
                if not (into / entry.name).exists():
                    (into / entry.name).symlink_to(entry)
        for name, text in texts.items():
            copy = folder / os.path.relpath(name, os.path.dirname(config))
            copy.unlink()
            copy.write_text(text, encoding="utf-8")
        answers = []
        for role, host in asks:
            answers.append(machine.run([BIN + "/yard", "doctor", "--config",
                                        str(folder / os.path.basename(config)),
                                        "--role", role, "--host", host]))
        return answers
    finally:
        shutil.rmtree(str(folder))


def yardd_runs(machine):
    return machine.run(["systemctl", "is-active", "--quiet", "yardd"])[0] == 0


def yardd_user(machine):
    code, user = machine.run(["systemctl", "show", "--property=User", "--value", "yardd"])
    return user.strip() if code == 0 and user.strip() else "yard"


def activations(machine, folder):
    """The part of a role's activations folder yardd cannot write, and yardd's
    user. Like `yard doctor`, it asks the nearest folder there is, but it
    leaves not even a probe file."""
    user, at = yardd_user(machine), folder
    while not machine.path(at).exists() and at != "/":
        at = os.path.dirname(at)
    code = machine.run(["sudo", "-u", user, "/bin/sh", "-c",
                        '[ -d "$1" ] && [ -w "$1" ] && [ -x "$1" ]', "sh", str(machine.path(at))])[0]
    return dict(user=user, refused=None if code == 0 else at)


def yard(machine, config, args):
    """A yard command as yardd's user, as an administrator runs it there. It
    goes to yardd's own socket, whatever `[client] url` says."""
    return machine.run(["sudo", "-u", yardd_user(machine), "env", "YARD_URL=socket", "YARD_CONFIG=" + config,
                        BIN + "/yard", *args])


def serve(call, machine=None):
    """Answer one call: `{"ok": ...}` or `{"error": ...}`."""
    machine = machine or Machine()
    op, args = call["op"], call.get("args", {})
    local = dict(config_files=config_files, approved=approved, swap=swap, proposed=proposed,
                 yardd_runs=yardd_runs, yard=yard, activations=activations,
                 sign_in=sign_in, sign_in_age=sign_in_age)
    try:
        if op in local:
            return {"ok": local[op](machine, **args)}
        if op not in ("facts", "prepare", "provision", "start", "restart_worker", "logins", "take_sign_in",
                      "inspect", "check_works", "removal", "stop_runner", "sign_out", "clean", "delete"):
            raise Refused("unknown call " + op)
        return {"ok": getattr(Target(machine, call["role"], call.get("files", {})), op)(**args)}
    except (Refused, OSError, ValueError, KeyError) as error:
        return {"error": str(error)}
