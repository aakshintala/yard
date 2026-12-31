#!/usr/bin/env python3
"""Make the store a release's compatibility test opens (docs/design/release.md, "The
test that starts from a 1.0 store").

  release_store.py make --archive <tar.gz> --out <dir> --name <name>
  release_store.py compare <one.txt> <other.txt>

`make` unpacks the archive's own `yard`, `yardd` and briefs, starts that `yardd` in a
temporary directory on the made-up config `release_store.toml`, runs the fixed commands
in `commands` below, and then adds the rows no command makes without a model or GitHub
(`release_store_fill.py`). It writes <name>.db, <name>.txt (every row) and <name>.toml.
It fails, naming the table, when a table has fewer than two rows, or none where the
schema allows only one, and when a file holds a detail of this machine. `compare` says
whether two runs agree apart from the times and ids no run can fix. The archive holds the
programs a release ships; one packed from a build of main does until there is a release.
Standard library only.
"""
import argparse
import contextlib
import getpass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import tarfile
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import release_store_fill as fill
import second_yardd

CONFIG = Path(__file__).with_name("release_store.toml")
AT = fill.AT
REPO = "example/widgets"
ROLES = ("surveyor", "flywheel")
CONSOLE = "127.0.0.1:7879"  # in the config; each run listens on a free port instead
WORKERS = "127.0.0.1:7878"
SAID = "2026-01-01T00:00:00Z"
# Rows yardd writes by its own clock, more or fewer with how long a run takes. They are
# cleared, and the filler makes the table's rows.
MEASURED = ("cpu_readings", "yardd_samples", "waiters")
# An instant in the years yard has run, in milliseconds; it takes in the filler's fixed ones too.
RUN_TIME = re.compile(r"\b(?:1[7-9]|2[0-9])\d{11}\b")
RUN_DATE = re.compile(r"\b20\d\d-\d\d-\d\d(?:[T ]\d\d:\d\d(?::\d\d(?:\.\d+)?)?(?:Z|[+-]\d\d:\d\d)?)?")

# What else no run can fix, in the daemon's own words: the port a command came from, the
# time of day in a sentence, and the random id of an attempt to file an issue.
RUN_WORDS = ((re.compile(r"\bnet:127\.0\.0\.1:\d+"), "net:<port>"), (re.compile(r"\bat \d\d:\d\d\b"), "at <time>"),
             (re.compile(r"\A[0-9a-f]{32}\Z"), "<random id>"))


def unpack_binaries(archive, destination):
    """Copy the release's regular binary members, refusing duplicates and links."""
    dest = Path(destination)
    dest.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, "r:*") as tar:
        members = [member for member in tar if member.name in ("yard", "yardd")]
        if len(members) != 2 or {m.name for m in members} != {"yard", "yardd"}:
            raise ValueError("archive must contain exactly one yard and one yardd")
        if not all(member.isfile() for member in members):
            raise ValueError("archive binaries must be regular files")
        for member in members:
            source = tar.extractfile(member)
            if source is None:
                raise ValueError("cannot read archive binary: " + member.name)
            path = dest / member.name
            with source, path.open("xb") as output:
                while chunk := source.read(1024 * 1024):
                    output.write(chunk)
            os.chmod(path, 0o755)


def unpack_briefs(archive, destination):
    """Copy what the release holds under `briefs/`; tarfile's `data` filter refuses a member or link that leaves it."""
    with tarfile.open(archive, "r:*") as tar:
        briefs = [member for member in tar if member.name.split("/")[0] == "briefs"]
        tar.extractall(destination, members=briefs, filter="data")


def quote_identifier(name):
    return '"' + name.replace('"', '""') + '"'


def row_record(database):
    """Return every table's columns and sorted rows; never interpret bytes as text."""
    with sqlite3.connect(Path(database).resolve().as_uri() + "?mode=ro", uri=True) as db:
        tables = db.execute("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name").fetchall()
        result = {}
        for (name,) in tables:
            identifier = quote_identifier(name)
            cursor = db.execute("SELECT * FROM " + identifier)
            columns = [item[0] for item in cursor.description]
            rows = []
            for row in cursor:
                values = [{"blob": value.hex()} if isinstance(value, bytes) else value for value in row]
                rows.append(json.dumps(values, ensure_ascii=True, separators=(",", ":"), allow_nan=False))
            result[name] = {"columns": columns, "rows": [json.loads(row) for row in sorted(rows)]}
        return written(result)


def written(result):
    """The record as JSON with one row to a line, so a change to it can be read."""
    def line(value):
        return json.dumps(value, ensure_ascii=True, separators=(",", ":"))
    parts = ["%s: {\n\"columns\": %s,\n\"rows\": [%s]\n}" % (
        line(name), line(table["columns"]), "".join("\n" + line(row) + "," for row in table["rows"]).rstrip(",") + "\n")
        for name, table in sorted(result.items())]
    return "{\n" + ",\n".join(parts) + "\n}\n"


