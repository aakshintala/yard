#!/usr/bin/env bash
# The check of the Direct migration (t-1974) on a copy of the store. This
# comment owns the rule.
#
# It counts, applies every pending migration of this tree, counts again, and
# prints both sets side by side:
#
#   - posts in all;
#   - posts unread to the owner, and threads the owner marked unread;
#   - for each role, the posts by others, in topics it is subscribed to, that
#     never reached it (it has no `post_pickups` row). Only the owner marks a
#     thread unread, so no role has marks to count;
#   - open questions.
#
# Any difference exits 1 and names the posts that differ. It prints ids and
# counts, never a post's text.
#
# The migration marks a thread unread when no single read mark can keep a post
# of it unread. Such a post counts as unread after, and the thread is named on
# its own line, not as a difference. A thread newly marked that holds no such
# post is a difference.
#
# The file given is only read: the work is on a copy in a temporary directory,
# deleted at the end. A `-wal` beside the file is copied with it. A backup
# (`*.db.zst`) is unpacked there. The live store is refused: the path the
# install uses, the `database` of $YARD_CONFIG, a link to either, and any file
# whose owner lock a running yardd holds.
#
# The counts are SQL and Python of their own, not yard's code, so a mistake in
# the migration's idea of "unread" shows here.
#
# Usage: check-direct-migration.sh <store copy>
#   $YARD    the `yard` binary to migrate with, built from this tree;
#            default: `cargo run` in this tree.
#   $TMPDIR  needs room for twice the unpacked store.
# Exit: 0 all the same, 1 a difference, 2 could not check.
set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: check-direct-migration.sh <store copy>" >&2
  exit 2
fi
crate="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/check-direct-migration.XXXXXX")"
trap 'rm -rf "$work"' EXIT

python3 -I - "$1" "$work" "$crate" <<'PY'
import fcntl
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys

LIVE = "/var/lib/yard/yard.db"
given, work, crate = sys.argv[1:]
copy = os.path.join(work, "store.db")


def stop(why):
    print(f"check-direct-migration: {why}", file=sys.stderr)
    sys.exit(2)


def config_store(config):
    """The `database` key of the TOML file `config`. Raises OSError,
    ValueError or KeyError when it cannot read that key exactly."""
    try:
        import tomllib
    except ImportError:
        # Python before 3.11 has no tomllib. Take the one top-level line that
        # sets `database` as a plain basic string; anything else is refused.
        with open(config, encoding="utf-8") as file:
            for line in file:
                if line.lstrip().startswith("["):
                    break
                found = re.fullmatch(r'\s*database\s*=\s*"([^"\\]*)"\s*(#.*)?', line.rstrip("\r\n"))
                if found:
                    return found.group(1)
        raise KeyError("database")
    with open(config, "rb") as file:
        return tomllib.load(file)["database"]


def live_stores():
    stores = [LIVE]
    config = os.environ.get("YARD_CONFIG")
    if config:
        try:
            stores.append(config_store(config))
        except (OSError, ValueError, KeyError) as error:
            stop(f"cannot read the store's path from $YARD_CONFIG: {type(error).__name__}")
    return stores


def refuse_live():
    real = os.path.realpath(given)
    for store in live_stores():
        same = real == os.path.realpath(store)
        try:
            same = same or os.path.samefile(real, store)
        except OSError:
            pass
        if same:
            stop("that is the live store: give a copy")
    if not os.path.isfile(real):
        stop("no such file")
    try:
        lock = open(real + ".lock", "rb")
    except FileNotFoundError:
        return
    with lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except OSError:
            stop("a running yardd holds that store: give a copy")


def make_copy():
    if given.endswith(".zst"):
        done = subprocess.run(
            ["zstd", "-q", "-d", given, "-o", copy], stdin=subprocess.DEVNULL
        )
        if done.returncode:
            stop("zstd could not unpack the backup")
        return
    shutil.copyfile(given, copy)
    if os.path.exists(given + "-wal"):
        shutil.copyfile(given + "-wal", copy + "-wal")


