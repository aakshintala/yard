#!/usr/bin/env python3
"""Add a role to a worker machine, sign its roles in to Claude, or check or remove one, from yardd's own machine.

  deploy/role-machine.py add <host> --role <name> [--role <name>] [--confirm]
  deploy/role-machine.py sign-in <host>
  deploy/role-machine.py check <host> [--role <name>]
  deploy/role-machine.py remove <host> --role <name> [--delete-files] [--confirm]

For the machine's administrator, never for yardd or a role. It reaches the
other machine with your own SSH and sudo, and gives yard neither. It wraps
provision-role.py, which still does the account work there.

Without --confirm `add` makes every check, prints what it would do and changes
nothing. After a failure, run the same command again: it goes on from the
first step not done. It does not place the role there. It gives the role the
Claude sign-in that `sign-in` left on the machine, and signs in to nothing else.

`sign-in` asks, without showing it, for a token made with `claude setup-token`,
and gives it to every role account on the machine. Each session uses the token
its account has when it starts. Run it again to replace the token.

`check` changes nothing. It prints a line for each thing a role there needs,
`ok`, or `FAIL` with how to fix it, and exits 1 when any failed.

`remove` takes all of `add`'s work away again. It is refused while yard has
work, a thread or the role's default there, and names them. Without --confirm
it changes nothing. It keeps the account and its files unless --delete-files
is given. Run the same command again after a failure.
See INSTALL.md, "A new target machine's role account".
"""
import argparse
import getpass
import json
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tomllib
import warnings

DEPLOY = Path(__file__).resolve().parent
CRATE = DEPLOY.parent
ROLE = re.compile(r"[a-z][a-z0-9_-]{0,31}")
NOT_ROLES = ("owner", "admin", "all", "yardd")
# Sections of INSTALL.md.
GUIDE = "A new target machine's role account"
REMOVE_GUIDE = "Removing the role"
WORKER_GUIDE = "A lane host with `yardd` elsewhere"
RENTED_GUIDE = "A rented lane host"
ACCOUNT_GUIDE = "A role's own runner"
POLICY, CONFIG = "/etc/yard/role-policy", "/etc/yard/yard.toml"
# How each tool says whether it is signed in, as `login_status_args` in
# harness/src/lib.rs has it. The others cannot be asked.
LOGIN_STATUS = {"claude": ["auth", "status"], "antigravity": ["login", "--status"]}
# How many days a token of `claude setup-token` works, and how long before the end to say so.
GOOD_FOR, SAID_BEFORE = 365, 30
# The program each call starts: it runs the last line it is sent, which carries
# role-machine-root.py. sudo may take the lines before it.
BOOT = ("import json,sys;c=json.loads(sys.stdin.read().strip().split(chr(10))[-1]);g={};"
        "exec(compile(c['code'],'role-machine-root.py','exec'),g);print(json.dumps(g['serve'](c['call'])))")


class Stop(Exception):
    """What went wrong, for the administrator."""


