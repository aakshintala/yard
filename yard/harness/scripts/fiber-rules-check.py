#!/usr/bin/env python3
"""Check Yard's standing rules against an installed Fiber, without a model.

Run from yard/: yard slot run -- python3 harness/scripts/fiber-rules-check.py
The scripted provider and a harmless stand-in yard command use a temporary home.
"""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


ALLOWED = [
    "post", "read", "react", "topic", "work", "resolve", "ticket", "note", "answer",
    "park", "unpark", "settle", "finding", "decision", "approve", "commitment",
    "journal", "lesson", "entry", "report", "shelf", "card", "page", "activation",
    "session list", "session show", "session search", "job show", "job wait", "status",
    "waits", "stats", "search", "query", "find", "guide", "skill", "help",
]
REVIEWED = [
    "gh", "slot run", "job run", "gh-token", "credential", "file get", "job output",
    "deploy", "tools", "restart", "host", "token", "owner", "config", "set", "caps",
    "pause", "resume", "backup", "import", "export",
]


def main():
    fiber = shutil.which("fiber")
    if not fiber:
        sys.exit("fiber is not installed")
    source = (Path(__file__).resolve().parents[1] / "src/fiber/rules.rs").read_text()
    commands = re.findall(r'"([a-z ]+)"', source.split("const COMMANDS:")[1].split("];")[0])
    if commands != ALLOWED:
        sys.exit("the standing rule list does not match the expected commands")
    print(subprocess.check_output([fiber, "--version"], text=True).strip())
    with tempfile.TemporaryDirectory(prefix="yard-fiber-rules-") as directory:
        root = Path(directory)
        home = root / "home"
        (home / ".fiber").mkdir(parents=True)
        rules = [dict(decision="allow", tool="shell", prefix="yard " + c) for c in commands]
        (home / ".fiber/rules").write_text("".join(
            json.dumps(r, separators=(",", ":")) + "\n" for r in rules
        ))
        (root / "review.json").write_text(json.dumps({"steps": [{"text": "allow"}] * 200}))
        binary = root / "bin"
        binary.mkdir()
        (binary / "yard").write_text("#!/bin/sh\nexit 0\n")
        (binary / "yard").chmod(0o755)
        (root / "input").write_text("input\n")
        cases = [("yard " + c + " --help", "standing_rule") for c in ALLOWED]
        cases += [("yard " + c + " --help", "reviewer") for c in REVIEWED]
        cases += [(c, "reviewer") for c in [
            "yard post --help; true", "yard post --help && true", "yard post --help || true",
            "yard post --help | cat", "yard post --help $(printf x)",
            "yard post --help `printf x`", "yard post --help $HOME", "X=1 yard post --help",
            "yard post --help > output", "yard post --help <<EOF\nhello\nEOF",
            "yard --json post --help",
        ]]
        # Prefix-only rules cannot exclude these flags: Yard's CLI refuses them.
        cases += [(c, "standing_rule") for c in [
            "yard post --help 2>&1", "yard post --help > /dev/null", "yard post --help < input",
            "yard post --direct", "yard post --config=x", "yard post --backup=x",
        ]]
        steps = [{"tool_calls": [{"name": "shell", "arguments": {
            "command": command, "unconfined": True,
        }}]} for command, _ in cases] + [{"text": "done"}]
        (root / "script.json").write_text(json.dumps({"steps": steps}))
        env = {"HOME": str(home), "FIBER_HOME": str(home / ".fiber"),
               "XDG_CONFIG_HOME": str(home / ".config"), "XDG_STATE_HOME": str(home / ".local/state"),
               "PATH": str(binary) + ":/usr/bin:/bin", "TMPDIR": directory}
        result = subprocess.run(
            [fiber, "ask", "--model", "scripted/script.json", "-c",
             "reviewer.model=scripted/review.json", "test"],
            cwd=root, env=env, text=True, capture_output=True, timeout=180, check=False,
        )
        events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        decisions = [event["payload"].get("decided_by") for event in events
                     if event.get("kind") == "permission_resolved"]
        mismatches = [(command, expected, actual) for (command, expected), actual
                      in zip(cases, decisions) if expected != actual]
        if result.returncode or len(decisions) != len(cases) or mismatches:
            sys.exit(f"Fiber rule check failed: exit={result.returncode}, "
                     f"decisions={len(decisions)}/{len(cases)}, "
                     f"mismatches={mismatches}, stderr={result.stderr}")
        print(f"{len(cases)} standing-rule and reviewer decisions matched")


if __name__ == "__main__":
    main()
