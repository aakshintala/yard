#!/usr/bin/env python3
"""Add made-up rows straight to a release's store, for `release_store.py`: each table the
fixed commands left with fewer than two rows gets up to two, or one where its constraints
allow only one. No constraint or trigger is changed or turned off, so each row is one the
schema takes. Values come from the schema (foreign keys, `IN` lists, types, defaults) and
the column's name; `ROWS` holds the few columns whose checks need more than that.
Standard library only.
"""
import re
import sqlite3

AT = 1767225600000  # 2026-01-01T00:00:00Z, a whole number of ten-minute sweeps
SHA = "0123456789abcdef"
SINGLETON = re.compile(r'"?(\w+)"?\s+INTEGER\s+(?:NOT\s+NULL\s+)?PRIMARY\s+KEY\s+CHECK\s*\(\s*"?\1"?\s*=\s*1\s*\)', re.I)
CHOICES = re.compile(r'"?(\w+)"?\s+IN\s*\(([^()]*)\)', re.I)
JSON_CHECK = re.compile(r'json_valid\(\s*"?(\w+)"?\s*\)', re.I)
ROLES = ("surveyor", "flywheel")

# Values by column name, in every table: the first row's, then the second's.
NAMES = {
    "role": ROLES, "taker": ROLES, "by": ROLES, "actor": ROLES, "author": ROLES, "holder": ROLES,
    "host": ("lane-host", "spare-host"), "repo": ("example/widgets", "example/gears"),
    "model": ("model-a", "model-b"), "family": ("family-a", "family-b"), "harness": ("claude", "fiber"),
    "day": ("2026-01-01", "2026-01-02"), "url": ("https://example.com/1", "https://example.com/2"),
}

# Whole or part rows, by table: where the columns' checks depend on each other, and where
# yardd reads a column as JSON or as one of its own words. Work is shown as over where a
# column can say so, so that a yardd that opens the store has none to go on with.
CAPS = '{"lane-host":{"lanes":2,"builds":1,"jobs":4}}'
CARD = ('{"first":"A made-up host is down.","means":"No job starts there.","act":["Start it."],"controls":[],'
        '"evidence":[],"detail":null,"key":null}')
