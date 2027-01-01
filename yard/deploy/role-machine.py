#!/usr/bin/env python3
"""Add a role to a worker machine, from yardd's own machine.

  deploy/role-machine.py add <host> --role <name> [--role <name>] [--confirm]

For the machine's administrator, never for yardd or a role. It reaches the
other machine with your own SSH and sudo, and gives yard neither. It wraps
provision-role.py, which still does the account work there.

Without --confirm it makes every check, prints what it would do and changes
nothing. After a failure, run the same command again: it goes on from the
first step not done. It does not place the role there and signs in to nothing.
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

DEPLOY = Path(__file__).resolve().parent
CRATE = DEPLOY.parent
ROLE = re.compile(r"[a-z][a-z0-9_-]{0,31}")
NOT_ROLES = ("owner", "admin", "all", "yardd")
# Sections of INSTALL.md.
GUIDE = "A new target machine's role account"
WORKER_GUIDE = "A lane host with `yardd` elsewhere"
RENTED_GUIDE = "A rented lane host"
ACCOUNT_GUIDE = "A role's own runner"
# How each tool says whether it is signed in, as `login_status_args` in
# harness/src/lib.rs has it. The others cannot be asked.
LOGIN_STATUS = {"claude": ["auth", "status"], "antigravity": ["login", "--status"]}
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


def strings(value):
    """Every text in a piece of configuration."""
    if isinstance(value, str):
        yield value
    for inner in value.values() if isinstance(value, dict) else value if isinstance(value, list) else ():
        yield from strings(inner)


def check_files():
    """All that `eval/canary.py role` reads, by its name under `yard/`: the
    check looks for the rest beside its own folder (eval/role_check.py)."""
    names = ["eval/canary.py", "eval/role_check.py", "eval/canary/config.json", "yard.example.toml"]
    names += sorted(str(p.relative_to(CRATE)) for p in (CRATE / "briefs").rglob("*") if p.is_file())
    return {name: (CRATE / name).read_text(encoding="utf-8") for name in names}


class Add:
    def __init__(self, options, remote, say):
        self.host, self.roles = options.host, list(dict.fromkeys(options.role))
        self.config, self.policy, self.remote, self.say = options.config, options.policy, remote, say
        self.problems, self.policies, self.state = [], {}, {}

    def ask(self, there, op, role=None, files=None, **args):
        answer = self.remote(there, {"op": op, "role": role, "files": files or {}, "args": args})
        if "error" in answer:
            raise Stop(answer["error"])
        return answer["ok"]

    def there(self, op, role, **args):
        return self.ask(True, op, role, {**self.shipped, **self.policies.get(role, {})}, **args)

    def no(self, text, guide=GUIDE):
        self.problems.append("%s. See INSTALL.md, \"%s\"." % (text.rstrip("."), guide))

    # ---- Checks. Nothing is changed by any of them.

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

    def digest(self, role):
        source = self.shipped["provision-role.py"]
        names = {"__name__": "provision_role"}
        exec(compile(source, "provision-role.py", "exec"), names)
        return names["digest"](*[self.policies[role][n].encode() for n in ("settings.json", "system.md")])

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

    def tools(self, role):
        """The command that asks each tool the role's models reach whether it is signed in."""
        table, found = self.owning(role)[1], {}
        models = [m for k in ("model", "wake_models", "owner_threads") for m in strings(table.get(k))]
        for name, tool in self.main.get("harness", {}).items():
            if any(m.startswith(tuple(tool.get("models", []))) for m in models):
                found[name] = [tool.get("program", name), *LOGIN_STATUS.get(name, [])]
        return found

    def step(self, text, op, role):
        self.say(text)
        try:
            return self.there(op, role)
        except Stop as why:
            raise Stop("%s\nStopped at: %s\nRun the same command again to go on from here." % (why, text))

    def reload(self):
        code, said = self.ask(False, "yard", config=self.config, args=["config", "reload"])
        if code != 0:
            raise Stop("`yard config reload` failed: " + said.strip())

    def configure(self, mappings):
        """Put the mappings in yard's configuration and have yardd take it, or
        leave both as they were."""
        new, tried, reloading = self.edited(mappings), [], False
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
        except BaseException as why:
            self.put_back(new, tried, reloading)
            if not isinstance(why, Stop):
                raise
            raise Stop("%s\nThe accounts on %s stay. Run the same command again once this is set right."
                       % (why, self.host))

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

    def work(self):
        mappings, logins = {}, {}
        for role in self.roles:
            self.step("Preparing %s for role %s" % (self.host, role), "prepare", role)
            mappings[role] = self.step("Setting up the account of role %s" % role, "provision", role)
            self.step("Starting the runner of role %s" % role, "start", role)
        if self.step("Checking the worker's groups", "restart_worker", self.roles[0]):
            self.say("Restarted the worker on %s" % self.host)
        for role in self.roles:
            tools = self.tools(role)
            logins[role] = self.ask(True, "logins", role, tools=tools)
        self.configure(mappings)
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
        self.say("  Once its tools are signed in, place it: yard role host %s %s" % (role, self.host))


def main(argv, remote=None, say=print):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    add = commands.add_parser("add", help="add a role to a worker machine")
    add.add_argument("host", help="the machine's name under [hosts] in yard.toml")
    add.add_argument("--role", action="append", required=True, help="may be given more than once")
    add.add_argument("--confirm", action="store_true", help="do it; without this nothing is changed")
    add.add_argument("--ssh", metavar="DESTINATION", help="how your ssh reaches the machine; default: the host's name")
    add.add_argument("--policy", metavar="FOLDER", default="/etc/yard/role-policy",
                     help="holds <role>/settings.json and <role>/system.md as you approved them")
    add.add_argument("--config", default="/etc/yard/yard.toml")
    options = parser.parse_args(argv)
    destination = options.ssh or options.host
    if destination.startswith("-"):
        parser.error("an ssh destination does not start with -")
    command = Add(options, remote or Remote(destination), say)
    try:
        command.check()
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