class Instance:
    """The archive's yardd in directory `d`, and commands run on it as a role or as admin."""

    def __init__(self, d):
        self.d, self.config, self.tokens = d, os.path.join(d, "yard.toml"), {}

    def set_up(self, archive):
        unpack_binaries(archive, os.path.join(self.d, "bin"))
        unpack_briefs(archive, self.d)
        for name in ("clones", "worktrees", "jobs", "tmp", "backups", "keys"):
            os.mkdir(os.path.join(self.d, name))
        text = CONFIG.read_text()
        # Both are held open at once, so that they differ.
        with contextlib.closing(socket.socket()) as console, contextlib.closing(socket.socket()) as workers:
            for free, listen in ((console, CONSOLE), (workers, WORKERS)):
                if listen not in text:
                    raise SystemExit("%s does not listen on %s" % (CONFIG.name, listen))
                free.bind(("127.0.0.1", 0))
                text = text.replace(listen, "127.0.0.1:%d" % free.getsockname()[1])
            self.listen = "127.0.0.1:%d" % console.getsockname()[1]
        Path(self.config).write_text(text)

    @contextlib.contextmanager
    def running(self):
        """Until the block ends, its watcher too: one that wakes late ends the next start."""
        watchers = []

        def watcher(*args, **kw):
            watchers.append(subprocess.Popen(*args, **kw))

        second_yardd.tether(self.d, popen=watcher)
        try:
            second_yardd.start(self.d, self.config, tie=False)
            yield
        finally:
            if second_yardd.stop(self.d):
                watchers[0].wait()

    @contextlib.contextmanager
    def store(self):
        with contextlib.closing(sqlite3.connect(os.path.join(self.d, "yard.db"), isolation_level=None)) as db:
            db.execute("PRAGMA foreign_keys = ON")
            db.execute("PRAGMA busy_timeout = 10000")
            yield db

    def yard(self, *args, role=None, text=None):
        """The command's output. A role's command carries the token of its activation over the
        console's listener, since the socket takes every caller with yardd's uid for admin."""
        env = second_yardd.instance_env()
        if role:
            env.update(YARD_TOKEN=self.tokens[role], YARD_URL="http://" + self.listen)
        done = subprocess.run([second_yardd.bin_path(self.d, "yard"), "--config", self.config, *args],
                              env=env, cwd=self.d, input=text, capture_output=True, text=True)
        if done.returncode:
            raise SystemExit("yard %s: exit %d\n%s" % (" ".join(args), done.returncode, done.stdout + done.stderr))
        return done.stdout.strip()

    def activate(self, db):
        """A running activation of each role, with its token: what a journal line and a
        role's decision need, and what no command starts without a model."""
        for number, role in enumerate(ROLES, 1):
            token = self.tokens[role] = "made-up-token-of-" + role
            db.execute("INSERT INTO activations (id, role, subject_kind, subject_id, state, queued_at, started_at)"
                       " VALUES (?, ?, 'topic', '1', 'running', ?, ?)", (number, role, AT, AT))
            db.execute("INSERT INTO tokens (identity, hash, created_at, activation_id) VALUES (?, ?, ?, ?)",
                       ("role:" + role, hashlib.sha256(token.encode()).hexdigest(), AT, number))


