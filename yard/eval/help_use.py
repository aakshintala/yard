#!/usr/bin/env python3
"""How often role sessions open a help page, from a copy of yard's store.

  help_use.py --db yard.db [--since YYYY-MM-DD[THH:MM]] [--until ...]

A role session is a session log run of kind `activation` started in
[since, until), times in UTC. A help call is a tool call whose input runs
`yard help` or `yard ... --help` or `-h`. `help_share` is the bytes of those
calls' results over the bytes of everything read: prompts, the model's text
and each tool call's input and result, the parts of a result the log left
out counted by their recorded size. Run it once for a window before a change
is deployed and once for a window after. Prints JSON. Standard library only.
"""
import argparse
import datetime
import json
import re
import sqlite3
import sys

HELP = re.compile(r"""\byard\b(?:[ \t]+help\b|[^|;&\n"'\\]*?[ \t](?:--help|-h)(?![\w-]))""")


def millis(text):
    at = datetime.datetime.fromisoformat(text)
    return int(at.replace(tzinfo=datetime.timezone.utc).timestamp() * 1000)


def command(text):
    """The command a tool call ran, or "" for a call that runs none."""
    try:
        value = json.loads(text).get("command", "")
    except (ValueError, AttributeError):
        # An input the log cut is no longer JSON.
        return text if text.startswith('{"command"') else ""
    return value if isinstance(value, str) else ""


def measure(db, since=0, until=sys.maxsize):
    runs = "SELECT id FROM session_runs WHERE kind = 'activation' AND started_at >= ? AND started_at < ?"
    sessions = db.execute(f"SELECT COUNT(*) FROM ({runs})", (since, until)).fetchone()[0]
    opened, calls, help_bytes, read_bytes = set(), 0, 0, 0
    events = db.execute(
        f"SELECT run, kind, text, meta FROM session_events WHERE run IN ({runs}) "
        "AND kind IN ('told', 'said', 'tool')",
        (since, until),
    )
    for run, kind, text, meta in events:
        read_bytes += len(text.encode())
        if kind != "tool":
            continue
        meta = json.loads(meta)
        result = len(str(meta.get("result") or "").encode()) + int(meta.get("left_out") or 0)
        read_bytes += result
        if HELP.search(command(text)):
            opened.add(run)
            calls += 1
            help_bytes += result
    return {
        "sessions": sessions,
        "sessions_with_help": len(opened),
        "help_calls": calls,
        "help_share": round(help_bytes / read_bytes, 4) if read_bytes else None,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--db", required=True, help="a copy of yard.db")
    parser.add_argument("--since", type=millis, default=0)
    parser.add_argument("--until", type=millis, default=sys.maxsize)
    args = parser.parse_args(argv)
    db = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True)
    print(json.dumps(measure(db, args.since, args.until), indent=2))


if __name__ == "__main__":
    main()
