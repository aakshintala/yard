"""Check what a role session sees of a capped command output, on real Claude Code.

Runs `claude -p` twice with BASH_MAX_OUTPUT_LENGTH set (the cap a role's
`command_output_max_chars` sets): once for a command that succeeds and prints
5000 lines, once for the same command ending in exit 3. For each it reports the
size of the tool result the session sees, whether the result names a saved file,
and whether that file holds the omitted bytes exactly.

Exits 0 when the success case is bounded, names its file and the file matches
`seq 1 5000` byte for byte, and the failure case keeps the start of its output
and not the last line, with no note or file. Seen on Claude Code 2.1.354 keeps
only the start; 2.1.337 keeps a stretch past it too, which this check accepts,
and the script prints the version. Costs model tokens; needs a signed-in claude.

    python3 -I yard/eval/command_output_cap.py [--cap 8000]
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile

EXPECTED = "".join(f"{i}\n" for i in range(1, 5001)).encode()


def run_session(cap, command, workdir):
    env = dict(os.environ, BASH_MAX_OUTPUT_LENGTH=str(cap))
    prompt = (
        f"Run exactly this one bash command, once, and nothing else: {command} . "
        "Then reply with just DONE."
    )
    out = subprocess.run(
        [
            "claude", "-p", prompt, "--max-turns", "4",
            "--output-format", "stream-json", "--verbose",
            "--allowedTools", "Bash", "--permission-mode", "bypassPermissions",
        ],
        cwd=workdir, env=env, capture_output=True, text=True, timeout=280,
    ).stdout
    for line in out.splitlines():
        try:
            message = json.loads(line).get("message") or {}
        except (json.JSONDecodeError, AttributeError):
            continue
        for part in message.get("content") or []:
            if isinstance(part, dict) and part.get("type") == "tool_result":
                content = part.get("content")
                if isinstance(content, str):
                    return content
                return "".join(p.get("text", "") for p in content or [] if isinstance(p, dict))
    return None


def failure_keeps_only_start(fail, cap):
    """True when a failed command's result is `Exit code 3` and then a cut prefix of
    `seq 1 5000`: nothing else (no note, no path, no tail), and cut before the end."""
    header = "Exit code 3\n"
    if not fail.startswith(header):
        return False
    body = fail[len(header):]
    expected = EXPECTED.decode()
    return (
        0 < len(body) < len(expected)
        and expected.startswith(body)
        and len(fail) <= cap + 2000
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cap", type=int, default=8000)
    args = parser.parse_args()
    workdir = tempfile.mkdtemp(prefix="cap-check-", dir=os.environ.get("TMPDIR"))

    ok = run_session(args.cap, "seq 1 5000", workdir)
    fail = run_session(args.cap, "seq 1 5000; exit 3", workdir)

    bounded = ok is not None and len(ok) <= args.cap + 2000
    match = re.search(r"Full output saved to: (\S+)", ok or "")
    recovered = False
    if match and os.path.exists(match.group(1)):
        with open(match.group(1), "rb") as f:
            recovered = f.read() == EXPECTED
    print(f"success: inline {len(ok or '')} chars, bounded={bounded}, "
          f"names file={bool(match)}, file exact={recovered}")

    fail = fail or ""
    fail_names_file = "Full output saved to" in fail
    fail_head = failure_keeps_only_start(fail, args.cap)
    print(f"failure: inline {len(fail)} chars, names file={fail_names_file}, "
          f"start only={fail_head}")
    version = subprocess.run(["claude", "--version"], capture_output=True, text=True).stdout.strip()
    print(f"claude: {version}")

    return 0 if (bounded and recovered and fail_head and not fail_names_file) else 1


if __name__ == "__main__":
    sys.exit(main())