def commands(run):
    """The fixed commands: tickets with checklists, posts, replies and files, decisions,
    journals and commitments. Findings and parks need rows first: `rulings`."""
    def surveyor(*args, **kw):
        return run.yard(*args, role="surveyor", **kw)

    def flywheel(*args, **kw):
        return run.yard(*args, role="flywheel", **kw)

    Path(run.d, "notes.md").write_text("# Widget notes\n\nRound every corner.\n")
    Path(run.d, "sizes.csv").write_text("size,count\nsmall,2\nlarge,3\n")
    body = ("## Problem\nCorners snag.\n\n## After this\nCorners are round.\n\n## Done when\n"
            "- [ ] The small widget is round.\n- [x] The large widget is round.\n")
    for title, *more in (("Round the widget corners",),
                         ("Paint the widget blue", "--blocked-by", "t-1", "--label", "area:paint"),
                         ("Weigh the widget",), ("Pack the widget",), ("Ship the widget",)):
        surveyor("ticket", "new", "--repo", REPO, "--title", title, "--summary", title, "--body-file", "-", *more, text=body)
    surveyor("ticket", "edit", "t-1", "--at", "1", "--title", "Round all the widget corners")
    surveyor("ticket", "hold", "t-5", "--until", "2036-01-02")
    surveyor("ticket", "close", "t-5", "--note", "won't-do: the widget stays here")
    surveyor("work", "open", "--name", "Paint", "--slug", "paint", "--scope", "Colours of widgets")
    flywheel("work", "open", "--name", "Shape", "--slug", "shape", "--scope", "Corners of widgets")

    # P-1 is the pause's own post.
    surveyor("post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--work", "shape", "--ticket", "t-1",
             "--text", "How round should a corner be?")
    flywheel("post", "--from", "flywheel", "--reply-to", "P-2", "--seen", "P-2", "--kind", "post", "--text", "Two millimetres.", "--file", "notes.md")
    surveyor("post", "--from", "surveyor", "--to", "all", "--kind", "post", "--work", "paint", "--text", "Blue paint is in.",
             "--file", "sizes.csv")
    question = {"topic": "Widget colour", "keep_list": False, "title": "Which colour?", "context": ["Two paints are in."],
                "options": [{"key": "a", "label": "Blue", "recommended": True, "body": ["It is in stock."]},
                            {"key": "b", "label": "Green", "recommended": False, "body": ["It is dear."]}],
                "recommendation": "Blue, as it is in stock."}
    surveyor("post", "--from", "surveyor", "--to", "owner", "--kind", "question", "--ticket", "t-2", "--text", json.dumps(question))
    flywheel("read", "--topic", "P-5")
    flywheel("post", "--from", "flywheel", "--reply-to", "P-5", "--seen", "P-5", "--kind", "post", "--text", "Blue suits the shape.")
    surveyor("read", "--topic", "P-2")
    surveyor("edit", "P-4", "--at", "1", "--text", "Blue paint has come.")
    flywheel("react", "P-2", "+1", "--from", "flywheel")
    flywheel("topic", "subscribe", "P-4")
    flywheel("topic", "attach", "P-4")
    surveyor("topic", "rename", "--title", "Corner size", "P-2")

    surveyor("decision", "record", "--owner-said", "Yes, blue", "--said-at", SAID, "--asked", "Which colour?",
             "--covers", "The paint", "--life", "once", "--ticket", "t-2")
    surveyor("decision", "record", "--owner-said", "Always round", "--said-at", SAID, "--asked", "Which shape?",
             "--covers", "The shape", "--life", "standing", "--ends-when", "Widgets end", "--title", "Widget shape")
    surveyor("journal", "add", "--text", "The blue paint is on the second shelf.")
    flywheel("journal", "add", "--text", "Two millimetres is the corner size.")
    surveyor("commitment", "add", "--role", "surveyor", "--when", "ticket:t-1:closed", "--then", "Say the corners are done")
    flywheel("commitment", "add", "--role", "flywheel", "--when", "ticket:t-2:closed", "--then", "Say the paint is dry")
    surveyor("shelf", "put", "paint", "--ticket", "t-2")
    surveyor("shelf", "put", "--general", "--url", "https://example.com/widgets", "--title", "Widgets")
    for run_as, name, glyph, colour in ((surveyor, "Surveyor", "star", "blue"), (flywheel, "Flywheel", "moon", "teal")):
        run_as("role", "name", name)
        run_as("role", "mark", "--glyph", glyph, "--colour", colour)


def reviewed(db):
    """What a build, a review of it and a park leave, for `rulings` to act on: a ticket each,
    with a run, its jobs, the review and two findings, then the park."""
    for ticket in (1, 3):
        run = db.execute("INSERT INTO runs (ticket_id, host, started_at, ended_at, outcome) VALUES (?, 'lane-host', ?, ?, 'done')"
                         " RETURNING id", (ticket, AT, AT)).fetchone()[0]
        for kind in ("build", "review"):
            job = db.execute("INSERT INTO jobs (run_id, kind, key, state, started_at, ended_at, model, family)"
                             " VALUES (?, ?, ?, 'succeeded', ?, ?, 'model-a', 'family-a') RETURNING id",
                             (run, kind, "t-%d-%s" % (ticket, kind), AT, AT)).fetchone()[0]
        review = db.execute("INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at) VALUES (?, 'code', ?, ?, ?) RETURNING id",
                            (ticket, "c" * 40, job, AT)).fetchone()[0]
        findings = [db.execute("INSERT INTO findings (review_id, body, state, cause, severity)"
                               " VALUES (?, ?, 'open', 'implementation', 'blocks') RETURNING id", (review, body)).fetchone()[0]
                    for body in ("The small corner is sharp.", "The large corner is flat.")]
        for name, payload in (("review.done", {"job": job, "review": review, "commit": "c" * 40, "findings": findings,
                                               "kind": "code", "causes": ["implementation"] * 2}),
                              ("parked", {"step": "build", "reason": "questions", "seen": "Which corner comes first?",
                                          "logs": [], "for": "surveyor"})):
            db.execute("INSERT INTO events (ticket_id, name, payload, at) VALUES (?, ?, ?, ?)", (ticket, name, json.dumps(payload), AT))


