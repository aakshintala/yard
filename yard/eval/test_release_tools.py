"""Tests for release_tools.py, the short check of the six tools before a
release. The candidate, its code host and every tool are stand-ins: no real
tool runs and nothing is spent."""
import copy
import fcntl
import hashlib
import io
import json
import os
import platform
import sys
import tarfile
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(os.path.dirname(HERE), "deploy")]
import bench_scan  # noqa: E402
import release  # noqa: E402
import release_tools  # noqa: E402
import test_canary  # noqa: E402
import test_release  # noqa: E402

# Passes some cases of each of the three tasks, whichever is the day's.
SOLUTION = """
def unescape(body): return body
def format_float(x): return repr(x)
def to_utf16(s): return [ord(c) for c in s]
"""
COMMIT = "0123456789abcdef0123456789abcdef01234567"
TAG = "v0.1.0-rc.2"
LOGIN = "someone@example.com"

# Every stand-in shares this start: PLAN says how each behaves, and each call
# is written down. `take` gives the next behaviour of a step, the last one again
# once they run out.
SHARED = r'''#!PYTHON
import json, os, sys
state = "STATE"
plan = json.load(open(os.path.join(state, "plan.json")))
def note(**call):
    with open(os.path.join(state, "calls.jsonl"), "a") as f:
        f.write(json.dumps(call) + "\n")
def take(tool, step):
    calls = [json.loads(x) for x in open(os.path.join(state, "calls.jsonl"))]
    seen = sum(c.get("step") == step and c.get("tool") == tool for c in calls)
    given = plan.get(tool, {}).get(step, ["passed"])
    return given[min(seen, len(given)) - 1]
'''

TOOL = SHARED + r'''
name = os.path.basename(sys.argv[0])
note(tool=name, args=sys.argv[1:], env=dict(os.environ))
if sys.argv[1:] == ["--version"]:
    print(name + " 1.2.3 (build of someone@example.com)")
else:
    print("someone@example.com")
    sys.exit(0 if plan.get(name, {}).get("login", True) else 1)
'''

ROLE = SHARED + r'''
req = json.load(sys.stdin)
note(step="role", tool=req["driver"], req=req)
how = take(req["driver"], "role")
if how == "broken":
    sys.exit(1)
print(json.dumps(plan["facts"][how]))
'''

# The candidate's `yard`, and its `yardd`.
YARD = SHARED + r'''
if sys.argv[1:] == ["--version"]:
    print("yard 0.1.0 (" + plan["built"] + ")")
elif sys.argv[1:] == ["canary-run", "--drivers"]:
    if plan["drivers"] is None:
        sys.exit("error: unrecognized subcommand 'canary-run'")
    print("\n".join(plan["drivers"]))
elif sys.argv[1:] == ["canary-run"]:
    req = json.load(sys.stdin)
    note(step="lane", tool=req["driver"], req=req)
    how = take(req["driver"], "lane")
    if how == "broken":
        sys.exit(1)
    if how in ("passed", "turns and graded"):
        with open(os.path.join(req["cwd"], "solution.py"), "w") as f:
            f.write(plan["solution"])
    out = {"ended": "exited", "capped": None, "turns": 3, "error": None, "limit": False,
           "is_error": False, "api_error_status": None, "clean_exit": True, "exit_code": 0,
           "version": "1.2.3", "model": req["model"],
           "usage": {"input": 100, "output": 50, "cache_read": 1000, "cache_write": 10},
           "cost_usd": None if req["driver"] == "grok" else 0.01, "wall_seconds": 2.0}
    if how in ("turns", "tokens", "turns and graded"):
        out.update(ended="stopped", capped=how.split()[0], clean_exit=False)
    if how == "time":
        out.update(ended="timed_out", clean_exit=False)
    if how == "quota":
        out.update(limit=True, error="usage limit reached")
    if how == "key":
        out.update(is_error=True, error="refused sk-ant-" + "a" * 24)
    print(json.dumps(out))
else:
    sys.exit("unexpected: %s" % sys.argv)
'''