def names(path):
    """The migrations this tree has, without .sql."""
    return {name[:-4] for name in os.listdir(path) if name.endswith(".sql")}


def column(db, sql):
    return [row[0] for row in db.execute(sql)]


def has(db, table):
    return bool(column(db, f"SELECT 1 FROM sqlite_schema WHERE name = '{table}'"))


class Counted:
    """What one store holds, as sets of ids."""

    def __init__(self, db):
        self.applied = {n.removesuffix(".sql") for n in column(db, "SELECT name FROM migrations")}
        self.standing = set()
        if has(db, "standing_topics"):
            self.standing = set(column(db, "SELECT topic FROM standing_topics"))
        self.posts = {}
        self.topics = {}
        turn = "turn" if column(
            db, "SELECT 1 FROM pragma_table_info('posts') WHERE name = 'turn'"
        ) else "0"
        for row in db.execute(
            "SELECT id, topic, reply_to, kind, sender, addressee, tags, detail,"
            f" {turn} AS turn FROM posts ORDER BY id"
        ):
            self.posts[row["id"]] = row
            self.topics.setdefault(row["topic"] or row["id"], []).append(row)
        marked = column(
            db, "SELECT 1 FROM pragma_table_info('reads') WHERE name = 'marked'"
        )
        self.reads = dict(db.execute("SELECT topic, post FROM reads").fetchall())
        self.marked = set()
        if marked:
            self.marked = set(column(db, "SELECT topic FROM reads WHERE marked IS NOT NULL"))
        self.summaries = dict(
            db.execute("SELECT topic, summary FROM standups WHERE topic IS NOT NULL").fetchall()
        )
        self.followers = {}
        for topic, name in db.execute("SELECT topic, name FROM subscriptions"):
            self.followers.setdefault(name, set()).add(topic)
        self.reached = {}
        for post, role in db.execute("SELECT post, role FROM post_pickups"):
            self.reached.setdefault(role, set()).add(post)
        # Topics the app can list: a settled one is unread to nobody.
        self.live = set(self.topics)
        if has(db, "live_roots"):
            self.live = set(column(db, "SELECT root FROM live_roots"))
        self.unread = {
            post["id"]
            for root in self.followers.get("owner", set()) & self.live
            for post in self.owner_unread(root)
        }
        self.questions = self.open_questions()

    def thread(self, post):
        """The post whose read mark covers `post`: in a standing topic a
        reply goes by its top-level message, anything else by the root."""
        root = post["topic"] or post["id"]
        if root not in self.standing:
            return root
        at, top = post, root
        while True:
            parent = self.posts.get(at["reply_to"])
            if (
                parent is None
                or parent["topic"] != root
                or parent["kind"] == "closed"
                or parent["id"] >= at["id"]
            ):
                return top
            at, top = parent, parent["id"]

    def said(self, root):
        """What a reader can see in a topic: no event and no turn message,
        nor the note that opens a standing topic."""
        return [
            post
            for post in self.topics.get(root, [])
            if post["kind"] not in ("event", "closed")
            and not post["turn"]
            and not (post["id"] == root and root in self.standing)
        ]

    def settled(self, root):
        """The newest post that settles the topic, 0 for none. A stand-up's
        thread is never settled for the owner."""
        if root in self.summaries:
            return 0
        newest = 0
        for post in self.topics[root]:
            if post["topic"] is None:
                continue
            asked = self.posts.get(post["reply_to"])
            inside = asked and asked["kind"] == "question" and asked["topic"]
            answers = post["kind"] == "answer" and not inside
            resolves = (
                post["kind"] == "event"
                and post["sender"] == "yardd"
                and post["detail"] == "card resolved"
            )
            if answers or resolves:
                newest = max(newest, post["id"])
        return newest

    def for_owner(self, root, post):
        if root not in self.summaries:
            return True
        parent = self.posts.get(post["reply_to"])
        return (
            post["id"] == self.summaries[root]
            or post["addressee"] == "owner"
            or "owner" in json.loads(post["tags"])
            or (parent is not None and parent["sender"] == "owner")
        )

    def owner_unread(self, root):
        if root not in self.topics:
            return
        settled = self.settled(root)
        for post in self.said(root):
            read = self.reads.get(self.thread(post), self.reads.get(root, 0))
            if (
                post["sender"] != "owner"
                and post["id"] > max(settled, read)
                and self.for_owner(root, post)
            ):
                yield post

    def role_unread(self, role):
        reached = self.reached.get(role, set())
        return {
            post["id"]
            for root in self.followers.get(role, set())
            for post in self.said(root)
            if post["sender"] != role and post["id"] not in reached
        }

    def open_questions(self):
        answered = set()
        for post in self.posts.values():
            if post["kind"] != "answer":
                continue
            asked = self.posts.get(post["reply_to"])
            inside = asked and asked["kind"] == "question" and asked["topic"] == post["topic"]
            answered.add(asked["id"] if inside else post["topic"])
        return {
            post["id"]
            for post in self.posts.values()
            if post["kind"] == "question" and post["id"] not in answered
        }


