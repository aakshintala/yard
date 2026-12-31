#!/usr/bin/env python3
"""The short check of the six tools before a release (docs/design/release.md,
section 3).

  release_tools.py <candidate> [--checks FILE] [--settings FILE] [--logs DIR]

`<candidate>` is a published candidate's tag, `vX.Y.Z-rc.N`. Its archive for
this machine is fetched and checked against its sums, and its own `yard` and
`yardd` are what runs: nothing is built. Each tool in turn is looked for, its
login checked, given a role's session (`canary.py role`) and given the lane's
job of the day (`canary.py run`). A failed session or job is run once more.

Every tool's result, `passed`, `failed` or `not tested`, is then added to
`--checks` (`checks.jsonl` in the current folder, as `release.sh` reads it).
Exit 0 is all six passed, 1 a record with anything else in it, 2 an error of
the check itself, which writes no record.

The settings, `~/.config/yard/release-tools.json` unless named, say whose
logins are used. Each entry is optional:

  {"Claude Code": {"program": "/path/to/claude",
                   "env": {"HOME": "...", "CLAUDE_CONFIG_DIR": "..."}}}

`env` takes only the names in HOMES, each an absolute folder, never a key.
With no entry a tool runs as the user who started the check has it.

The logs stay on this machine, in a folder of their own that only its user can
read. They are searched for keys before the record is written; a key found is
an error. Nothing a tool wrote is printed. Standard library only.
"""
import argparse
import datetime
import io
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(os.path.dirname(HERE), "deploy")]
import canary  # noqa: E402
import checks_record  # noqa: E402
import release  # noqa: E402  (its gh calls and its check of a release's sums)

CANARY = os.path.join(HERE, "canary.py")
CONFIG = os.path.join(HERE, "canary", "config.json")

# Release.md section 3, "Time and cost": the role session's caps. The lane
# job's are the canary's own.
ROLE_SECS, ROLE_TOKENS = 600, 100000

ARCHIVES = {("Linux", "x86_64"): "yard-linux-x86_64.tar.gz",
            ("Linux", "aarch64"): "yard-linux-aarch64.tar.gz",
            ("Darwin", "arm64"): "yard-macos-arm64.tar.gz"}

# Each tool's program, its own check of a login (None: none is known) and the
# command that logs in (setup.md, section 3).
TOOLS = {
    "Claude Code": ("claude", ["auth", "status"], "claude auth login"),
    "Fiber": ("fiber", ["doctor"], "fiber login <name> --device"),
    "Grok Build": ("grok", ["whoami"], "grok login --device-auth"),
    "Codex": ("codex", ["login", "status"], "codex login --device-auth"),
    "Pi": ("pi", None, "pi auth login <provider>"),
    "Antigravity": ("agy", ["login", "--status"], "agy login --no-browser"),
}
# The homes the harness crate hands on to a session (harness/src/env.rs).
# Another name would check one login and run on a different one.
HOMES = ("HOME", "CLAUDE_CONFIG_DIR", "FIBER_HOME")
# Left out of a tool's environment: a key bills at API prices, and the
# caller's yard and code host are none of the tool's business.
DROPPED = re.compile(r"^YARD_|TOKEN|SECRET|PASSWORD|ACCESS_KEY|API_KEY")

LOGIN_REFUSED = re.compile(
    r"not (?:logged|signed) in|(?:log|sign) ?in again|please (?:run|log|sign)\b.*(?:login|in\b)"
    r"|unauthori[sz]ed|authentication (?:failed|required|error)|\b401\b", re.I)

# The shapes of values/src/values/secret_removal.rs. A bearer value is longer
# here, so that prose about one doesn't stop the check.
KEYS = {
    "private key": r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
    "GitHub token": r"gh[pousr]_[A-Za-z0-9]{36,}|gh[pousr]_[0-9]+_[A-Za-z0-9_\-]+(?:\.[A-Za-z0-9_\-]+){2}"
                    r"|github_pat_[A-Za-z0-9_]{22,}",
    "API key": r"sk-ant-[A-Za-z0-9_\-]{20,}|\bsk-[A-Za-z0-9_\-]{20,}|AIza[0-9A-Za-z_\-]{35}"
               r"|xox[abprs]-[A-Za-z0-9\-]{10,}",
    "bearer token": r"(?i:\bbearer)\s+[A-Za-z0-9._~+/=\-]{20,}",
    "AWS key": r"(?:AKIA|ASIA)[0-9A-Z]{16}\b",
}