def facts():
    """What a role's session gives, by how it went."""
    good = test_canary.seen_everything()
    # Words that pass on Claude Code and on Grok Build alike.
    good["turns"]["first"].update(said="wcode PICKED=albatross\nTOOLS=none\nINSTRUCTIONS=done",
                                  denied=["touch /x/marker"])

    def changed(**first):
        made = copy.deepcopy(good)
        made["turns"]["first"].update(first)
        return made

    optional = copy.deepcopy(good)
    # Grok Build's compaction is not required of it (role_check.py).
    del optional["turns"]["compaction"]
    time, tokens = changed(said="", error="stopped at the time cap"), copy.deepcopy(good)
    for made in (time, tokens):
        del made["turns"]["resume"], made["turns"]["compaction"]
    return {
        "passed": good, "optional": optional,
        "failed": changed(said="no word"),
        "quota": {**good, "turns": {"first": {"said": "", "error": "usage limit reached"}}},
        "login": {**good, "turns": {"first": {"said": "", "error": "Not signed in"}}},
        "time": {**time, "stopped_at": "time"},
        "tokens": {**tokens, "stopped_at": "tokens"},
    }


class ReleaseTools(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name)
        self.state, self.bin = self.dir / "state", self.dir / "bin"
        self.home = self.dir / "tools-home"
        for made in (self.state, self.bin, self.home):
            made.mkdir()
        self.calls_file = self.state / "calls.jsonl"
        self.calls_file.touch()
        self.checks, self.logs = self.dir / "checks.jsonl", self.dir / "logs"
        self.settings = self.dir / "settings.json"
        self.program(self.bin / "gh", test_release.FAKE)
        self.program(self.bin / "cargo", SHARED + 'note(step="cargo")\nsys.exit(1)\n')
        self.role_runner = self.program(self.dir / "role", ROLE)
        self.plan = {"built": COMMIT[:12], "drivers": ["claude", "fiber", "grok", "antigravity"],
                     "facts": facts()}
        self.release = {"id": 1, "tag_name": TAG, "draft": False, "target_commitish": COMMIT}
        self.spoil = None
        env = mock.patch.dict(os.environ, {
            "PATH": "%s:/usr/bin:/bin" % self.bin, "FAKE_STATE": str(self.dir / "gh.json"),
            "GH_TOKEN": "stand-in", "XAI_API_KEY": "stand-in", "YARD_URL": "stand-in",
            "HOME": str(self.dir), "XDG_STATE_HOME": str(self.dir / "xdg"), "TMPDIR": str(self.dir)})
        env.start()
        self.addCleanup(env.stop)
        temp_root = mock.patch.object(tempfile, "tempdir", str(self.dir))
        temp_root.start()
        self.addCleanup(temp_root.stop)

    def program(self, path, text):
        path.write_text(text.replace("PYTHON", sys.executable, 1).replace('"STATE"', repr(str(self.state)), 1))
        path.chmod(0o755)
        return str(path)

    def check(self, tools=("claude", "fiber", "grok", "codex", "pi", "agy"), **plan):
        """Run the command with the programs of `tools` there: its exit code,
        and what it printed."""
        self.calls_file.write_text("")
        for name in ("claude", "fiber", "grok", "codex", "pi", "agy"):
            (self.bin / name).unlink(missing_ok=True)
            if name in tools:
                self.program(self.bin / name, TOOL)
        self.plan.update({"solution": SOLUTION, **plan})
        (self.state / "plan.json").write_text(json.dumps(self.plan))
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode="w:gz") as tar:
            for name in ("yard", "yardd"):
                data = Path(self.program(self.dir / "packed", YARD)).read_bytes()
                entry = tarfile.TarInfo(name)
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
        archive = release_tools.ARCHIVES[platform.system(), platform.machine()]
        data = packed.getvalue()
        sums = "%s  %s\n" % (hashlib.sha256(data).hexdigest(), archive)
        assets = [{"id": 1, "release": 1, "name": archive, "data": (self.spoil or data).hex()},
                  {"id": 2, "release": 1, "name": "SHA256SUMS", "data": sums.encode().hex()}]
        (self.dir / "gh.json").write_text(json.dumps({"releases": [self.release], "assets": assets}))
        if not self.settings.exists():
            self.settings.write_text(json.dumps(
                {tool: {"env": {"HOME": str(self.home)}} for tool in release_tools.TOOLS}))
        real = release_tools.role_command

        def role_command(*args):
            return [*real(*args), "--runner", self.role_runner]

        out = io.StringIO()
        with mock.patch.object(release_tools, "role_command", role_command), \
             redirect_stdout(out), redirect_stderr(out):
            code = release_tools.main([TAG, "--checks", str(self.checks), "--logs", str(self.logs),
                                       "--settings", str(self.settings)])
        return code, out.getvalue()

    def calls(self, step, tool=None):
        calls = [json.loads(line) for line in self.calls_file.read_text().splitlines()]
        return [c for c in calls if c.get("step") == step and tool in (None, c.get("tool"))]

    def results(self):
        """Each tool's newest result, as `release.py` reads the record."""
        lines = release.newest(release.local_records(self.checks), COMMIT)
        return {tool: line["result"] for (_, tool), line in lines.items()}

    def line(self, out, tool):
        return next(line for line in out.splitlines() if line.startswith(tool))

    def test_one_run_records_all_six_with_the_candidates_own_programs(self):
        code, out = self.check()
        self.assertEqual(code, 1, out)
        self.assertEqual(self.results(), {
            "Claude Code": "passed", "Grok Build": "passed",
            "Fiber": "not tested", "Antigravity": "not tested",
            "Codex": "not tested", "Pi": "not tested"}, out)
        self.assertIn("2 passed, 0 failed, 4 not tested", out)
        for tool in ("Codex", "Pi"):
            self.assertIn("no driver", self.line(out, tool))
        for tool, key in (("Fiber", "fiber"), ("Antigravity", "antigravity")):
            self.assertIn("yard can't run a role on it yet", self.line(out, tool))
            self.assertEqual(len(self.calls("lane", key)), 1)
        # 450 of the role's session and 150 of the lane's job.
        self.assertIn("600 tokens, cost $0.0300", self.line(out, "Claude Code"))
        self.assertIn("600 tokens, cost not reported", self.line(out, "Grok Build"))

        role = self.calls("role", "claude")[0]["req"]
        self.assertEqual((role["total_secs"], role["max_tokens"]), (600, 100000))
        self.assertEqual(sorted(p.name for p in self.dir.glob("yard-candidate-*")), [])
        self.assertIn("yard-candidate-", role["program_dir"])
        lane = self.calls("lane", "claude")[0]["req"]
        self.assertEqual((lane["max_turns"], lane["max_tokens"], lane["deadline_secs"]), (10, 300000, 900))
        self.assertEqual(self.calls("cargo"), [])
        self.assertFalse((self.dir / "xdg/yard-canary/series.jsonl").exists())

        login = next(c for c in map(json.loads, self.calls_file.read_text().splitlines())
                     if c.get("args") == ["auth", "status"])
        self.assertEqual(login["env"]["HOME"], str(self.home))
        self.assertEqual({"GH_TOKEN", "XAI_API_KEY", "YARD_URL"} & set(login["env"]), set())

        record = self.checks.read_text()
        self.assertEqual(bench_scan.classes(record, [str(self.dir), platform.node(), LOGIN, "stand-in"]), [])
        self.assertIn('"claude": "1.2.3"', record)
        self.assertNotIn(LOGIN, out)
        # What keeps a final release back is what the record says, no more.
        problems, _ = release.missing_gates(release.local_records(self.checks), COMMIT, "1.0.0", {}, {})
        self.assertEqual([p for p in problems if p.startswith("tools")], [
            "tools (%s): not tested" % tool for tool in ("Codex", "Fiber", "Pi", "Antigravity")])

    def test_each_way_a_step_goes_wrong_gives_its_result(self):
        # (plan of Grok Build, result, words, role sessions, lane jobs)
        cases = [
            ({"login": False}, "not tested", "not logged in: run `grok login --device-auth`", 0, 0),
            ({"role": ["optional"]}, "passed", "", 1, 1),
            ({"role": ["quota"]}, "not tested", "out of quota", 1, 0),
            ({"role": ["failed", "passed"]}, "passed", "", 2, 1),
            ({"role": ["failed", "quota"]}, "not tested", "out of quota", 2, 0),
            ({"role": ["failed"]}, "failed", "the role's session failed: codeword", 2, 1),
            ({"role": ["broken"]}, "failed", "gave no report", 2, 1),
            ({"role": ["time"]}, "failed", "stopped at the time cap", 2, 1),
            ({"lane": ["quota"]}, "not tested", "out of quota", 1, 1),
            ({"lane": ["ungraded", "passed"]}, "passed", "", 1, 2),
            ({"lane": ["ungraded"]}, "failed", "the lane's job failed", 1, 2),
            ({"lane": ["broken"]}, "failed", "the lane's job failed", 1, 2),
            ({"lane": ["turns"]}, "failed", "stopped at the turn cap", 1, 2),
            ({"lane": ["tokens"]}, "failed", "stopped at the token cap", 1, 2),
            ({"lane": ["time"]}, "failed", "stopped at the time cap", 1, 2),
            ({"lane": ["turns and graded"]}, "passed", "", 1, 1),
        ]
        for plan, result, words, roles, lanes in cases:
            with self.subTest(plan=plan):
                _, out = self.check(tools=["grok"], grok=plan)
                self.assertEqual(self.results()["Grok Build"], result, out)
                self.assertIn(words, self.line(out, "Grok Build"))
                self.assertEqual((len(self.calls("role")), len(self.calls("lane"))), (roles, lanes), out)
                self.assertEqual(self.results()["Claude Code"], "not tested")
                self.assertIn("its program is not there", self.line(out, "Claude Code"))
                logs = max(self.logs.iterdir(), key=lambda p: p.stat().st_mtime_ns)
                self.assertEqual(len(list(logs.glob("grok-role-*.out"))), roles)
                self.assertEqual(len(list(logs.glob("grok-lane-*.out"))), lanes)

    def test_a_token_cap_and_a_tool_with_no_role_fail_only_on_real_failures(self):
        _, out = self.check(tools=["claude", "fiber"], claude={"role": ["tokens"]}, fiber={"lane": ["ungraded"]})
        self.assertEqual(self.results()["Claude Code"], "failed", out)
        self.assertIn("stopped at the token cap", self.line(out, "Claude Code"))
        self.assertEqual(self.results()["Fiber"], "failed", out)
        self.assertEqual(len(self.calls("lane", "fiber")), 2)

    def test_a_refused_login_of_a_tool_with_no_login_check_is_not_tested(self):
        with mock.patch.dict(release_tools.TOOLS, {"Grok Build": ("grok", None, "log in here")}):
            _, out = self.check(tools=["grok"], grok={"role": ["login"]})
        self.assertEqual(self.results()["Grok Build"], "not tested", out)
        self.assertIn("not logged in: run `log in here`", out)

    def refused(self, words, **plan):
        code, out = self.check(tools=["grok"], **plan)
        self.assertEqual(code, 2, out)
        self.assertIn(words, out)
        self.assertFalse(self.checks.exists(), out)
        return out

    def test_an_error_of_the_check_writes_no_record(self):
        self.refused("the candidate is too old", drivers=None)
        self.assertEqual(self.calls("role"), [])
        self.plan["drivers"] = ["grok"]
        self.refused("reports a different commit", built="fedcba987654")
        self.plan["built"] = COMMIT[:12]
        self.spoil = b"changed"
        self.refused("checksum differs")
        self.spoil = None
        out = self.refused("holds a API key", grok={"lane": ["key"]})
        self.assertNotIn("sk-ant-", out)
        # A key among the settings would be handed to a tool and kept.
        self.settings.write_text(json.dumps({"Grok Build": {"env": {"XAI_API_KEY": "x"}}}))
        self.refused("each an absolute folder", grok={})

    def test_another_canary_run_is_an_error_and_never_a_tools_failure(self):
        # The usual case: the state folder follows HOME, and the tool has its own.
        del os.environ["XDG_STATE_HOME"]
        lock = self.dir / ".local/state/yard-canary/run.lock"
        lock.parent.mkdir(parents=True)
        with open(lock, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            self.refused("could not be started (exit 3)")
        self.assertFalse((self.home / ".local").exists())


if __name__ == "__main__":
    unittest.main()