def rulings(run):
    """The commands on findings and parks."""
    run.yard("finding", "cause", "1", "spec_gap", "--text", "The ticket names no size.", role="surveyor")
    run.yard("settle", "t-1", "2", "--ruling", "A flat large corner is fine.", role="surveyor")
    run.yard("settle", "t-3", "3", "--ruling", "The scale rounds it.", role="surveyor")
    run.yard("park", "move", "t-3", "--to", "flywheel", "--ruling", "The scale is flywheel's.", role="surveyor")
    run.yard("answer", "t-1", "--text", "The small corner first.", role="surveyor")


def check_rows(db):
    """Every table has two rows, or one where its constraints allow only one."""
    for table in fill.tables(db):
        need = 1 if fill.is_singleton(db, table) else 2
        have = db.execute("SELECT count(*) FROM " + quote_identifier(table)).fetchone()[0]
        if have < need:
            raise SystemExit("table %s has %d rows, not %d" % (table, have, need))


def check_private(paths, secrets):
    """No file holds a detail of the machine or person that ran this."""
    for path in paths:
        data = Path(path).read_bytes()
        for what, value in secrets.items():
            if value and value.encode() in data:
                raise SystemExit("%s holds %s" % (Path(path).name, what))


def machine_details(d):
    return {"the instance's directory": os.path.realpath(d), "the temporary directory": tempfile.gettempdir(),
            "the home directory": os.path.expanduser("~"), "the user's name": getpass.getuser(),
            "the machine's name": socket.gethostname()}


def compact(source, out):
    """The store as one file, with no write-ahead log and no free pages."""
    with contextlib.closing(sqlite3.connect(source, isolation_level=None)) as db:
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        db.execute("PRAGMA journal_mode = DELETE")
        db.execute("PRAGMA page_size = 1024")
        db.execute("VACUUM")
        if db.execute("PRAGMA integrity_check").fetchone() != ("ok",) or db.execute("PRAGMA foreign_key_check").fetchone():
            raise SystemExit("the store is not sound")
    shutil.copyfile(source, out)


def make(archive, out, name):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="release-store-") as d:
        secrets = machine_details(d)
        os.environ.update(HOME=d, TZ="UTC", GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file", GIT_TERMINAL_PROMPT="0")
        run = Instance(d)
        run.set_up(archive)
        with run.running():
            run.yard("pause", "--reason", "Making a release store")  # so nothing launches a job
            with run.store() as db:
                run.activate(db)
            commands(run)
        with run.store() as db:
            reviewed(db)
        with run.running():
            rulings(run)
        with run.store() as db:
            fill.fill(db, MEASURED)
            check_rows(db)
        files = [out / (name + end) for end in (".db", ".txt", ".toml")]
        compact(os.path.join(d, "yard.db"), files[0])
        files[1].write_text(row_record(files[0]))
        shutil.copyfile(CONFIG, files[2])
        check_private(files, secrets)
    return files


def normalised(value):
    """A value of a row record with what no run can fix made alike: this run's times."""
    if isinstance(value, dict):
        return {key: normalised(item) for key, item in value.items()}
    if isinstance(value, list):
        return [normalised(item) for item in value]
    if isinstance(value, str):
        for found, instead in RUN_WORDS:
            value = found.sub(instead, value)
        return RUN_DATE.sub("<date>", RUN_TIME.sub("<time>", value))
    if type(value) is int and RUN_TIME.fullmatch(str(value)):
        return "<time>"
    return value


def differences(one, other):
    """The tables in which two row records differ, times and ids apart. A full-text index's
    packed words are left out: they hold a sentence's time of day, and its `_content` table
    or the table it indexes holds the same words in full."""
    one, other = (normalised(json.loads(text)) for text in (one, other))
    names = one.keys() | other.keys()
    packed = {name[:-len("_config")] + end for name in names if name.endswith("_config") for end in ("_data", "_idx")}
    return [table for table in sorted(names - packed) if one.get(table) != other.get(table)]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    maker = sub.add_parser("make")
    maker.add_argument("--archive", required=True)
    maker.add_argument("--out", required=True)
    maker.add_argument("--name", required=True)
    comparer = sub.add_parser("compare")
    comparer.add_argument("one")
    comparer.add_argument("other")
    args = parser.parse_args(argv)
    if args.command == "make":
        for path in make(args.archive, args.out, args.name):
            print("%s %d bytes" % (path.name, path.stat().st_size))
        return 0
    found = differences(Path(args.one).read_text(), Path(args.other).read_text())
    print("the same, times and ids apart" if not found else "different: " + ", ".join(found))
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