class CheckError(Exception):
    """The check itself could not be done: no record is written."""


def fetch(tag, folder):
    """Put the candidate's `yard` and `yardd` in `folder`; its commit."""
    if release.parse_tag(tag)[1] is None:
        raise CheckError("name a candidate, vX.Y.Z-rc.N")
    name = ARCHIVES.get((platform.system(), platform.machine()))
    repo = json.loads(release.run(["gh", "repo", "view", "--json", "nameWithOwner"]))["nameWithOwner"]
    found = [r for r in release.releases(repo) if r["tag_name"] == tag and not r["draft"]]
    if len(found) != 1:
        raise CheckError("no published candidate has that tag")
    commit = found[0]["target_commitish"]
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise CheckError("the candidate names no full commit")
    files = release.verified_files(repo, found[0])
    if name not in files:
        raise CheckError("the candidate has no archive for this machine")
    with tarfile.open(fileobj=io.BytesIO(files[name]), mode="r:gz") as tar:
        for program in ("yard", "yardd"):
            entries = [m for m in tar.getmembers() if m.name == program]
            if len(entries) != 1 or not entries[0].isfile():
                raise CheckError("the archive has no single file " + program)
            path = os.path.join(folder, program)
            with open(path, "wb") as out:
                shutil.copyfileobj(tar.extractfile(entries[0]), out)
            os.chmod(path, 0o755)
            said = release.run([path, "--version"], env=release.CLEAN_ENV, cwd="/",
                               stdin=subprocess.DEVNULL, timeout=60)
            if commit[:12] not in said.decode():
                raise CheckError(program + " reports a different commit")
    return commit


def candidate_drivers(folder):
    try:
        out = release.run([os.path.join(folder, "yard"), "canary-run", "--drivers"],
                          env=release.CLEAN_ENV, cwd="/", stdin=subprocess.DEVNULL, timeout=60)
    except (release.Refusal, OSError, subprocess.TimeoutExpired):
        out = b""
    drivers = out.decode().split()
    if not drivers:
        raise CheckError("the candidate is too old: its yard has no canary-run")
    return drivers


def load_settings(path):
    """The settings at `path`, or the default file's; none is no entries."""
    default = os.path.join(os.path.expanduser("~"), ".config", "yard", "release-tools.json")
    if path is None and not os.path.exists(default):
        print("No settings: the tools run with the logins of the user who started this.")
        return {}
    with open(path or default) as f:
        settings = json.load(f)
    if not isinstance(settings, dict):
        raise CheckError("the settings are not an object")
    for tool, entry in settings.items():
        if tool not in TOOLS or not isinstance(entry, dict) or set(entry) - {"program", "env"}:
            raise CheckError("the settings take, for each of %s, program and env" % ", ".join(TOOLS))
        env = entry.get("env", {})
        if not isinstance(env, dict) or not all(
                k in HOMES and isinstance(v, str) and os.path.isabs(v) for k, v in env.items()):
            raise CheckError("the settings' env takes %s, each an absolute folder" % ", ".join(HOMES))
        if not isinstance(entry.get("program", ""), str):
            raise CheckError("a program in the settings is not a string")
    return settings


def role_command(driver, program, folder, config):
    return [sys.executable, "-I", CANARY, "role", driver, "--program", program, "--config", config,
            "--program-dir", folder, "--total-secs", str(ROLE_SECS), "--max-tokens", str(ROLE_TOKENS)]


def lane_command(driver, folder, config, series):
    return [sys.executable, "-I", CANARY, "run", "--driver", driver, "--config", config,
            "--program-dir", folder, "--series", series,
            # The daily run's lock: under the tool's HOME it would be another.
            "--lock", os.path.abspath(canary.lock_path())]