FORM = '{"changed":"The corners are round.","check":"Look at a corner."}'
TALLY = '{"count":2,"cpu_us":900,"slowest_us":1500,"buckets":{"30":2}}'
ROWS = {
    "alert_batches": ({"sweep_at": AT, "ended_at": AT}, {"sweep_at": AT + 600000, "ended_at": AT + 600000}),
    "alert_work": ({"line": "A made-up line."},),
    "app_notification_devices": ({"token": SHA * 4, "label": "Phone"}, {"token": SHA[::-1] * 4, "label": "Tablet"}),
    "backup_events": ({"payload": '{"destination":"spare","file":"yard-1.db","ok":true,"error":null,"hourly":false}'},),
    "builds": ({"freed_ms": AT + 9},),
    "check_receipts": ({"tools": "tools-1"},),
    "ci_ends": ({"outcome": "the full set on 0123456: pass"},),
    "condition_holders": ({"kind": "build", "tier": "normal", "skipped": None, "reasons": None},),
    "condition_spans": ({"condition": "ci:example/widgets", "closed_at": AT + 9}, {"condition": "main:example/gears", "closed_at": AT + 9}),
    "conditions": ({"key": "ci:example/widgets", "alert": None, "detail": None}, {"key": "main:example/gears"}),
    "decision_events": ({"payload": '{"why":"The widgets ended."}'},),
    "deploy_hosts_told": ({"outcome": "done"},),
    "deploys": ({"caps": CAPS, "outcome": "done", "ended_at": AT + 9, "confirmed_at": AT + 5},),
    "deps": ({"ticket_id": 3, "blocked_by": 1}, {"ticket_id": 4, "blocked_by": 1}),
    "dispatch_events": ({"payload": '{"host":"lane-host","node":"build","model":"model-a","by":"surveyor"}'},),
    "dispatch_stops": ({"node": "build", "resumed_by": "surveyor", "resumed_at": AT + 9}, {"node": "review", "resumed_by": "surveyor", "resumed_at": AT + 9}),
    "dispatch_streaks": ({"node": "build", "jobs": "1"}, {"node": "review", "jobs": "2"}),
    "entry_rows": ({"scope": "yard"}, {"scope": "repo:example/widgets"}),
    "finds": ({"sources": '["P-2"]'}, {"sources": "[]"}),
    "github_calls": ({"app": "write", "method": "GET", "route": "/repos/{repo}/pulls", "status": 200, "outcome": "ok", "rate_resource": "core"},),
    "hand_verdicts": ({"payload": '{"state":"success","description":"All checks passed"}'},),
    "handoffs": ({"node": "build", "outcome": "done", "form": FORM}, {"node": "review", "outcome": "done", "form": FORM}),
    "host_labels": ({"by_whom": '{"host:lane-host":"surveyor"}', "done": "host:lane-host", "why": None},),
    "host_workers": ({"version": "1.0.0"},),
    "job_tools": ({"version": "tools-1", "moving": None},),
    "lesson_changes": ({"args": '{"text":"Measure twice.","kind":"command","scopes":["all"]}', "state": "dropped", "closed_at": AT + 9},),
    "lesson_scopes": ({"scope": "all"}, {"scope": "repo:example/widgets"}),
    "merge_holds": ({"until_trigger": "ticket:t-2:closed", "until_seq": 1, "until_post": 1},),
    "milestone_events": ({"payload": '{"repo":"example/widgets","name":"name 1","from":2,"to":1,"by":"surveyor","why":"Sooner"}'},),
    "misses": ({"kind": "spec_gap", "post_id": None, "ticket": 1, "finding": 1, "against": "surveyor"},
               {"kind": "context", "post_id": 2, "ticket": None, "finding": None, "against": None}),
    "owner_credentials": ({"revoked_at": AT + 9},),
    "owner_enrolments": ({"used_at": AT, "state": None},),
    "park_untils": ({"trigger": "ticket:t-2:closed", "stopped_by": "surveyor", "outcome": "met", "met_at": AT, "ended_at": AT},),
    "park_untils_held": ({"trigger": "ticket:t-2:closed"},),
    "placement_fault_windows": ({"fault": "disk"},),
    "post_events": ({"name": "post.edited"},),
    "quota_history": ({"quota_key": "daily", "percent_left": 80}, {"quota_key": "weekly", "percent_left": 60}),
    "quota_readings": ({"left_pct": 80, "left_hundredths": 8000}, {"left_pct": 60, "left_hundredths": 6000}),
    "reactions": ({"emoji": "+1"},),
    "reminder_batches": ({"sweep_at": AT, "ended_at": AT}, {"sweep_at": AT + 600000, "ended_at": AT + 600000}),
    "request_days": ({"tally": TALLY},),
    "review_receipts": ({"answer": "started"},),
    "role_alerts": ({"kind": "host", "card": CARD, "ended_at": AT + 9, "away": None}, {"kind": "stale_park", "card": CARD, "ended_at": AT + 9}),
    "role_batches": ({"sweep_at": AT, "ended_at": AT}, {"sweep_at": AT + 60000, "ended_at": AT + 60000}),
    "role_moves": ({"from_host": "lane-host", "to_host": "spare-host", "state": "done", "finished_at": AT + 9},),
    "sends": ({"job": "t-1-build", "item": "P-2", "kind": "post", "state": "ended"}, {"job": "t-3-build", "item": "P-3", "kind": "post", "state": "ended"}),
    "session_events": ({"kind": "said"}, {"kind": "ran", "meta": '{"result":"result 2"}'}),
    "session_runs": ({"job": "t-1-build", "kind": "build", "side": "author", "ended_at": AT + 9}, {"job": "t-1-review", "kind": "review", "side": "review", "ended_at": AT + 9}),
    "setting_events": ({"name": "setting.changed", "payload": '{"key":"tick_secs","from":null,"to":"3600","by":"admin","why":"Slower","decision":null}'},),
    "settings": ({"key": "models.build", "value": '["model-a"]', "ignored": None}, {"key": "models.fix", "value": '["model-a"]', "ignored": None}),
    "slot_waits": ({"cause": "no build slot"},),
    "standups": ({"closed_at": AT + 9},),
    "summary_jobs": ({"state": "succeeded", "ended_at": AT + 9},),
    "tools_deployed": ({"unanswered": "[]"}, {"unanswered": '["spare-host"]'}),
    "work_events": ({"name": "work.edited", "payload": '{"scope":{"old":"Colours","new":"Colours of widgets"}}'},),
}


def quote(name):
    return '"' + name.replace('"', '""') + '"'


def tables(db):
    """Every table but SQLite's own and a full-text index's virtual one, whose rows are its shadow tables'."""
    found = db.execute("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'"
                       " AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name").fetchall()
    return [name for (name,) in found]