def count():
    db = sqlite3.connect(copy)
    db.row_factory = sqlite3.Row
    try:
        return Counted(db)
    except sqlite3.Error as error:
        stop(f"cannot read the store: {error}")
    finally:
        db.close()


def migrate():
    yard = os.environ.get("YARD")
    command = [yard] if yard else [
        "cargo", "run", "--quiet", "--manifest-path", f"{crate}/Cargo.toml", "--bin", "yard", "--"
    ]
    try:
        done = subprocess.run([*command, "migrate-copy", copy], stdin=subprocess.DEVNULL)
    except OSError as error:
        stop(f"cannot run yard: {error.strerror}")
    if done.returncode:
        stop("the migrations did not apply")


def listed(ids):
    return " ".join(f"P-{id}" for id in sorted(ids))


refuse_live()
make_copy()
before = count()
tree = names(f"{crate}/src/store/migrations")
direct = {name for name in tree if name.endswith("_direct_threads")}
if not direct or direct & before.applied:
    stop("the Direct migration is not pending in that store, so there is nothing to check")
migrate()
after = count()
missing = tree - after.applied
if missing:
    stop("not applied, is $YARD built from this tree? " + " ".join(sorted(missing)))
if after.standing:
    stop("standing topics are left: " + listed(after.standing))

lost = before.unread - after.unread
kept, held = set(), set()
for id in lost & set(after.posts):
    thread = after.thread(after.posts[id])
    if thread in after.marked:
        kept.add(id)
        held |= {thread} - before.marked

roles = sorted((set(before.followers) | set(after.followers)) - {"owner"})
rows = [
    ("posts in all", set(before.posts), set(after.posts)),
    ("unread to owner", before.unread, after.unread | kept),
    ("marked unread by owner", before.marked, after.marked - held),
    *((f"unread to {role}", before.role_unread(role), after.role_unread(role)) for role in roles),
    ("open questions", before.questions, after.questions),
]
wide = max(len(name) for name, _, _ in rows)
print(f"{'':{wide}}  {'before':>8}  {'after':>8}")
for name, old, new in rows:
    print(f"{name:{wide}}  {len(old):>8}  {len(new):>8}")
if held:
    print(f"marked unread to keep {len(kept)} posts unread: {listed(held)}")
different = False
for name, old, new in rows:
    for what, ids in (("only before", old - new), ("only after", new - old)):
        if ids:
            different = True
            print(f"DIFFERENT {name}, {what}: {listed(ids)}")
if different:
    sys.exit(1)
print("the same before and after")
PY