class Remote:
    """Calls to the two machines: sudo here, ssh and sudo there."""

    def __init__(self, destination):
        self.destination, self.password = destination, None
        self.code = (DEPLOY / "role-machine-root.py").read_text()

    def ask_password(self):
        """Whether sudo over there wants a password, asked for once and kept only in memory."""
        if self.password is None:
            done = subprocess.run(["ssh", self.destination, "sudo -n true"],
                                  stdin=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
            if done.returncode == 255:
                raise Stop("ssh %s failed: %s" % (self.destination, done.stderr.strip()))
            self.password = "" if done.returncode == 0 else getpass.getpass(
                "sudo password on %s: " % self.destination)
        return self.password

    def __call__(self, there, call):
        argv, first = ["sudo"], ""
        if there and self.ask_password():
            argv, first = ["sudo", "-S", "-p", ""], self.password + "\n"
        argv += ["/usr/bin/python3", "-I", "-c", BOOT]
        if there:
            argv = ["ssh", self.destination, shlex.join(argv)]
        done = subprocess.run(argv, input=first + json.dumps({"code": self.code, "call": call}) + "\n",
                              stdout=subprocess.PIPE, text=True)
        try:
            return json.loads(done.stdout.strip().split("\n")[-1])
        except ValueError:
            return {"error": "no answer (exit %s)" % done.returncode}


def answer_json(said):
    """The JSON a command printed, after any warning lines it printed first.
    Raises ValueError when no line onward is JSON."""
    lines = said.strip().split("\n")
    for start in range(len(lines)):
        try:
            return json.loads("\n".join(lines[start:]))
        except ValueError:
            continue
    raise ValueError("no JSON in the answer")


def key(name):
    """A TOML key, quoted when it must be."""
    return name if re.fullmatch(r"[A-Za-z0-9_-]+", name) else json.dumps(name)


def with_mapping(text, role, host, mapping, own_file):
    """The role's file with the machine's table at its end, and nothing else changed."""
    header = "machines.%s" % key(host) if own_file else "roles.%s.machines.%s" % (key(role), key(host))
    lines = ["%s = %s" % (k, json.dumps(mapping[k])) for k in ("account", "uid", "runner", "policy_digest")]
    new = text + ("" if text.endswith("\n") or not text else "\n") + "\n[%s]\n%s\n" % (header, "\n".join(lines))
    before, after = tomllib.loads(text), tomllib.loads(new)
    table = before if own_file else before.setdefault("roles", {}).setdefault(role, {})
    table.setdefault("machines", {})[host] = mapping
    if before != after:
        raise ValueError("the table would change something else")
    return new


def model_names(value):
    """The models a model step names, and not its entries' families or providers."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict) and "model" in value:
        yield value["model"]
    elif isinstance(value, dict):  # By tier, or by the wake or thread it is for.
        yield from model_names([v for v in value.values() if not isinstance(v, str)])
    for inner in value if isinstance(value, list) else ():
        yield from model_names(inner)


def check_files():
    """All that `eval/canary.py role` reads, by its name under `yard/`: the
    check looks for the rest beside its own folder (eval/role_check.py)."""
    names = ["eval/canary.py", "eval/role_check.py", "eval/canary/config.json", "yard.example.toml"]
    names += sorted(str(p.relative_to(CRATE)) for p in (CRATE / "briefs").rglob("*") if p.is_file())
    return {name: (CRATE / name).read_text(encoding="utf-8") for name in names}


def header_path(line):
    """The names of a `[table]` line, or None for any other line."""
    if not line.lstrip().startswith("["):
        return None
    try:
        table = tomllib.loads(line)
    except tomllib.TOMLDecodeError:
        return None  # A line of a longer array or string.
    names = []
    while isinstance(table, dict) and len(table) == 1:
        name, table = next(iter(table.items()))
        names.append(name)
    return names


def without_mapping(text, role, host, own_file):
    """The role's file without the machine's table, and nothing else changed.
    Comments in the table stay."""
    wanted = (["machines", host] if own_file else ["roles", role, "machines", host])
    kept, inside = [], False
    for line in text.splitlines(keepends=True):
        names = header_path(line)
        if names is not None:
            inside = names == wanted
            if inside and kept and not kept[-1].strip():
                kept.pop()
        if not inside or (names is None and (not line.strip() or line.lstrip().startswith("#"))):
            kept.append(line)
    new = "".join(kept)
    before = tomllib.loads(text)
    try:
        after = tomllib.loads(new)
    except tomllib.TOMLDecodeError:
        after = None
    for tables in (before, after or {}):
        table = tables if own_file else tables.get("roles", {}).get(role, {})
        machines = table.get("machines", {})
        if tables is before:
            machines.pop(host, None)
        if not machines:
            table.pop("machines", None)
    if before != after:
        raise Stop("the table of role %s for %s cannot be taken out without changing something else: "
                   "remove it by hand, then run the same command again" % (role, host))
    return new


class Command:
    """What all commands know: yard's configuration, and how to ask a machine."""

    def __init__(self, options, remote, say):
        self.options = options
        self.host, self.roles = options.host, list(dict.fromkeys(options.role or []))
        self.config, self.policy, self.remote, self.say = options.config, options.policy, remote, say
        self.problems, self.policies, self.state = [], {}, {}
        # A command told to the administrator names the places this run was told of.
        given = (("--ssh", options.ssh, None), ("--policy", options.policy, POLICY),
                 ("--config", options.config, CONFIG))
        self.how = "".join(" %s %s" % (name, shlex.quote(v)) for name, v, usual in given if v != usual)
        self.sign_in_command = "python3 deploy/role-machine.py sign-in %s%s" % (self.host, self.how)

    def ask(self, there, op, role=None, files=None, **args):
        answer = self.remote(there, {"op": op, "role": role, "files": files or {}, "args": args})
        if "error" in answer:
            raise Stop(answer["error"])
        return answer["ok"]

    def there(self, op, role, **args):
        return self.ask(True, op, role, {**self.shipped, **self.policies.get(role, {})}, **args)

    def read(self):
        files = self.ask(False, "config_files", config=self.config)
        if files.get(self.config) is None:
            raise Stop("%s is not there: run this on yardd's machine" % self.config)
        self.files = files
        try:
            self.tables = {name: tomllib.loads(text) for name, text in files.items()}
        except tomllib.TOMLDecodeError as error:
            raise Stop("yard's configuration cannot be read: %s" % error)
        self.main = self.tables[self.config]

    def owning(self, role):
        """The file a role is written in, and its table there."""
        own = str(Path(self.config).parent / "roles.d" / (role + ".toml"))
        if own in self.files:
            return own, self.tables[own]
        return self.config, self.main.get("roles", {}).get(role)

    def digest(self, role):
        source = self.shipped["provision-role.py"]
        names = {"__name__": "provision_role"}
        exec(compile(source, "provision-role.py", "exec"), names)
        return names["digest"](*[self.policies[role][n].encode() for n in ("settings.json", "system.md")])

    def tools(self, role):
        """The command that asks each tool the role's models reach whether it is signed in."""
        table, found = self.owning(role)[1], {}
        tools = sorted(self.main.get("harness", {}).items())
        for model in [m for k in ("model", "wake_models", "owner_threads") for m in model_names(table.get(k))]:
            # The first by name serves it, as `harness_for` in src/config/load.rs has it.
            for name, tool in tools:
                if model.startswith(tuple(tool.get("models", []))):
                    found[name] = [tool.get("program", name), *LOGIN_STATUS.get(name, [])]
                    break
        return found

    def no(self, text, guide=GUIDE):
        self.problems.append("%s. See INSTALL.md, \"%s\"." % (text.rstrip("."), guide))

    def step(self, text, op, role, **args):
        self.say(text)
        try:
            return self.there(op, role, **args)
        except Stop as why:
            raise Stop("%s\nStopped at: %s\nRun the same command again to go on from here." % (why, text))

    def reload(self):
        code, said = self.ask(False, "yard", config=self.config, args=["config", "reload"])
        if code != 0:
            raise Stop("`yard config reload` failed: " + said.strip())

    def configure(self, new, stays, then=None):
        """Put these texts in yard's configuration and have yardd take them, or
        leave both as they were. `then` may still refuse, once yardd has them."""
        tried, reloading = [], False
        try:
            for name, text in new.items():
                self.say("Writing %s" % name)
                tried.append(name)
                self.ask(False, "swap", name=name, old=self.files[name], new=text)
            self.say("Checking and reloading yard's configuration")
            code, said = self.ask(False, "yard", config=self.config, args=["config", "check"])
            if code != 0:
                raise Stop("`yard config check` failed: " + said.strip())
            reloading = True
            self.reload()
            if then:
                then()
        except BaseException as why:
            self.put_back(new, tried, reloading)
            if not isinstance(why, Stop):
                raise
            raise Stop("%s\n%s Run the same command again once this is set right." % (why, stays))

    def put_back(self, new, tried, reloading):
        for name in tried:
            try:
                self.ask(False, "swap", name=name, old=new[name], new=self.files[name])
                self.say("Put %s back as it was" % name)
            except Stop as why:
                self.say("NOT put back: %s" % why)
        if tried and reloading:
            try:
                self.reload()
                self.say("yardd runs on the old configuration")
            except Stop as why:
                self.say("yardd may not run on the old configuration: %s" % why)


class Add(Command):
    # ---- Checks. Nothing is changed by any of them.

    def edited(self, mappings):
        """The configuration files as they are to be: only those that change."""
        texts = {}
        for role, mapping in mappings.items():
            name, table = self.owning(role)
            if table.get("machines", {}).get(self.host) is None:
                texts[name] = with_mapping(texts.get(name, self.files[name]), role, self.host, mapping,
                                           name != self.config)
        return texts

    def check_config(self):
        host = self.main.get("hosts", {}).get(self.host)
        if host is None:
            self.no("%s is no host in yard's configuration" % self.host, WORKER_GUIDE)
        elif self.host == self.main.get("service", {}).get("host"):
            self.no("%s is yardd's own machine; its roles are local" % self.host, ACCOUNT_GUIDE)
        elif "rented" in host:
            self.no("%s is rented; a role cannot be added to a rented machine yet" % self.host, RENTED_GUIDE)
        elif not host.get("worker_token"):
            self.no("host %s has no worker" % self.host, WORKER_GUIDE)
        if self.main.get("identity", {}).get("enforce") != "on":
            self.no('[identity] enforce is not "on"', ACCOUNT_GUIDE)
        for role in self.roles:
            table = self.owning(role)[1]
            if not ROLE.fullmatch(role) or role in NOT_ROLES or not isinstance(table, dict):
                self.no("%s is no role in yard's configuration" % role, ACCOUNT_GUIDE)
            elif not table.get("account"):
                self.no("role %s has no account of its own on yardd's machine" % role, ACCOUNT_GUIDE)
            try:
                self.policies[role] = self.ask(False, "approved", folder=self.policy + "/" + role)
            except Stop as why:
                self.no("the approved policy of role %s cannot be used: %s" % (role, why))

    def check_tools(self):
        """Yard's own rule for a tool away from yardd's machine, asked of yard."""
        code, said = self.ask(False, "yard", config=self.config, args=["config", "check"])
        if code != 0:
            return self.no("yard's configuration does not pass `yard config check` as it is: " + said.strip())
        if not self.ask(False, "yardd_runs"):
            self.no("yardd does not run, so it could not take the new configuration")
        stand_in = {role: dict(account="yard-role-" + role, uid=2147480000 + n, policy_digest="0" * 64,
                               runner="/run/yard-role-%s/runner.sock" % role)
                    for n, role in enumerate(self.roles)}
        answers = self.ask(False, "proposed", config=self.config, texts=self.edited(stand_in),
                           asks=[[role, self.host] for role in self.roles])
        for role, (code, said) in zip(self.roles, answers):
            if code != 0 or "; mapping role account configured;" not in said:
                why = re.search(r"; mapping unavailable \((.*)\); harness", said)
                self.no("role %s cannot run on %s: %s" % (role, self.host, why.group(1) if why else said.strip()),
                        "Placing the role there")

    def check_target(self):
        for role in self.roles:
            facts = self.there("facts", role, host=self.host)
            for text, guide in facts["problems"]:
                self.no("%s: %s" % (self.host, text), guide)
            if facts["problems"]:
                continue
            self.state[role], self.platform = facts["state"], facts["platform"]
            mapped = self.owning(role)[1].get("machines", {}).get(self.host)
            if mapped is None:
                continue
            if any(mapped.get(k) != facts[k] for k in ("account", "uid", "runner")):
                self.no("role %s already has another account configured on %s" % (role, self.host))
            elif mapped.get("policy_digest") != self.digest(role):
                self.no("role %s already runs on %s with another policy; adding does not change it"
                        % (role, self.host))

    def check(self):
        self.shipped = {
            "provision-role.py": (DEPLOY / "provision-role.py").read_text(),
            "systemd/yard-target-role-runner@.service":
                (DEPLOY / "systemd/yard-target-role-runner@.service").read_text(),
            "role-check": check_files(),
        }
        self.read()
        # Each of the later checks needs what the one before it found in order.
        for check in (self.check_config, self.check_tools, self.check_target):
            check()
            if self.problems:
                raise Stop("nothing was changed:\n" + "\n".join("- " + p for p in self.problems))

    # ---- The plan and the work.

    def plan(self):
        for role in self.roles:
            has = self.state[role]
            self.say("Role %s on %s:" % (role, self.host))
            if has == "provisioned":
                self.say("  keep the account yard-role-%s this command made, and put its policy and runner in place" % role)
            else:
                if has == "partial":
                    self.say("  clear away the unfinished attempt")
                self.say("  make the account yard-role-%s, its private home, its policy and its runner" % role)
            self.say("  start the runner, now and at every boot")
            name, table = self.owning(role)
            if table.get("machines", {}).get(self.host) is None:
                self.say("  write its table for %s in %s here" % (self.host, name))
        self.say("Then restart the worker on %s if its groups changed (its jobs go on)," % self.host)
        self.say("and run `yard config check` and `yard config reload` here.")

    def work(self):
        mappings, logins = {}, {}
        for role in self.roles:
            self.step("Preparing %s for role %s" % (self.host, role), "prepare", role)
            mappings[role] = self.step("Setting up the account of role %s" % role, "provision", role)
            if self.step("Looking for this machine's Claude sign-in", "take_sign_in", role):
                self.say("Gave role %s the Claude sign-in of %s" % (role, self.host))
            self.step("Starting the runner of role %s" % role, "start", role)
        if self.step("Checking the worker's groups", "restart_worker", self.roles[0]):
            self.say("Restarted the worker on %s" % self.host)
        for role in self.roles:
            tools = self.tools(role)
            logins[role] = self.ask(True, "logins", role, tools=tools)
        self.configure(self.edited(mappings), "The accounts on %s stay." % self.host)
        for role in self.roles:
            self.report(role, logins[role])

    def report(self, role, logins):
        self.say("Role %s is added to %s. It is not placed there." % (role, self.host))
        for name, found in logins.items():
            self.say("  %s: %s" % (name, found))
            if found == "not installed":
                self.say("    install it on %s in /usr/local/bin, then sign in" % self.host)
            if found != "signed in":
                program = self.tools(role)[name][0]
                self.say("    sign in on %s: (cd / && sudo -u yard-role-%s -H %s login)" % (self.host, role, program))
                if name == "claude":
                    self.say("    or sign in every role there at once: " + self.sign_in_command)
        self.say("  Once its tools are signed in, place it: yard role host %s %s" % (role, self.host))


class Check(Command):
    """One line for each thing a role on the other machine needs. Nothing is changed."""

    def result(self, role, what, problem=None, fix=None, note=None):
        """One line: `ok`, or `FAIL` with the repair."""
        line = "%s %s %s" % ("FAIL" if problem else "ok  ", role, what)
        for before, text in ((": ", problem or note), (". Fix: ", problem and fix)):
            line += before + " ".join(text.split()).rstrip(".") if text else ""
        self.failed = self.failed or bool(problem)
        self.say(line)

    def on_host(self, command):
        return "on %s: %s" % (self.host, command)

    def check(self):
        """Every check of every role. Returns whether all passed."""
        self.shipped, self.failed = {"provision-role.py": (DEPLOY / "provision-role.py").read_text()}, False
        self.read()
        if self.host not in self.main.get("hosts", {}):
            raise Stop("%s is no host in %s" % (self.host, self.config))
        if self.host == self.main.get("service", {}).get("host"):
            raise Stop("%s is yardd's own machine; its roles are local" % self.host)
        known = list(self.main.get("roles", {}))
        known += [Path(name).stem for name in self.files if name != self.config]
        known = [role for role in dict.fromkeys(known) if isinstance(self.owning(role)[1], dict)]
        for role in self.roles:
            if role not in known:
                raise Stop("%s is no role in yard's configuration" % role)
        mapped = [role for role in known if self.host in self.owning(role)[1].get("machines", {})]
        if not (self.roles or mapped):
            raise Stop("no role has an account on %s in yard's configuration; name one with --role" % self.host)
        for role in self.roles or mapped:
            self.role(role)
        if not self.roles:
            self.age()
        return not self.failed

    def age(self):
        """How old the Claude sign-in is that the machine's roles share."""
        what, problem = "Claude sign-in of %s" % self.host, None
        try:
            shared = self.ask(True, "sign_in_age")
        except Stop as error:
            return self.result("machine", what, "its age could not be read: %s" % error,
                               "set that right, then run this again")
        if shared is None:
            return self.result("machine", what, note="none is shared; each role there has its own")
        if shared["made"] is None:
            return self.result("machine", what, "the shared sign-in names no day", self.sign_in_command)
        left = GOOD_FOR - shared["days"]
        note = "made %s, %d days ago" % (shared["made"], shared["days"])
        if left <= 0:
            problem = note + "; its year is over"
        elif left <= SAID_BEFORE:
            note += "; %d days left, replace it: %s" % (left, self.sign_in_command)
        self.result("machine", what, problem, self.sign_in_command, note)

    def role(self, role):
        file, table = self.owning(role)
        mapped = table.get("machines", {}).get(self.host)
        self.add = "python3 deploy/role-machine.py add %s --role %s%s --confirm" % (self.host, role, self.how)
        try:
            self.policies[role] = self.ask(False, "approved", folder=self.policy + "/" + role)
            approved, why = self.digest(role), None
        except Stop as error:
            approved, why = None, str(error)
        digest = (mapped or {}).get("policy_digest")
        # It names a folder there, so only a digest is asked for.
        asked = digest if re.fullmatch("[0-9a-f]{64}", str(digest)) else None
        try:
            far, lost = self.there("inspect", role, digest=asked), None
        except Stop as error:
            far, lost = None, str(error)
        self.result(role, "machine %s" % self.host, lost and "it could not be looked at: " + lost,
                    "reach it with `ssh` and `sudo` as yourself, or name it with --ssh; then run this again")
        parts = [("mapping", self.mapping, (role, file, mapped, far)),
                 ("policy digest", self.policy_digest, (role, file, mapped, approved, why, asked, far))]
        if far:
            parts += [("runner", self.runner, (role, far)), ("settings file", self.settings, (role, far))]
        parts += [("worker link", self.worker, (role, far)), (".activations", self.activations, (role, table))]
        if far:
            parts.append(("tool", self.sign_in, (role, far)))
        for what, part, args in parts:
            try:
                part(*args)
            except Stop as error:  # The rest is still worth knowing.
                self.result(role, what, "it could not be checked: %s" % error, "set that right, then run this again")

    def mapping(self, role, file, mapped, far):
        there = far and far["mapping"]
        if far:
            problem = fix = None
            if there is None:
                problem, fix = "%s is missing or cannot be read" % far["mapping_file"], self.add
            elif far["account"]:
                problem = "the account is not as it was set up: %s" % far["account"]
            elif there.get("service_uid") != far["worker_uid"]:
                problem = "%s names another user than the worker's" % far["mapping_file"]
            self.result(role, "account and mapping on %s" % self.host, problem, fix or self.on_host(
                "set that right, then `sudo python3 deploy/provision-role.py --check %s`" % far["mapping_file"]))
        what = "mapping in yard's configuration"
        if mapped is None:
            return self.result(role, what, "%s has no table for %s" % (file, self.host), self.add)
        if there:
            wrong = ["%s = %s" % (k, json.dumps(there.get(t)))
                     for k, t in (("account", "account"), ("uid", "uid"), ("runner", "socket"))
                     if mapped.get(k) != there.get(t)]
            if wrong:
                return self.result(role, what, "it does not agree with %s" % self.host,
                                   "in %s set %s in the role's table for %s, then `yard config reload`"
                                   % (file, ", ".join(wrong), self.host))
        code, said = self.doctor(role)
        why = re.search(r"; mapping unavailable \((.*)\); harness", said)
        refused = why.group(1) if why else said.strip() if code != 0 else None
        self.result(role, what, refused and "yard refuses it: " + refused,
                    "set that right in %s, then `yard config reload`" % file)

    def doctor(self, role):
        return self.ask(False, "yard", config=self.config, args=["doctor", "--role", role, "--host", self.host])

    def policy_digest(self, role, file, mapped, approved, why, asked, far):
        what, folder = "policy digest", self.policy + "/" + role
        if approved is None:
            return self.result(role, what, "the approved policy cannot be read: " + why,
                               "install settings.json and system.md in %s as root, then run this again" % folder)
        install = self.on_host("`sudo python3 deploy/provision-role.py --install-policy %s --settings "
                               "<settings.json> --system <system.md>` with the files of %s here"
                               % (far["mapping_file"] if far else "<mapping.json>", folder))
        if mapped is None:
            return self.result(role, what, "yard's configuration names none for %s" % self.host, self.add)
        if asked != approved:
            return self.result(role, what, "yard's configuration does not name the approved policy",
                               '%s; then in %s set policy_digest = "%s" and `yard config reload`'
                               % (install, file, approved))
        self.result(role, what, far and far["policy"] and "the policy %s" % far["policy"], install,
                    None if far else "yard's configuration names the approved policy; %s was not asked" % self.host)

    def runner(self, role, far):
        problem = ("it does not run" if not far["runs"] else
                   "it does not listen on %s" % far["socket"] if not far["listens"] else
                   "it is not started at boot" if not far["at_boot"] else None)
        start = far["enable"] if far["runs"] and far["listens"] else far["start"]
        # A service that is not there is one `add` installs.
        self.result(role, "runner", problem, self.on_host(start) if far["text"] is not None else self.add)

    def settings(self, role, far):
        """The one file the runner reads, what it says, and any copy
        an administrator could edit in its place."""
        used, there = far["settings"], far["mapping"] or {}
        target, check, problem, fix = {}, None, None, None
        if used is None:
            problem, fix = "no service of its runner names one", self.add
        elif far["text"] is None:
            problem, fix = "its runner reads %s, which is not there" % used, self.add
        else:
            try:
                table = tomllib.loads(far["text"])
                target = table.get("role", {}).get("target", {})
                check = target.get("activation_check")
                says = [("runner", table.get("runner"), "socket")]
                says += [("[role.target] " + k, target.get(k), k) for k in ("account", "home", "policy")]
                says.append(("[role.target] name", target.get("name"), "role"))
                wrong = ["%s = %s" % (k, json.dumps(there.get(t))) for k, v, t in says if v != there.get(t)]
                # The one user the runner answers, by uid or by name.
                uid = there.get("service_uid")
                if table.get("role", {}).get("user") not in (
                        str(uid), "yard-worker" if uid == far["worker_uid"] else None):
                    wrong.append('[role] user = "%s"' % uid)
                if there and wrong:
                    problem = "its runner reads %s, which does not agree with the mapping beside it" % used
                    fix = self.on_host("set %s in it, then `%s`" % (", ".join(wrong), far["start"]))
            except tomllib.TOMLDecodeError as error:
                problem = "its runner reads %s, which is no TOML: %s" % (used, error)
                fix = self.on_host("set it right, then `%s`" % far["start"])
        self.result(role, "settings file", problem, fix, "its runner reads %s" % used)
        if far["pending"]:
            self.result(role, "service change", "its runner reads %s, but %s" % (used, far["pending"]), self.on_host(
                "make %s name the settings file you want, then `%s`" % (far["service"], far["reload"])))
        for copy in far["copies"]:
            self.result(role, "second settings file", "%s is another copy; its runner reads %s"
                        % (copy, used or "neither"),
                        "settle the service change first, then run this again" if far["pending"] else
                        self.on_host("move what you need from it to %s, then `sudo rm %s`"
                                     % (used or far["expected"], copy)))
        if self.main.get("jobs", {}).get("activation_check") == []:
            return self.result(role, "activation check", note="turned off by [jobs] activation_check")
        works = self.there("check_works", role, command=check) if check else dict(problem="none is set", fix=None)
        self.result(role, "activation check", works["problem"], self.on_host(
            works["fix"] or "set activation_check under [role.target] in %s to a command of root's files, then `%s`"
            % (used or far["expected"], far["start"])))

    def worker(self, role, far):
        problem = fix = None
        if far:
            fix = self.on_host(far["restart_worker"])
            if far["worker_host"] != self.host:
                problem = "the worker there is host %s" % json.dumps(far["worker_host"])
                fix = self.on_host('set host = "%s" in /etc/yard/worker.toml, then `%s`'
                                   % (self.host, far["restart_worker"]))
            elif not far["worker_runs"]:
                problem = "no worker runs there"
            elif not far["member"]:
                problem = "the worker is not in the role's group, so it cannot reach the runner"
                fix = self.on_host("`sudo python3 deploy/provision-role.py --install-service %s`, then `%s`"
                                   % (far["mapping_file"], far["restart_worker"]))
            elif far["restart_waits"]:
                problem = "the worker has not restarted since it was put in the role's group"
        if not problem:
            said = self.doctor(role)[1]
            if "; connected;" not in said:
                down = "; unreachable;" in said
                problem = "yardd has no link to it" if down else "yardd could not say whether it is connected"
                fix = (fix or "see to the worker on %s" % self.host) if down else "sudo systemctl restart yardd"
        self.result(role, "worker link", problem, fix)

    def activations(self, role, table):
        if not table.get("activations", True) or not table.get("charter"):
            return self.result(role, ".activations", note="not needed: the role has no activations or no charter")
        # As `activation_dir` in src/activations.rs has it.
        top = Path(self.config).parent.joinpath(table["charter"]).parent / ".activations"
        found = self.ask(False, "activations", folder=str(top / role))
        bad, user = found["refused"], found["user"]
        make = bad if bad == str(top / role) else top
        self.result(role, ".activations", bad and "yardd cannot write %s" % bad,
                    "sudo install -d -o %s -g %s -m 0750 %s" % (user, user, make))

    def sign_in(self, role, far):
        tools = self.tools(role)
        if not tools:
            return self.result(role, "tool", "none of its models runs on a tool in [harness]",
                               "set the role's model in %s" % self.owning(role)[0])
        logins = self.ask(True, "logins", role, tools=tools) if far["uid"] is not None else {}
        for name, command in tools.items():
            login = "(cd / && sudo -u yard-role-%s -H %s login)" % (role, command[0])
            found = logins.get(name)
            if found is None:
                self.result(role, "tool " + name, "the role has no account there", self.add)
            elif found in ("signed in", "cannot be asked"):
                self.result(role, "tool " + name, note=found if found == "signed in" else
                            "installed; it cannot be asked whether it is signed in")
            elif found == "not installed":
                self.result(role, "tool " + name, found, self.on_host(
                    "install %s in /usr/local/bin, then sign in: %s" % (command[0], login)))
            else:
                every = ", or for every role there: " + self.sign_in_command if name == "claude" else ""
                self.result(role, "tool " + name, found, self.on_host(login) + every)


class SignIn(Command):
    """One Claude sign-in for every role on the other machine. The token goes
    from the prompt to that machine on stdin, and nowhere else."""

    def check(self):
        self.read()
        if self.host not in self.main.get("hosts", {}):
            raise Stop("%s is no host in %s" % (self.host, self.config))
        if self.host == self.main.get("service", {}).get("host"):
            raise Stop("%s is yardd's own machine; its roles sign in there themselves" % self.host)
        shared = self.ask(True, "sign_in_age")  # It is reached before the token is asked for.
        now = ("no Claude sign-in yet" if shared is None else
               "one that names no day, which this replaces" if shared["made"] is None else
               "one made %s, which this replaces" % shared["made"])
        self.say("The roles on %s share %s." % (self.host, now))

    def token(self):
        try:
            with warnings.catch_warnings():
                warnings.simplefilter("error", getpass.GetPassWarning)
                token = getpass.getpass("Token from `claude setup-token`, not shown: ").strip()
        except (getpass.GetPassWarning, EOFError):
            raise Stop("nothing was changed: run this in a terminal, where the token can be hidden") from None
        if not re.fullmatch(r"[A-Za-z0-9._~+/=-]+", token):
            raise Stop("nothing was changed: that is not a token")
        return token

    def work(self):
        done = self.ask(True, "sign_in", token=self.token())
        for role in done["given"]:
            self.say("Role %s on %s uses it from its next session." % (role, self.host))
        if not done["given"] and not done["failed"]:
            self.say("No role has an account on %s yet; one added later gets it." % self.host)
        if done["failed"]:
            raise Stop("these roles did not get it; set that right, then run the same command again:\n"
                       + "\n".join("- %s: %s" % (role, why) for role, why in done["failed"]))


class Remove(Command):
    def refuse(self):
        if self.problems:
            raise Stop("nothing was changed:\n" + "\n".join("- " + p for p in self.problems))

    def check(self):
        """Every refusal, before anything is changed."""
        self.shipped = {"provision-role.py": (DEPLOY / "provision-role.py").read_text()}
        self.read()
        if self.host not in self.main.get("hosts", {}):
            self.no("%s is no host in yard's configuration" % self.host, REMOVE_GUIDE)
        elif self.host == self.main.get("service", {}).get("host"):
            self.no("%s is yardd's own machine; its roles are local" % self.host, ACCOUNT_GUIDE)
        for role in self.roles:
            if not ROLE.fullmatch(role) or role in NOT_ROLES or not isinstance(self.owning(role)[1], dict):
                self.no("%s is no role in yard's configuration" % role, REMOVE_GUIDE)
        self.refuse()
        code, said = self.ask(False, "yard", config=self.config, args=["config", "check"])
        if code != 0:
            self.no("yard's configuration does not pass `yard config check` as it is: " + said.strip(),
                    REMOVE_GUIDE)
        elif not self.ask(False, "yardd_runs"):
            self.no("yardd does not run, so it could not say what work is there", REMOVE_GUIDE)
        self.refuse()
        for role in self.roles:
            for problem in self.assigned(role):
                self.no(problem, REMOVE_GUIDE)
            try:
                self.state[role] = self.there("removal", role)
            except Stop as why:
                self.no("%s: %s" % (self.host, why), REMOVE_GUIDE)
                continue
            mapped = self.mapped(role)
            if mapped is not None and mapped.get("account") != self.state[role]["account"]:
                self.no("role %s is configured on %s with an account this command did not make"
                        % (role, self.host), REMOVE_GUIDE)
        self.edited()
        self.refuse()

    def mapped(self, role):
        return self.owning(role)[1].get("machines", {}).get(self.host)

    def edited(self):
        texts = {}
        for role in self.roles:
            name = self.owning(role)[0]
            if self.mapped(role) is not None:
                texts[name] = without_mapping(texts.get(name, self.files[name]), role, self.host,
                                              name != self.config)
        return texts

    def assigned(self, role):
        """What ties the role to the machine, from yard's own store, each with
        what to do about it. No clear answer is a refusal too."""
        code, said = self.ask(False, "yard", config=self.config,
                              args=["role", "show", role, "--host", self.host, "--json"])
        try:
            if code != 0:
                raise ValueError
            on = answer_json(said)[0]["on_host"]
            default, listed = on["default"], on["listed"]
            work = [("running or queued", "wait for it or stop it", ["A-%s (%s, %s)" % (
                        s["activation"], s["subject"], s["state"]) for s in on["sessions"]]),
                    ("helper work", "wait for it or stop it", ["job %s" % j for j in on["helpers"]]),
                    ("threads placed there",
                     "move each: yard role move %s --subject <thread> --host <other> --confirm" % role,
                     on["threads"]),
                    ("moves not finished", "wait for them", on["moves"]),
                    ("jobs lost there and not accounted for", "see `yard role show %s`" % role, on["lost"])]
        except (ValueError, LookupError, TypeError):
            return ["yard did not say what work role %s has on %s: %s" % (role, self.host, said.strip()[:500])]
        found = []
        if default:
            found.append("%s is the default machine of role %s; choose another: yard role host %s <other>"
                         % (self.host, role, role))
        if listed:
            found.append("%s is in the hosts list of role %s; take it out of `hosts` in the role's config, then "
                         "run `yard config reload`" % (self.host, role))
        for what, remedy, names in work:
            if names:
                more = ", and %d more" % (len(names) - 20) if len(names) > 20 else ""
                found.append("role %s on %s, %s: %s%s; %s"
                             % (role, self.host, what, ", ".join(names[:20]), more, remedy))
        return found

    def plan(self):
        for role in self.roles:
            there = self.state[role]
            self.say("Role %s on %s:" % (role, self.host))
            if self.mapped(role) is not None:
                self.say("  take its table for %s out of %s here, then run `yard config check` and "
                         "`yard config reload`" % (self.host, self.owning(role)[0]))
            if there["state"] == "none":
                self.say("  nothing of it is on the machine")
                continue
            self.say("  stop and remove its runner, sign its tools out, and remove its settings and policy")
            self.say("  take the worker out of its group and restart the worker if it was in it (its jobs go on)")
            if self.options.delete_files:
                self.say("  DELETE the account %s and everything in %s" % (there["account"], there["home"]))
            else:
                self.say("  keep the account %s and its files in %s" % (there["account"], there["home"]))

    def still_free(self):
        """Work that came in between the first look and yardd's reload."""
        found = [problem for role in self.roles for problem in self.assigned(role)]
        if found:
            raise Stop("\n".join(found))

    def work(self):
        # Yardd stops using the account before anything there is stopped.
        new = self.edited()
        if new:
            self.configure(new, "Nothing on %s was changed." % self.host, self.still_free)
        for role in self.roles:
            self.take_away(role)

    def take_away(self, role):
        there = self.state[role]
        if there["state"] == "none":
            self.say("Role %s is removed from %s: nothing of it is on the machine." % (role, self.host))
            return
        self.step("Stopping the runner of role %s" % role, "stop_runner", role)
        self.step("Signing out the tools of role %s" % role, "sign_out", role)
        logins = self.ask(True, "logins", role, tools=self.tools(role)) if there["user"] else {}
        left = [name for name, found in logins.items() if found == "signed in"]
        if left:
            raise Stop("still signed in as %s on %s: %s. Sign out there as that account, then run the same "
                       "command again." % (there["account"], self.host, ", ".join(left)))
        copies = self.step("Removing the settings and policy of role %s" % role, "clean", role)
        if self.step("Checking the worker's groups", "restart_worker", role, removing=True):
            self.say("Restarted the worker on %s" % self.host)
        if self.options.delete_files:
            self.step("Deleting the account of role %s" % role, "delete", role)
        self.say("Role %s is removed from %s." % (role, self.host))
        for name, found in logins.items():
            if found in ("cannot be asked", "did not answer"):
                self.say("  %s: its known sign-in files are gone, but it %s whether it is signed in" % (name, found))
        for copy in copies:
            self.say("  %s is left: another copy of its runner's settings, which this command did not make" % copy)
        if self.options.delete_files:
            self.say("  The account %s and its files are deleted." % there["account"])
        elif not there["user"]:
            self.say("  It had no account there to keep.")
        else:
            self.say("  The account %s and its files in %s are kept." % (there["account"], there["home"]))
            self.say("  To delete them, run the same command with --delete-files.")


def main(argv, remote=None, say=print):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    add = commands.add_parser("add", help="add a role to a worker machine")
    check = commands.add_parser("check", help="say what a role on a worker machine lacks; changes nothing")
    remove = commands.add_parser("remove", help="take a role off a worker machine")
    sign_in = commands.add_parser("sign-in", help="give every role on a worker machine one Claude sign-in")
    sign_in.set_defaults(role=None)
    for each in (add, check, remove, sign_in):
        each.add_argument("host", help="the machine's name under [hosts] in yard.toml")
        each.add_argument("--ssh", metavar="DESTINATION",
                          help="how your ssh reaches the machine; default: the host's name")
        each.add_argument("--policy", metavar="FOLDER", default=POLICY,
                          help="holds <role>/settings.json and <role>/system.md as you approved them")
        each.add_argument("--config", default=CONFIG)
    for each in (add, remove):
        each.add_argument("--role", action="append", required=True, help="may be given more than once")
        each.add_argument("--confirm", action="store_true", help="do it; without this nothing is changed")
    remove.add_argument("--delete-files", action="store_true",
                        help="also delete the account and everything in its home")
    check.add_argument("--role", action="append",
                       help="may be given more than once; default: every role with an account there")
    options = parser.parse_args(argv)
    destination = options.ssh or options.host
    if destination.startswith("-"):
        parser.error("an ssh destination does not start with -")
    command = {"add": Add, "check": Check, "remove": Remove, "sign-in": SignIn}[options.command](options, remote or Remote(destination), say)
    try:
        if options.command == "check":
            return 0 if command.check() else 1
        command.check()
        if options.command == "sign-in":
            command.work()
            return 0
        command.plan()
        if not options.confirm:
            say("Nothing was changed. Add --confirm to do this.")
            return 0
        command.work()
    except Stop as why:
        say("role-machine: %s" % why)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