def indexes(db):
    """The full-text indexes."""
    return [name for (name,) in db.execute(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND sql LIKE 'CREATE VIRTUAL%fts5%' ORDER BY name")]


def shadows(db):
    """The tables that belong to a full-text index, by table: SQLite writes them."""
    return {name + end: name for name in indexes(db) for end in ("_data", "_idx", "_content", "_docsize", "_config")}


def definition(db, table):
    sql = db.execute("SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?", (table,)).fetchone()[0]
    return re.sub(r"--[^\n]*", "", sql)


def is_singleton(db, table):
    """Whether the table's own constraints allow one row only: a primary key that must be 1."""
    return SINGLETON.search(definition(db, table)) is not None


def count(db, table):
    return db.execute("SELECT count(*) FROM " + quote(table)).fetchone()[0]


def in_order(db):
    """The tables, each after those its foreign keys name."""
    names, done, order = tables(db), set(), []

    def visit(name):
        if name in done:
            return
        done.add(name)
        for key in db.execute("PRAGMA foreign_key_list(%s)" % quote(name)).fetchall():
            if key[2] in names:
                visit(key[2])
        order.append(name)

    for name in names:
        visit(name)
    return order


def value(column, kind, n, choices, default):
    """A made-up value of the column for the `n`th row."""
    if column in choices:
        return choices[column][(n - 1) % len(choices[column])]
    if kind == "INTEGER":
        return AT + n if re.search(r"(_at|_ms|^at|^since|_until|^until)$", column) else n
    if kind == "REAL":
        return n / 4
    if kind == "BLOB":
        return b"made up %d" % n
    if column in NAMES:
        return NAMES[column][(n - 1) % 2]
    if column in ("commit", "head", "base") or re.search(r"(sha|commit|_head|commit_id)$", column):
        return (SHA[n:] + SHA[:n]) * 2 + SHA[:8]
    if re.search(r"(hash|digest)$", column):
        return (SHA[n:] + SHA[:n]) * 4
    if default is not None:
        return default
    return "%s %d" % (column.replace("_", " "), n)


def row(db, table, n, full):
    """The `n`th made-up row: every column, or with `full` off only those that must be set."""
    sql = definition(db, table)
    choices = {}
    for name, listed in CHOICES.findall(sql):
        found = [int(item) if item.lstrip("-").isdigit() else item.strip("'") for item in re.split(r"\s*,\s*", listed.strip())]
        choices.setdefault(name, found)
    json_columns = set(JSON_CHECK.findall(sql))
    keys = {key[3]: (key[2], key[4]) for key in db.execute("PRAGMA foreign_key_list(%s)" % quote(table))}
    made = {}
    for _, name, kind, required, default, primary in db.execute("PRAGMA table_info(%s)" % quote(table)):
        if primary and kind == "INTEGER" and name == "id":
            continue
        if not (full or primary or (required and default is None)):
            continue
        if default is not None:
            default = db.execute("SELECT " + default).fetchone()[0]
        if name in keys:
            parent, column = keys[name]
            column = column or next(info[1] for info in db.execute("PRAGMA table_info(%s)" % quote(parent)) if info[5])
            rows = db.execute("SELECT %s FROM %s ORDER BY 1" % (quote(column), quote(parent))).fetchall()
            made[name] = rows[(n - 1) % len(rows)][0] if rows else None
        elif name in json_columns:
            made[name] = default if default is not None else "{}"
        else:
            made[name] = value(name, kind, n, choices, default)
    fixed = ROWS.get(table, ())
    if fixed:
        made.update(fixed[(n - 1) % len(fixed)])
    return made


def insert(db, table, made):
    db.execute("INSERT INTO %s (%s) VALUES (%s)" % (quote(table), ", ".join(map(quote, made)), ", ".join("?" * len(made))),
               list(made.values()))


def top_up(db, table):
    """Rows until the table has two, or one where only one may be. The first tries every
    column, the second only the required ones; a value already taken moves to the next."""
    need, refused = 1 if is_singleton(db, table) else 2, None
    for n in [1] if need == 1 else range(1, 9):
        for full in (True, False) if count(db, table) == 0 else (False, True):
            if count(db, table) >= need:
                return
            try:
                insert(db, table, row(db, table, n, full))
                break
            except sqlite3.IntegrityError as error:
                refused = error
    if count(db, table) < need:
        raise SystemExit("table %s takes no made-up row: %s" % (table, refused))


def fill(db, measured):
    """Every table's rows, the full-text indexes' own settings last."""
    for table in measured:
        db.execute("DELETE FROM " + quote(table))
    owned = shadows(db)
    # Twice, since a trigger on a later table can take away a row of an earlier one.
    for table in in_order(db) * 2:
        if table not in owned:
            top_up(db, table)
    # yardd indexes a session's event as it stores it, with no trigger to do so here: one
    # statement each, as there, since the index's tables get a row for each.
    for found in db.execute("SELECT id, text, coalesce(json_extract(meta, '$.result'), '') FROM session_events").fetchall():
        db.execute("INSERT INTO session_events_fts (rowid, text, result) VALUES (?, ?, ?)", found)
    for index in indexes(db):
        # A second setting beside the version each index starts with: SQLite's own default.
        db.execute("INSERT INTO %s (%s, rank) VALUES ('usermerge', 4)" % (quote(index), quote(index)))