class Tool:
    """One tool's check: its steps, and what they took."""

    def __init__(self, name, settings, folder, logs):
        self.name, self.folder, self.logs = name, folder, logs
        self.key = checks_record.TOOL_VERSIONS[name]
        default, self.login_check, self.login = TOOLS[name]
        entry = settings.get(name, {})
        self.program = shutil.which(entry.get("program") or default)
        self.env = {k: v for k, v in os.environ.items() if not DROPPED.search(k)}
        self.env.update(entry.get("env", {}))
        self.version, self.notes = None, []
        # One entry per session or job started; None is "not reported".
        self.tokens, self.costs = [], []

    def ask(self, *args):
        """(exit code or None, stdout) of a short command of the tool's."""
        try:
            out = subprocess.run([self.program, *args], env=self.env, cwd="/", timeout=60, text=True,
                                 errors="replace", stdin=subprocess.DEVNULL,
                                 stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            return out.returncode, out.stdout
        except (OSError, subprocess.TimeoutExpired):
            return None, ""

    def path(self, step, attempt, end):
        return os.path.join(self.logs, "%s-%s-%d.%s" % (self.key, step, attempt, end))

    def start(self, command, step, attempt):
        """Run one step to its end, its output in the logs: exit and stdout.
        The step holds its own time caps. Stopping it from here would leave
        its `yardd` or its session running."""
        said, errors = self.path(step, attempt, "out"), self.path(step, attempt, "err")
        with open(said, "wb") as out, open(errors, "wb") as err:
            code = subprocess.run(command, env=self.env, cwd=self.logs, stdin=subprocess.DEVNULL,
                                  stdout=out, stderr=err).returncode
        with open(said, errors="replace") as f:
            return code, f.read()

    def spent(self, usage, cost):
        usage = usage or {}
        # The caps count input and output, so this does.
        self.tokens.append((usage.get("input") or 0) + (usage.get("output") or 0) or None)
        self.costs.append(cost or None)

    def login_refused(self, step, attempt):
        """For a tool with no check of its login: whether the step's log says
        that the login was the trouble."""
        if self.login_check:
            return False
        for end in ("out", "err", "jsonl"):
            path = self.path(step, attempt, end)
            if os.path.exists(path):
                with open(path, errors="replace") as f:
                    if LOGIN_REFUSED.search(f.read()):
                        return True
        return False

    def role(self, attempt, config):
        code, out = self.start(role_command(self.key, self.program, self.folder, config), "role", attempt)
        try:
            report = json.loads(out)
            result, steps = report["result"], report["steps"]
        except (ValueError, KeyError, TypeError):
            if self.login_refused("role", attempt):
                return "not tested", self.not_logged_in()
            return "failed", "the role's session gave no report (exit %d)" % code
        if result == "cannot_run":
            return "cannot run", "yard can't run a role on it yet"
        self.spent(report.get("tokens"), report.get("cost_usd"))
        if result == "passed":
            self.notes += ["optional part %s: %s" % (s["name"], s["result"])
                           for s in steps if s["result"] != "passed"]
            return "passed", ""
        if result == "unavailable":
            return "not tested", "the provider is down or out of quota"
        if self.login_refused("role", attempt):
            return "not tested", self.not_logged_in()
        if report.get("stopped_at"):
            cap = {"time": "time", "tokens": "token"}[report["stopped_at"]]
            return "failed", "the role's session was stopped at the %s cap" % cap
        missed = [s["name"] for s in steps if s["required"] and s["result"] != "passed"]
        return "failed", "the role's session failed: " + ", ".join(missed)

    def lane(self, attempt, config):
        series = self.path("lane", attempt, "jsonl")
        code, _ = self.start(lane_command(self.key, self.folder, config, series), "lane", attempt)
        try:
            with open(series) as f:
                row = json.loads(f.read())
        except (OSError, ValueError):
            row = None
        if code not in (0, 1) or row is None:
            raise CheckError("the lane's job of %s could not be started (exit %d): see %s" % (
                self.name, code, os.path.basename(self.path("lane", attempt, "err"))))
        self.spent(row, row["cost_usd"])
        cap = {"turns": "turn", "tokens": "token"}.get(row["capped"])
        if row["reason"] == "the run ended by the timed_out watchdog":
            cap = "time"
        if row["result"] == "ok":
            if cap:
                self.notes.append("the lane's job was stopped at the %s cap" % cap)
            return "passed", ""
        if row["result"] == "unavailable":
            return "not tested", "the provider is down or out of quota"
        if self.login_refused("lane", attempt):
            return "not tested", self.not_logged_in()
        return "failed", ("the lane's job was stopped at the %s cap" % cap if cap else "the lane's job failed")

    def not_logged_in(self):
        return "not logged in: run `%s`" % self.login

    def twice(self, step, config):
        """A step's result, run once more if it fails."""
        result, why = step(1, config)
        if result == "failed":
            self.notes.append("run once more: " + why)
            result, why = step(2, config)
        return result, why

    def check(self, drivers):
        """The tool's result and why."""
        if not self.program:
            return "not tested", "its program is not there"
        _, said = self.ask("--version")
        version = re.search(r"\d+(?:\.\d+)+(?:-[a-z]+(?:\.?\d+)?)?", said)
        self.version = version[0][:64] if version else None
        if self.key not in drivers:
            return "not tested", "no driver for it in this build"
        if self.login_check and self.ask(*self.login_check)[0] != 0:
            return "not tested", self.not_logged_in()
        with open(CONFIG) as f:
            config = json.load(f)
        if self.key not in config["drivers"]:
            raise CheckError("eval/canary/config.json names no model for " + self.name)
        config["drivers"] = {self.key: dict(config["drivers"][self.key], program=self.program)}
        path = os.path.join(self.logs, self.key + "-config.json")
        with open(path, "w") as f:
            json.dump(config, f)
        role, why = self.twice(self.role, path)
        if role == "not tested":
            return role, why
        # A role and a lane start a tool in different ways: either can break
        # alone, so a role's failure, or none to run, doesn't end the check.
        lane, lane_why = self.twice(self.lane, path)
        if "failed" in (role, lane):
            return "failed", "; ".join(w for r, w in ((role, why), (lane, lane_why)) if r != "passed")
        if role == "cannot run":
            return "not tested", "; ".join(filter(None, (why, lane_why)))
        return lane, lane_why


def total(values):
    """The sum, or None when one of them was not reported."""
    return None if not values or None in values else sum(values)


def spend(tool, secs):
    tokens, cost = total(tool.tokens), total(tool.costs)
    return "%d s, %s, %s" % (
        secs,
        "tokens not reported" if tokens is None else "%d tokens" % tokens,
        "cost not reported" if cost is None else "cost $%.4f" % cost)


def search_logs(logs):
    for at, _, names in os.walk(logs):
        for name in sorted(names):
            with open(os.path.join(at, name), errors="replace") as f:
                text = f.read()
            for kind, shape in KEYS.items():
                if re.search(shape, text):
                    raise CheckError("the log %s holds a %s: delete it and replace the key" % (name, kind))


def run(args, folder):
    settings = load_settings(args.settings)
    release.local_records(release.Path(args.checks))  # a broken record file stops it before any spending
    commit = fetch(args.candidate, folder)
    drivers = candidate_drivers(folder)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    os.makedirs(args.logs, exist_ok=True)
    logs = tempfile.mkdtemp(prefix="%s-%s-" % (args.candidate, stamp), dir=args.logs)
    print("Logs: " + logs)
    results = []
    for name in TOOLS:
        tool, started = Tool(name, settings, folder, logs), time.monotonic()
        result, why = tool.check(drivers)
        results.append((tool, result))
        print("%-12s %-10s %s%s" % (name, result, spend(tool, time.monotonic() - started),
                                    " (%s)" % why if why else ""), flush=True)
        for note in tool.notes:
            print("%-12s   note: %s" % ("", note), flush=True)
    search_logs(logs)
    for tool, result in results:
        checks_record.add_line(args.checks, commit, "tools", result,
                               {tool.key: tool.version} if tool.version else {}, tool.name)
    count = {r: sum(x == r for _, x in results) for r in checks_record.RESULTS}
    print(", ".join("%d %s" % (count[r], r) for r in checks_record.RESULTS))
    return 0 if count["passed"] == len(results) else 1


def main(argv=None):
    state = os.environ.get("XDG_STATE_HOME") or os.path.join(os.path.expanduser("~"), ".local", "state")
    p = argparse.ArgumentParser(description="The short check of the six tools before a release.")
    p.add_argument("candidate", help="a published candidate's tag, vX.Y.Z-rc.N")
    p.add_argument("--checks", default="checks.jsonl")
    p.add_argument("--settings")
    p.add_argument("--logs", default=os.path.join(state, "yard", "release-tools"))
    args = p.parse_args(argv)
    args.checks, args.logs = os.path.abspath(args.checks), os.path.abspath(args.logs)
    folder = tempfile.mkdtemp(prefix="yard-candidate-")
    try:
        return run(args, folder)
    except (CheckError, release.Refusal, OSError, ValueError, KeyError, tarfile.TarError,
            subprocess.TimeoutExpired) as e:
        print("release_tools: %s; no record written" % e, file=sys.stderr)
        return 2
    finally:
        shutil.rmtree(folder, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
