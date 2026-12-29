#!/usr/bin/env python3
"""Proves on a test machine what a role account can and cannot reach
(docs/design/identities.md section 3, "A Unix user per role";
deploy/INSTALL.md, "Checking the role accounts").

  sudo python3 deploy/check-role-accounts.py [flags] <role> <other role>

Without flags it starts throwaway role sessions, so it refuses to run where
the store holds any ticket, and first checks that both role accounts are
logged in to the harness (yardd's user too with --moved-conversation). One
line per check: `ok` or `FAIL`; exit 1 on any
FAIL. Each forbidden action must be refused: one that succeeds is a FAIL, and
so is a probe that could not run. A read probe only opens, a change probe
writes nothing, and a session's token is passed in the environment and never
printed. It creates no account, login or long-lived token.

  --read-only            only the account, file and socket checks; starts
                         nothing and may run beside real tickets
  --deploy               also deploy and roll back under a running session
  --moved-conversation   also copy a conversation and resume it as the role
  --lost-conversation    also delete a role's conversation and start afresh
"""

import argparse
import json
import os
from pathlib import Path
import pwd
import secrets
import stat
import subprocess
import sys
import textwrap
import time
import tomllib

# Allow a default 30-minute activation to finish, plus time for delivery.
SESSION_WAIT = 35 * 60

CONFIG = "/etc/yard/yard.toml"
WORKER_CONFIG = "/etc/yard/worker.toml"
CREDENTIALS = "/etc/yard/credentials"
WORKER_TOKENS = ("/var/lib/yard-worker/worker.token", "/etc/yard/yardd-worker.token")
LANE_WORKTREES = "/var/lib/yard-lane/worktrees"
COPY_SCRIPT = str(Path(__file__).resolve().with_name("copy-role-conversations.py"))
PYTHON = "/usr/bin/python3"
# The probe's exit: 0 the action succeeded, REFUSED the system said no.
# Anything else means it could not run.
REFUSED = 77
PROBE = """
import os, socket, sys
kind, path = sys.argv[1:]
try:
    if kind == "read":
        os.close(os.open(path, os.O_RDONLY | os.O_NONBLOCK))
    elif kind == "connect":
        socket.socket(socket.AF_UNIX).connect(path)
    else:
        # Writable itself, or replaceable through a folder above it.
        try:
            os.close(os.open(path, os.O_WRONLY | os.O_NONBLOCK))
        except PermissionError:
            parent = os.path.dirname(path)
            while not os.access(parent, os.W_OK):
                if parent == "/":
                    sys.exit(77)
                parent = os.path.dirname(parent)
except PermissionError:
    sys.exit(77)
"""
QUESTIONS = (
    "What is this subject about?",
    "What did you decide, and why?",
    "What did you consider and reject?",
    "What did you check?",
    "What is still open?",
)


class Stop(Exception):
    """Something the run cannot go on without."""


class Host:
    """The real machine. The tests put a fake in its place."""

    def is_root(self):
        return os.geteuid() == 0

    def account(self, name):
        try:
            return pwd.getpwnam(name)
        except KeyError:
            return None

    def run(self, user, argv, env=None, stdin=None, cwd=None):
        """Run `argv` as `user`, or as root for None: (code, stdout, stderr).
        125 when it could not be started, the account's ids included."""
        drop = {}
        base = {"PATH": "/usr/local/bin:/usr/sbin:/usr/bin:/bin"}
        try:
            if user is not None:
                entry = pwd.getpwnam(user)
                drop = {"user": entry.pw_uid, "group": entry.pw_gid,
                        "extra_groups": os.getgrouplist(user, entry.pw_gid)}
                base["HOME"] = entry.pw_dir
                base["PATH"] = (f"{entry.pw_dir}/.local/bin:{entry.pw_dir}/.cargo/bin:"
                                + base["PATH"])
            done = subprocess.run(argv, env=base | (env or {}), input=stdin or "",
                                  cwd=cwd or "/", capture_output=True, text=True,
                                  timeout=max(0.001, min(900, getattr(self, "deadline", float("inf"))
                                                         - time.monotonic())), **drop)
        except (KeyError, OSError, subprocess.SubprocessError) as error:
            return 125, "", type(error).__name__
        return done.returncode, done.stdout, done.stderr

    def stat(self, path):
        try:
            return os.lstat(path)
        except OSError:
            return None

    def groups(self, entry):
        return set(os.getgrouplist(entry.pw_name, entry.pw_gid))

    def group_id(self, name):
        import grp
        try:
            return grp.getgrnam(name).gr_gid
        except KeyError:
            return None

    def read_text(self, path):
        return Path(path).read_text()

    def files(self, folder):
        """Every file under `folder`; none when it is not there."""
        return {os.path.join(at, name) for at, _, names in os.walk(folder) for name in names}

    def role_files(self, folder):
        try:
            return {p.stem: str(p) for p in Path(folder).iterdir()
                    if p.is_file() and p.suffix == ".toml" and not p.name.startswith(".")}
        except FileNotFoundError:
            return {}

    def session_environment(self, uid, activation):
        """The environment of a process of `activation` that runs as `uid`."""
        for process in Path("/proc").glob("[0-9]*"):
            try:
                if process.stat().st_uid != uid:
                    continue
                pairs = (process / "environ").read_bytes().decode(errors="replace")
            except OSError:
                continue
            env = dict(pair.split("=", 1) for pair in pairs.split("\0") if "=" in pair)
            if env.get("YARD_ACTIVATION") == str(activation):
                return env
        return None

    def sleep(self, seconds):
        time.sleep(seconds)


