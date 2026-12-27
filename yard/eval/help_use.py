#!/usr/bin/env python3
"""How often role sessions open a help page, from a copy of yard's store.

  help_use.py --db yard.db [--since YYYY-MM-DD[THH:MM]] [--until ...]

A role session is a session log run of kind `activation` started in
[since, until), times in UTC. A run whose log was pruned cannot be read: it
is counted as `sessions_pruned` and in nothing else. A help call is a tool
call that runs `yard help` or `yard ... --help` or `-h`. `help_share` is the bytes of those
calls' results over the bytes of everything read: prompts, the model's text
and each tool call's input and result, the parts of a result the log left
out counted by their recorded size; for a help call whose input was cut too,
that size is not counted as help. Run it once for a window before a change
is deployed and once for a window after. Prints JSON. Standard library only.
"""
import argparse
import datetime
import json
import re
import shlex
import sqlite3
import sys

# Words that may stand before the command a shell runs.
PREFIXES = {"!", "{", "command", "do", "elif", "else", "env", "exec", "if", "nohup",
            "then", "time", "timeout", "until", "while"}
ASSIGNMENT = re.compile(r"[A-Za-z_]\w*=")
HEREDOC = re.compile(r"""<<-?[ \t]*(['"]?)([A-Za-z_]\w*)\1([^\n]*)\n.*?^[ \t]*\2$""", re.S | re.M)
CUT_COMMAND = re.compile(r'''\{\s*"command"\s*:\s*"((?:[^"\\]|\\.)*)''')


def millis(text):
    at = datetime.datetime.fromisoformat(text)
    return int(at.replace(tzinfo=datetime.timezone.utc).timestamp() * 1000)


def command(text):
    """The command a tool call ran, or "" for a call that runs none, and
    whether the log cut the call's input."""
    try:
        value = json.loads(text).get("command", "")
    except AttributeError:
        return "", False
    except ValueError:
        # An input the log cut is no longer JSON: read the start it kept.
        kept = CUT_COMMAND.match(text)
        if not kept:
            return "", True
        body = re.sub(r"\\u[0-9a-fA-F]{0,3}$", "", kept[1])
        return json.loads(f'"{body}"', strict=False), True
    return (value if isinstance(value, str) else ""), False


def simple_commands(text):
    """The words of each command a shell line runs, quotes removed."""
    text = HEREDOC.sub(r"\3", text.replace("\\\n", " "))
    lexer = shlex.shlex(text, posix=True, punctuation_chars="();<>&|`\n")
    lexer.whitespace = " \t\r"
    lexer.whitespace_split = True
    words = []
    try:
        for token in lexer:
            if token and set(token) <= set("();&|`\n"):
                yield words
                words = []
            else:
                words.append(token)
    except ValueError:
        # An open quote, as in a cut command: what came before it stands.
        pass
    yield words


def asks_help(words):
    """Whether these words run `yard` for a help page."""
    at = 0
    while at < len(words) and (
        words[at] in PREFIXES
        or ASSIGNMENT.match(words[at])
        # The duration `timeout` takes.
        or (at and words[at - 1] == "timeout")
    ):
        at += 1
    if at == len(words) or words[at].rsplit("/", 1)[-1] != "yard":
        return False
    args = words[at + 1:]
    if "--" in args:
        args = args[:args.index("--")]
    return args[:1] == ["help"] or "--help" in args or "-h" in args


def measure(db, since=0, until=sys.maxsize):
    window = (
        "FROM session_runs WHERE kind = 'activation' "
        "AND started_at >= ? AND started_at < ?"
    )
    count = lambda where: db.execute(
        f"SELECT COUNT(*) {window} AND {where}", (since, until)
    ).fetchone()[0]
    opened, calls, help_bytes, read_bytes = set(), 0, 0, 0
    events = db.execute(
        f"SELECT run, kind, text, meta FROM session_events WHERE run IN "
        f"(SELECT id {window} AND pruned_at IS NULL) AND kind IN ('told', 'said', 'tool')",
        (since, until),
    )
    for run, kind, text, meta in events:
        read_bytes += len(text.encode())
        if kind != "tool":
            continue
        meta = json.loads(meta)
        result = len(str(meta.get("result") or "").encode())
        left_out = int(meta.get("left_out") or 0)
        read_bytes += result + left_out
        ran, cut = command(text)
        if any(asks_help(words) for words in simple_commands(ran)):
            opened.add(run)
            calls += 1
            # `left_out` counts input and result together: for a cut input it
            # is not known to be the page's.
            help_bytes += result if cut else result + left_out
    return {
        "sessions": count("pruned_at IS NULL"),
        "sessions_pruned": count("pruned_at IS NOT NULL"),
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