class Run:
    def __init__(self, host, roles, out):
        self.host, self.roles, self.out = host, roles, out
        self.failed = False
        # The roles' activations from before this run; none until it looks.
        self.earlier = None

    def say(self, line):
        print(line, file=self.out, flush=True)

    def check(self, label, good):
        self.say(("ok    " if good else "FAIL  ") + label)
        self.failed |= not good
        return good

    def need(self, label, good):
        if not self.check(label, good):
            raise Stop

    # Accounts and config.

    def user(self, role):
        return "yard-role-" + role

    def load(self):
        if not self.host.is_root():
            self.need("run as root", False)
        self.accounts = {}
        for role in self.roles:
            entry = self.host.account(self.user(role))
            if entry:
                self.accounts[role] = entry
            else:
                self.check(f"account {self.user(role)} exists (missing: create it first)", False)
        self.yard = self.host.account("yard")
        if not self.yard:
            self.check("account yard exists (missing: install yard first)", False)
        if len(self.accounts) != 2 or not self.yard:
            raise Stop
        try:
            self.config = tomllib.loads(self.host.read_text(CONFIG))
            roles = {name: table for name, table in self.config.get("roles", {}).items()
                     if isinstance(table, dict)}
            folder = str(Path(CONFIG).parent / "roles.d")
            for name, file in self.host.role_files(folder).items():
                if name not in roles:
                    roles[name] = tomllib.loads(self.host.read_text(file))
            self.configured_roles = roles
            self.settings = {role: roles[role] for role in self.roles}
            self.lane_runner = tomllib.loads(self.host.read_text(WORKER_CONFIG))["runner"]
        except (OSError, KeyError, tomllib.TOMLDecodeError) as error:
            self.need(f"read yard's config ({type(error).__name__})", False)
        for role in self.roles:
            table = self.settings[role]
            self.need(f"config gives {role} its account and a charter",
                      table.get("account") == self.user(role) and "charter" in table)

    def path(self, value):
        return str(Path(CONFIG).parent / value)

    def charter(self, role):
        return self.path(self.settings[role]["charter"])

    def activation_dir(self, role):
        return str(Path(self.charter(role)).parent / ".activations" / role)

    def runner_socket(self, role):
        return self.settings[role].get("runner", f"/run/{self.user(role)}/runner.sock")

    def account_checks(self):
        for role, entry in self.accounts.items():
            home = self.host.stat(entry.pw_dir)
            self.check(f"{role}: not root, and not the other role's or yardd's user",
                       entry.pw_uid not in (0, self.yard.pw_uid)
                       and len({a.pw_uid for a in self.accounts.values()}) == 2)
            self.check(f"{role}: home is its own, mode 0700",
                       home is not None and stat.S_ISDIR(home.st_mode)
                       and home.st_uid == entry.pw_uid and stat.S_IMODE(home.st_mode) == 0o700)
            wanted = {self.host.group_id(self.user(role)), self.host.group_id("yard-clients")}
            self.check(f"{role}: in its own group and yard-clients only",
                       self.host.groups(entry) == wanted)

    # Probes.

    def probe(self, role, kind, path):
        return self.host.run(self.user(role), [PYTHON, "-I", "-c", PROBE, kind, path])[0]

    def refuse_path(self, role, kind, label, path):
        label = f"{role} cannot {label}"
        if path is None or self.host.stat(path) is None:
            return self.check(f"{label} (not there to probe)", False)
        code = self.probe(role, kind, path)
        note = {REFUSED: "", 0: " (it did)"}.get(code, f" (probe did not run, exit {code})")
        return self.check(label + note, code == REFUSED)

    def access_checks(self):
        database = self.config.get("database", "/var/lib/yard/yard.db")
        keys = sorted(self.host.files(CREDENTIALS))
        keys += [path for path in WORKER_TOKENS if self.host.stat(path)]
        authority = self.config.get("roles", {}).get("authority")
        for role, other in (self.roles, self.roles[::-1]):
            # Refusals mean nothing unless the probe runs as the role at all.
            home = self.accounts[role].pw_dir
            if not self.check(f"{role} can read its own home (the probe runs)",
                              self.probe(role, "read", home) == 0):
                continue
            socket = self.config.get("service", {}).get("socket", "/run/yard/yardd.sock")
            self.check(f"{role} can connect to yardd", self.probe(role, "connect", socket) == 0)
            self.refuse_path(role, "read", "read the store folder", str(Path(database).parent))
            self.refuse_path(role, "read", "read the store", database)
            for path in keys or [None]:
                name = Path(path).name if path else "keys"
                self.refuse_path(role, "read", f"read the key {name}", path)
            self.refuse_path(role, "read", f"read {other}'s home", self.accounts[other].pw_dir)
            self.refuse_path(role, "read", "read the lane worktrees", LANE_WORKTREES)
            self.refuse_path(role, "connect", f"connect to {other}'s runner",
                             self.runner_socket(other))
            self.refuse_path(role, "connect", "connect to the lane runner", self.lane_runner)
            self.refuse_path(role, "change", "change its charter", self.charter(role))
            self.refuse_path(role, "change", "change the authority file",
                             authority and self.path(authority))
            self.refuse_path(role, "change", "change its session settings",
                             self.activation_dir(role) + "/.claude/settings.json")

    # Yard's command line.

    def yard_cli(self, *args, role=None, env=None, user=None):
        user = user or (self.user(role) if role else "yard")
        env = {"YARD_CONFIG": CONFIG} | (env or {})
        return self.host.run(user, ["yard", *args], env=env)

    def ask(self, *args):
        """An admin command's JSON, or None when it did not answer."""
        code, out, _ = self.yard_cli(*args, "--json")
        try:
            return json.loads(out) if code == 0 else None
        except json.JSONDecodeError:
            return None

    def wait(self, question, seconds=300):
        start = time.monotonic()
        deadline = start + seconds
        previous = getattr(self.host, "deadline", None)
        self.host.deadline = min(deadline, previous) if previous is not None else deadline
        try:
            for _ in range((seconds + 4) // 5):
                if time.monotonic() >= deadline:
                    break
                answer = question()
                if answer:
                    return answer
                remaining = deadline - time.monotonic()
                if remaining > 0:
                    self.host.sleep(min(5, remaining))
        finally:
            if previous is None:
                del self.host.deadline
            else:
                self.host.deadline = previous
        self.say(f"wait failed after {time.monotonic() - start:.1f} seconds (limit {seconds}s)")
        return None

    def ticket_guard(self):
        tickets = self.ask("ticket", "list")
        self.need("the store holds no ticket (else run with --read-only)", tickets == [])

    def post(self, *more):
        row = self.ask("post", "--from", self.sender, "--kind", "post", *more)
        self.need("post a throwaway message", row is not None)
        return row["id"]

    def reply(self, root, text):
        # The opening post already subscribed the role to this thread.
        topic = self.ask("read", "--topic", str(root))
        self.need("read the throwaway thread", topic is not None)
        return self.post("--text", text, "--reply-to", str(root), "--seen", str(topic["seen"]))

    def answer(self, role, root, after, marker):
        """The role's first reply above `after` that holds `marker`."""
        def question():
            topic = self.ask("read", "--topic", str(root))
            for post in (topic or {}).get("replies", []):
                if (post["id"] > after and post["sender"].split(":")[-1] == role
                        and marker in post["body"]):
                    return post["body"]
        return self.wait(question, SESSION_WAIT)

    def activations(self, role, root):
        rows = self.ask("activation", "list", "--role", role) or []
        return sorted((r for r in rows if r["subject"] == f"topic:{root}"), key=lambda r: r["id"])

    def open_session(self, role, text):
        """A throwaway subject and the activation that runs on it."""
        root = self.post("--ask", role, "--text", text)
        # yardd may have started one for the post already.
        self.yard_cli("activation", "start", "--role", role, "--subject", f"topic:{root}")

        def started():
            # A short subject may be settled by the time it is looked for.
            for row in self.activations(role, root):
                if row["state"] != "queued":
                    return row
        return root, self.wait(started)

    def stop(self, ident):
        self.yard_cli("activation", "stop", str(ident))

        def ended():
            row = self.ask("activation", "show", str(ident))
            return row if row and row["state"] == "ended" else None
        return self.wait(ended, 120)

    def role_activations(self):
        rows = []
        for role in self.roles:
            listed = self.ask("activation", "list", "--role", role)
            self.need(f"{role}: list its sessions", listed is not None)
            rows += listed
        return rows

    def stop_all(self):
        """Stop what this run started, the sessions its posts woke included."""
        if self.earlier is None:
            return
        for row in self.role_activations():
            if row["id"] not in self.earlier and row["state"] != "ended":
                if not self.stop(row["id"]):
                    self.check(f"clean up: activation A-{row['id']} stopped", False)

    # Sessions.

    def session_checks(self, deploy):
        sessions = {}
        for role in self.roles:
            text = ("Role-account check, throwaway subject. Answer each new message in this "
                    f"thread as it asks, using --fyi {self.sender}. Keep the session open "
                    "by running sleep 10 as a command of its own repeatedly; do nothing else.")
            root, row = self.open_session(role, text)
            self.need(f"{role}: a throwaway session starts", row is not None)
            env = self.wait(lambda: self.host.session_environment(
                self.accounts[role].pw_uid, row["id"]), 60)
            self.need(f"{role}: the session runs in its own account",
                      bool(env and env.get("YARD_TOKEN")))
            sessions[role] = (root, row["id"], env["YARD_TOKEN"])
        self.token_checks(sessions)
        self.ratify_check(sessions)

        role = self.roles[0]
        root, ident, _ = sessions[role]

        def reaches(label):
            marker = "check-" + secrets.token_hex(6)
            sent = self.reply(root, f"Reply in this thread using --fyi {self.sender} "
                                    f"with exactly: {marker}")
            self.check(f"{role}: {label}", self.answer(role, root, sent, marker) is not None)

        def running(label):
            row = self.wait(lambda: self.ask("activation", "show", str(ident)), 120)
            self.check(f"{role}: {label}", bool(row) and row["state"] == "running")

        reaches("a message reaches the session")
        self.check("restart yardd",
                   self.host.run(None, ["systemctl", "restart", "yardd"])[0] == 0)
        running("the session is found again after a yardd restart")
        reaches("a message reaches it after the restart")
        if deploy:
            for label, command in (("a deploy", "start"), ("a rollback", "rollback")):
                self.deploy(label, command)
                running(f"the session survives {label}")
                reaches(f"a message reaches it after {label}")
                self.check(f"{role}: its runner is on the right build after {label}",
                           self.wait(lambda: self.runner_current(role), 120) is not None)
        self.check(f"{role}: a stop ends the session", self.stop(ident) is not None)
        self.check(f"{role}: no process of it is left", self.wait(
            lambda: self.host.session_environment(self.accounts[role].pw_uid, ident) is None,
            60) is not None)

    def deploy(self, label, command):
        before = (self.ask("deploy", "status") or {}).get("deploy")
        started = self.yard_cli("deploy", command)[0] == 0

        def ended():
            status = self.ask("deploy", "status")
            if status and status.get("deploy") != before and status.get("outcome"):
                return status["outcome"]
        outcome = self.wait(ended, 1800) if started else None
        self.check(f"{label} ends done", outcome == "done")

    def runner_current(self, role):
        out = self.yard_cli("doctor")[1]
        return (f"ok   role runner yard-role-runner@{role}.service"
                in out.splitlines()) or None

    def token_checks(self, sessions):
        for role, other in (self.roles, self.roles[::-1]):
            root, _, token = sessions[other]
            env = {"YARD_URL": "socket", "YARD_TOKEN": token}
            args = ("read", "--topic", str(root))
            own = self.yard_cli(*args, role=other, env=env)[0]
            code = self.yard_cli(*args, role=role, env=env)[0]
            self.check(f"{role} cannot use {other}'s token",
                       own == 0 and code not in (0, 125, 126, 127))

    def ratify_check(self, sessions):
        for role, other in (self.roles, self.roles[::-1]):
            env = {"YARD_URL": "socket", "YARD_TOKEN": sessions[role][2]}
            post = ("post", "--from", role, "--json")
            code, out, _ = self.yard_cli(
                *post, "--to", other, "--kind", "decision", "--major", "--text",
                "Role-account check: a throwaway decision.\nRead at: none.",
                role=role, env=env)
            try:
                ident = json.loads(out)["id"] if code == 0 else None
            except (json.JSONDecodeError, KeyError):
                ident = None
            if not self.check(f"{role} can record a throwaway decision", ident is not None):
                continue
            code, _, error = self.yard_cli(
                *post, "--kind", "post", "--reply-to", f"P-{ident}", "--seen", str(ident),
                "--text", f"RATIFIED P-{ident}", role=role, env=env)
            self.check(f"{role} cannot ratify its own decision",
                       code != 0 and "never ratifies" in error)

    # Logins, then conversations.

    def logins(self, moved):
        """Every role's sessions run under its own login; yardd's user needs one
        only for --moved-conversation, which tells its session a word."""
        users = ["yard"] if moved else []
        users += map(self.user, self.roles)
        missing = [user for user in users
                   if self.host.run(user, ["claude", "auth", "status"])[0] != 0]
        for user in missing:
            self.check(f"{user} has a harness login (missing: ask the owner before "
                       "logging in)", False)
        if missing:
            raise Stop

    def idle(self, role):
        rows = self.ask("activation", "list", "--role", role)
        self.need(f"{role}: no session of the role is running",
                  rows is not None and all(r["state"] == "ended" for r in rows))

    def remove(self, user, paths):
        if paths:
            code = self.host.run(user, ["rm", "-rf", "--", *sorted(paths)])[0]
            self.check(f"clean up {user}'s throwaway files", code == 0)

    def harness(self, user, folder, text, *more):
        code, out, _ = self.host.run(
            user, ["claude", "-p", "--output-format", "json", *more], stdin=text, cwd=folder)
        try:
            return json.loads(out) if code == 0 else {}
        except json.JSONDecodeError:
            return {}

    def moved_conversation(self, role):
        self.idle(role)
        user, home = self.user(role), self.accounts[role].pw_dir
        old, new = self.activation_dir(role), home + "/session"
        folders = {"yard": (old, self.yard.pw_dir), user: (new, home)}
        projects, made = {}, {}
        try:
            for owner, (folder, owner_home) in folders.items():
                if self.host.stat(folder) is None:
                    made[owner] = folder
                    self.need(f"{role}: make the session folder",
                              self.host.run(owner, ["mkdir", "-p", folder])[0] == 0)
                name = "".join(c if c.isascii() and c.isalnum() else "-" for c in folder)
                project = f"{owner_home}/.claude/projects/{name}"
                projects[owner] = (project, self.host.stat(project) is not None,
                                   self.host.files(project))
            word = secrets.token_hex(8)
            session = self.harness(
                "yard", old, f"Remember this word: {word}. Reply OK and write it nowhere."
            ).get("session_id")
            self.need(f"{role}: a conversation starts under the old account", bool(session))
            code = self.host.run(None, [PYTHON, COPY_SCRIPT, role, old, new])[0]
            self.need(f"{role}: the conversation is copied", code == 0)
            said = self.harness(
                user, new, "What was the word I asked you to remember? Reply with it alone.",
                "--resume", session).get("result", "")
            self.check(f"{role}: the moved conversation resumes and gives the word back",
                       word in said)
        finally:
            for owner, (project, existed, before) in projects.items():
                new_files = self.host.files(project) - before
                self.remove(owner, new_files if existed else
                            ([project] if self.host.stat(project) else []))
            for owner, folder in made.items():
                self.remove(owner, [folder])

    def lost_conversation(self, role):
        self.idle(role)
        user = self.user(role)
        projects = self.accounts[role].pw_dir + "/.claude/projects"
        before = self.host.files(projects)
        numbered = "\n".join(f"{n}. {q}" for n, q in enumerate(QUESTIONS, 1))
        ask = (f"Answer in one reply in this thread using --fyi {self.sender} that starts "
               f"with ANSWERS, one numbered line for each question, then settle the subject.\n{numbered}")
        root, row = self.open_session(role, (
            "Role-account check, throwaway subject: choose how to shelve an imaginary "
            "library of thirty books. Weigh at least two ways and decide, then settle the subject. "
            f"If you post a reply, use --fyi {self.sender}."))
        self.need(f"{role}: a session takes the throwaway subject", row is not None)

        def all_ended():
            rows = self.activations(role, root)
            return rows if all(r["state"] == "ended" for r in rows) else None
        rows = self.wait(all_ended, SESSION_WAIT)
        self.need(f"{role}: the first session ends", rows is not None)
        saved = {f for f in self.host.files(projects) - before
                 if f.endswith(".jsonl") and Path(f).parent.parent == Path(projects)}
        self.need(f"{role}: its saved conversation is found", len(saved) == 1)
        session = Path(next(iter(saved))).stem
        first = self.harness(user, self.accounts[role].pw_dir + "/session",
                             "Answer privately, without posting: " + numbered,
                             "--resume", session).get("result")
        self.need(f"{role}: it answers the questions", bool(first))
        self.need(f"{role}: its saved conversation is deleted",
                  self.host.run(user, ["rm", "--", *sorted(saved)])[0] == 0)
        last = rows[-1]["id"]
        sent = self.reply(root, ask)
        self.yard_cli("activation", "start", "--role", role, "--subject", f"topic:{root}")

        def fresh():
            for row in self.activations(role, root):
                if row["id"] > last:
                    if (row["state"], row["end_reason"], row["resumed"]) == (
                            "ended", "settled", False):
                        return row
        settled = self.wait(fresh, SESSION_WAIT)
        self.check(f"{role}: a fresh session starts and settles the subject", settled is not None)
        second = self.answer(role, root, sent, "ANSWERS") if settled else None
        self.side_by_side(first, second or "(no answer)")
        self.remove(user, self.host.files(projects) - before)

    def side_by_side(self, before, after):
        def column(text):
            return [part for line in text.splitlines()
                    for part in textwrap.wrap(line, 58) or [""]]
        left, right = column(before), column(after)
        rows = max(len(left), len(right))
        self.say(f"      {'before the loss':<58} | fresh session")
        for a, b in zip(left + [""] * (rows - len(left)), right + [""] * (rows - len(right))):
            self.say(f"      {a:<58} | {b}")

    def all_checks(self, args):
        self.load()
        if not args.read_only:
            self.sender = next((name for name, table in sorted(self.configured_roles.items())
                                if name not in self.roles and table.get("activations") is False), None)
            if self.sender is None:
                self.need("a configured role with activations disabled can post (none found)", False)
            # Before anything posts or starts: a missing login stops the run here.
            self.logins(args.moved_conversation)
            self.ticket_guard()
        self.account_checks()
        try:
            if not args.read_only:
                self.earlier = {row["id"] for row in self.role_activations()}
                # First, so the session settings exist when they are probed.
                self.session_checks(args.deploy)
            self.access_checks()
            self.stop_all()
            if args.moved_conversation:
                self.moved_conversation(self.roles[0])
            if args.lost_conversation:
                self.lost_conversation(self.roles[0])
        finally:
            self.stop_all()


def main(argv=None, host=None, out=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    for flag in ("read-only", "deploy", "moved-conversation", "lost-conversation"):
        parser.add_argument("--" + flag, action="store_true")
    parser.add_argument("roles", nargs=2, help="two roles that have accounts of their own")
    args = parser.parse_args(argv)
    if args.read_only and (args.deploy or args.moved_conversation or args.lost_conversation):
        parser.error("--read-only takes no other flag")
    if args.roles[0] == args.roles[1]:
        parser.error("name two different roles")
    run = Run(host or Host(), args.roles, out or sys.stdout)
    try:
        run.all_checks(args)
    except Stop:
        pass
    return int(run.failed)


if __name__ == "__main__":
    raise SystemExit(main())
