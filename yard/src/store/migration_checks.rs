//! Checks on the migrations as a set: that none loses a column or a row it
//! was not meant to, and that no two share a version. Git shows no conflict
//! when two branches each add a migration, so these catch what a merge hides:
//! a table rebuild written before another branch added a column to the table,
//! and two files that took the same version.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;

use super::MIGRATIONS;

/// Columns a migration drops on purpose: `(migration, table, column, why)`.
/// A table a migration drops on purpose lists each of its columns.
const DROPPED_COLUMNS: &[(&str, &str, &str, &str)] = &[
    (
        "202612160641_subscriptions",
        "topic_members",
        "topic",
        MEMBERS,
    ),
    (
        "202612160641_subscriptions",
        "topic_members",
        "name",
        MEMBERS,
    ),
    (
        "202612160641_subscriptions",
        "topic_members",
        "since",
        MEMBERS,
    ),
    (
        "202612160641_subscriptions",
        "topic_members",
        "added_by",
        MEMBERS,
    ),
    (
        "202612160641_subscriptions",
        "topic_members",
        "muted",
        MEMBERS,
    ),
    ("202612161300_post_kinds", "posts", "headline", HEADLINE),
    ("202612181859_channel_keepers", "works", "kind", KEEPERS),
    (
        "202612201002_pass_is_a_declaration",
        "activations",
        "pass_why",
        PASS_WHY,
    ),
    (NO_PERMISSIONS, "permission_requests", "id", PERMISSIONS),
    (
        NO_PERMISSIONS,
        "permission_requests",
        "activation",
        PERMISSIONS,
    ),
    (NO_PERMISSIONS, "permission_requests", "role", PERMISSIONS),
    (NO_PERMISSIONS, "permission_requests", "tool", PERMISSIONS),
    (NO_PERMISSIONS, "permission_requests", "input", PERMISSIONS),
    (
        NO_PERMISSIONS,
        "permission_requests",
        "removed",
        PERMISSIONS,
    ),
    (NO_PERMISSIONS, "permission_requests", "reason", PERMISSIONS),
    (
        NO_PERMISSIONS,
        "permission_requests",
        "session",
        PERMISSIONS,
    ),
    (NO_PERMISSIONS, "permission_requests", "post", PERMISSIONS),
    (
        NO_PERMISSIONS,
        "permission_requests",
        "asked_at",
        PERMISSIONS,
    ),
    (
        NO_PERMISSIONS,
        "permission_requests",
        "expires_at",
        PERMISSIONS,
    ),
    (NO_PERMISSIONS, "permission_requests", "state", PERMISSIONS),
    (NO_PERMISSIONS, "permission_requests", "note", PERMISSIONS),
    (NO_PERMISSIONS, "permission_requests", "why", PERMISSIONS),
    (
        NO_PERMISSIONS,
        "permission_requests",
        "answered_at",
        PERMISSIONS,
    ),
    (
        NO_PERMISSIONS,
        "activations",
        "permissions_refused",
        PERMISSIONS,
    ),
    (NO_PERMISSIONS, "push_settings", "permission", PERMISSIONS),
];

/// The migration that drops the permission prompt's store (t-1185).
const NO_PERMISSIONS: &str = "202612201301_no_permissions";

/// Why the permission store goes: nothing asks the owner for a tool call
/// any more, and every request had expired (t-1183).
const PERMISSIONS: &str = "the permission prompt path is removed, and nothing reads it";

/// Why `activations.pass_why` goes: a pass is a declared end, its line
/// folded into `declared_why` (t-1156).
const PASS_WHY: &str = "a recorded pass's line became the declared end's line";

/// Why `works.kind` goes: a stream is a channel with a keeper (t-447).
const KEEPERS: &str = "a channel's keeper says what its kind said";

/// Why `posts.headline` goes: the first line of a post is its headline,
/// and a headline given apart was folded into the body (t-695).
const HEADLINE: &str = "a post's headline is its body's first line, folded in";

/// Why `topic_members` goes: its unmuted rows are `subscriptions` now (t-696).
const MEMBERS: &str = "a thread's members became its subscribers, muted ones dropped";

/// Tables a migration deletes rows from on purpose: `(migration, table, why)`.
const DELETED_ROWS: &[(&str, &str, &str)] = &[
    (
        "202612181202_park_threads",
        "subscriptions",
        "a park opens no thread: nobody stays subscribed to the park threads of old (t-697)",
    ),
    (super::migrate::DIRECT_THREADS, "standing_topics", MOVED),
    (super::migrate::DIRECT_THREADS, "topic_last", MOVED),
    (super::migrate::DIRECT_THREADS, "live_roots", MOVED),
];

/// Why a standing topic's rows go: its messages are threads (t-1974).
const MOVED: &str = "the role's row is in moved_conversations, and no list shows the old root";

/// The versions that two or more migrations already share:
/// `(version, slugs, why it is harmless)`. Each group touches different
/// tables or adds different columns, so either order gives the same schema.
/// This list never grows: a new migration takes a version no other has. A
/// squash empties it with the migrations it lists.
const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[
    // Empty since the squash into `0000_baseline` (t-603).
];

// That no two migrations share a version but the listed ones is checked by
// `migration_clashes` in scripts/repo-checks.sh (ci-throughput.md section 4),
// before the build, locally and in CI; `shared_versions` is tested below.

#[test]
fn a_new_shared_version_fails() {
    let migrations: &[(&str, &str)] = &[
        ("202612032000_action_posts", ""),
        ("202612032000_other", ""),
        ("202612031900_job_tier", ""),
        ("202612031900_topic_members", ""),
        ("202612031900_third", ""),
    ];
    assert_eq!(
        shared_versions(migrations),
        [
            "202612031900 is shared by job_tier, topic_members, third: rename the newer to a version after every migration on main",
            "202612032000 is shared by action_posts, other: rename the newer to a version after every migration on main",
        ]
    );
}

/// Each version more than one of `migrations` has, unless listed with
/// exactly those slugs in [`SHARED_VERSIONS`].
fn shared_versions(migrations: &[(&str, &str)]) -> Vec<String> {
    let mut by_version: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, _) in migrations {
        let (version, slug) = name.split_once('_').unwrap();
        by_version.entry(version).or_default().push(slug);
    }
    by_version
        .into_iter()
        .filter(|(version, slugs)| {
            slugs.len() > 1
                && !SHARED_VERSIONS
                    .iter()
                    .any(|(listed, listed_slugs, _)| listed == version && listed_slugs == slugs)
        })
        .map(|(version, slugs)| {
            format!(
                "{version} is shared by {}: rename the newer to a version after every migration on main",
                slugs.join(", ")
            )
        })
        .collect()
}

/// Per table: its columns, its row count, the columns that name a row, and
/// for each row (by those columns' values) the columns that hold a value.
type Snapshot = BTreeMap<
    String,
    (
        BTreeSet<String>,
        i64,
        Vec<String>,
        BTreeMap<String, BTreeSet<String>>,
    ),
>;

#[test]
fn no_migration_loses_a_column_or_a_row_but_the_listed_ones() {
    let lost = losses(MIGRATIONS);
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

#[test]
fn a_rebuild_that_drops_a_column_a_row_or_a_value_fails() {
    let rebuild = |copy: &str| {
        format!(
            "CREATE TABLE things_new (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT) STRICT;
             {copy}
             DROP TABLE things;
             ALTER TABLE things_new RENAME TO things;"
        )
    };
    let create =
        "CREATE TABLE things (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT) STRICT;";
    let add = "ALTER TABLE things ADD COLUMN size INTEGER;";
    let copied = rebuild("INSERT INTO things_new SELECT id, name, note FROM things;");
    assert_eq!(
        losses(&[
            ("0001_things", create),
            ("0002_size", add),
            ("0003_rebuild", &copied)
        ]),
        ["0003_rebuild: things.size is gone"]
    );
    let none = rebuild("");
    assert_eq!(
        losses(&[("0001_things", create), ("0002_rebuild", &none)]),
        ["0002_rebuild: things had 1 rows, now 0"]
    );
    let nulled = rebuild("INSERT INTO things_new SELECT id, name, NULL FROM things;");
    assert_eq!(
        losses(&[("0001_things", create), ("0002_rebuild", &nulled)]),
        ["0002_rebuild: things.note of row 1 is now null"]
    );
    let whole = rebuild("INSERT INTO things_new SELECT id, name, note FROM things;");
    assert!(losses(&[("0001_things", create), ("0002_rebuild", &whole)]).is_empty());
}

#[test]
fn a_value_moved_to_another_row_a_late_column_or_a_generated_column_is_caught() {
    let create =
        "CREATE TABLE things (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT) STRICT;";
    // The seeded row loses its note while a new row gains one: the count of
    // notes is the same.
    let moved =
        "CREATE TABLE things_new (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT) STRICT;
         INSERT INTO things_new SELECT id, name, NULL FROM things;
         INSERT INTO things_new VALUES (99, 'y', 'z');
         DROP TABLE things; ALTER TABLE things_new RENAME TO things;";
    assert_eq!(
        losses(&[("0001_things", create), ("0002_moved", moved)]),
        ["0002_moved: things.note of row 1 is now null"]
    );
    // Row 2 has no note before, row 1 has: the rebuild swaps them.
    let two = "INSERT INTO things VALUES (2, 'b', NULL);";
    let swapped =
        "CREATE TABLE things_new (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT) STRICT;
         INSERT INTO things_new SELECT id, name, CASE id WHEN 1 THEN NULL ELSE 'q' END FROM things;
         DROP TABLE things; ALTER TABLE things_new RENAME TO things;";
    assert_eq!(
        losses(&[
            ("0001_things", create),
            ("0002_two", two),
            ("0003_swapped", swapped)
        ]),
        ["0003_swapped: things.note of row 1 is now null"]
    );
    // A column added after the row was seeded is filled before the next
    // migration, so a rebuild that keeps the column and not its data fails.
    let add = "ALTER TABLE things ADD COLUMN size INTEGER;";
    let emptied = "CREATE TABLE things_new
             (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT, size INTEGER) STRICT;
         INSERT INTO things_new (id, name, note) SELECT id, name, note FROM things;
         DROP TABLE things; ALTER TABLE things_new RENAME TO things;";
    assert_eq!(
        losses(&[
            ("0001_things", create),
            ("0002_size", add),
            ("0003_rebuild", emptied)
        ]),
        ["0003_rebuild: things.size of row 1 is now null"]
    );
    // A generated column is a column.
    let generated = "CREATE TABLE things (id INTEGER PRIMARY KEY, double INTEGER GENERATED ALWAYS AS (id * 2) VIRTUAL) STRICT;";
    let plain = "CREATE TABLE things_new (id INTEGER PRIMARY KEY) STRICT;
         INSERT INTO things_new SELECT id FROM things;
         DROP TABLE things; ALTER TABLE things_new RENAME TO things;";
    assert_eq!(
        losses(&[("0001_things", generated), ("0002_plain", plain)]),
        ["0002_plain: things.double is gone"]
    );
}

/// Apply `migrations` in order to an empty database, a row in every table
/// before each, and name each column, row or value one of them lost that
/// [`DROPPED_COLUMNS`] or [`DELETED_ROWS`] does not list.
fn losses(migrations: &[(&str, &str)]) -> Vec<String> {
    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let mut lost = Vec::new();
    for (name, sql) in migrations {
        // Every table holds a row before every migration, so a rebuild
        // copies one: a table seeded when it first appears keeps that row
        // through each later migration.
        seed(&conn).unwrap_or_else(|e| panic!("seeding before {name}: {e}"));
        let before = snapshot(&conn, &BTreeMap::new());
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(sql)
            .unwrap_or_else(|e| panic!("{name} fails on seeded rows: {e}"));
        tx.commit().unwrap();
        // The rows are found again by the columns that named them before:
        // a migration may change a table's key.
        let keys = before
            .iter()
            .map(|(table, (_, _, key, _))| (table.clone(), key.clone()))
            .collect();
        let after = snapshot(&conn, &keys);
        for (table, (columns, rows, _, held)) in &before {
            let now = after.get(table);
            for column in columns {
                let dropped = DROPPED_COLUMNS
                    .iter()
                    .any(|(m, t, c, _)| m == name && t == table && c == column);
                if !dropped && !now.is_some_and(|(now, _, _, _)| now.contains(column)) {
                    lost.push(format!("{name}: {table}.{column} is gone"));
                }
            }
            let Some((now_columns, now_rows, _, now_held)) = now else {
                continue;
            };
            if deleting(name, table) {
                continue;
            }
            if now_rows < rows {
                lost.push(format!("{name}: {table} had {rows} rows, now {now_rows}"));
                continue;
            }
            for (key, was) in held {
                let Some(is) = now_held.get(key) else {
                    lost.push(format!("{name}: {table} row {key} is gone"));
                    continue;
                };
                for column in was {
                    let dropped = DROPPED_COLUMNS
                        .iter()
                        .any(|(m, t, c, _)| m == name && t == table && c == column);
                    if now_columns.contains(column) && !is.contains(column) && !dropped {
                        lost.push(format!("{name}: {table}.{column} of row {key} is now null"));
                    }
                }
            }
        }
    }
    lost
}

fn deleting(migration: &str, table: &str) -> bool {
    DELETED_ROWS
        .iter()
        .any(|(m, t, _)| *m == migration && *t == table)
}

fn tables(conn: &Connection) -> Vec<String> {
    let mut statement = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table'
             AND name NOT LIKE 'sqlite_%' AND name <> 'migrations' ORDER BY name",
        )
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Each table as it is now. `keys` says which columns name a row in a table;
/// a table it leaves out is keyed by its primary key, or its rowid.
fn snapshot(conn: &Connection, keys: &BTreeMap<String, Vec<String>>) -> Snapshot {
    tables(conn)
        .into_iter()
        .map(|table| {
            let columns = columns(conn, &table);
            let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
            let key = keys
                .get(&table)
                .cloned()
                .unwrap_or_else(|| key_columns(&columns));
            let filled: String = names
                .iter()
                .map(|c| format!(r#", "{c}" IS NOT NULL"#))
                .collect();
            let key_expr = key
                .iter()
                .map(|c| format!("quote({c})"))
                .collect::<Vec<_>>()
                .join(" || ',' || ");
            // A key column the table no longer has leaves its rows unnamed.
            let held = match conn.prepare(&format!(r#"SELECT {key_expr}{filled} FROM "{table}""#)) {
                Ok(mut statement) => statement
                    .query_map([], |row| {
                        let mut filled = BTreeSet::new();
                        for (at, name) in names.iter().enumerate() {
                            if row.get::<_, bool>(at + 1)? {
                                filled.insert(name.to_string());
                            }
                        }
                        Ok((row.get::<_, String>(0)?, filled))
                    })
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap(),
                Err(_) => BTreeMap::new(),
            };
            let rows = conn
                .query_row(&format!(r#"SELECT COUNT(*) FROM "{table}""#), [], |row| {
                    row.get(0)
                })
                .unwrap();
            let names = names.iter().map(|c| c.to_string()).collect();
            (table, (names, rows, key, held))
        })
        .collect()
}

/// The primary key columns in key order, or the rowid when there are none.
fn key_columns(columns: &[Column]) -> Vec<String> {
    let mut keys: Vec<&Column> = columns.iter().filter(|c| c.pk > 0).collect();
    keys.sort_by_key(|c| c.pk);
    if keys.is_empty() {
        vec!["rowid".to_string()]
    } else {
        keys.iter().map(|c| format!(r#""{}""#, c.name)).collect()
    }
}

struct Column {
    name: String,
    kind: String,
    not_null: bool,
    pk: i64,
    /// A generated column: it cannot be written.
    generated: bool,
}

/// Every column, generated ones too (`table_info` leaves them out).
fn columns(conn: &Connection, table: &str) -> Vec<Column> {
    let mut statement = conn
        .prepare(&format!(r#"PRAGMA table_xinfo("{table}")"#))
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                Column {
                    name: row.get(1)?,
                    kind: row.get::<_, String>(2)?.to_uppercase(),
                    not_null: row.get(3)?,
                    pk: row.get(5)?,
                    generated: row.get::<_, i64>(6)? >= 2,
                },
                row.get::<_, i64>(6)?,
            ))
        })
        .unwrap()
        .filter(|c| c.as_ref().map_or(true, |(_, hidden)| *hidden != 1))
        .map(|c| c.map(|(c, _)| c))
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Put one row in each empty table, every column filled where the schema
/// lets it: a parent's row before a row that references it.
fn seed(conn: &Connection) -> rusqlite::Result<()> {
    let mut done = BTreeSet::new();
    for table in tables(conn) {
        seed_table(conn, &table, &mut done)?;
    }
    Ok(())
}

/// Rows the generic seed cannot write, by table: SQL run instead of it.
const SEEDS: &[(&str, &str)] = &[
    (
        // Post events have a single permitted name.
        "post_events",
        "INSERT INTO post_events (post, name, payload, at)
             VALUES ((SELECT MIN(id) FROM posts), 'post.edited', '{}', 1);",
    ),
    (
        // A deploy is at one of its named steps.
        "deploys",
        "INSERT INTO deploys (commit_sha, step, caps, started_at)
             VALUES ('abc123', 'fetch', '{}', 1);",
    ),
    (
        // A delivered revision must be positive.
        "session_posts",
        "INSERT INTO session_posts (session, post, revision)
             VALUES ((SELECT MIN(id) FROM sessions), (SELECT MIN(id) FROM posts), 1);",
    ),
    (
        // A sweep time is aligned to a ten-minute boundary.
        "alert_batches",
        "INSERT INTO alert_batches (role, sweep_at, ended_at) VALUES ('x', 600000, 1);",
    ),
    (
        "reminder_batches",
        "INSERT INTO reminder_batches (role, sweep_at, ended_at) VALUES ('x', 600000, 1);",
    ),
    (
        // A sweep time is aligned to a minute.
        "role_batches",
        "INSERT INTO role_batches (role, sweep_at, part, ended_at) VALUES ('x', 900000, 1, 1);",
    ),
    (
        // A member is one of three kinds.
        "role_batch_members",
        "INSERT INTO role_batch_members (batch, kind, item, waiting_since)
             VALUES ((SELECT MIN(id) FROM role_batches), 'alert', 1, 1);",
    ),
    (
        // `ticket_id <> blocked_by` needs a second ticket.
        "deps",
        "INSERT INTO tickets (repo, title, body, state, kind, internal, created_at)
             VALUES ('x', 'x', 'x', 'x', 'x', 0, 1);
         INSERT INTO deps (ticket_id, blocked_by)
             VALUES ((SELECT MIN(id) FROM tickets), last_insert_rowid());",
    ),
    (
        // `kind` decides `issue` and `until`: a `sighting` hold sets neither.
        "holds",
        "INSERT INTO holds (ticket_id, kind, issue, set_at)
             VALUES ((SELECT MIN(id) FROM tickets), 'sighting', 0, 1);",
    ),
    (
        // Only a stream has a `keeper`.
        "works",
        "INSERT INTO works (slug, name, kind, scope, opened_by, at, last_at)
             VALUES ('x', 'x', 'work', 'x', 'x', 1, 1);",
    ),
    (
        // An ended activation has an `end_reason`, and a queued one has none.
        "activations",
        "INSERT INTO activations (role, subject_kind, state, queued_at)
             VALUES ('x', 'topic', 'queued', 1);",
    ),
    (
        // `why` is set only for an `expired` request, and a request starts `waiting`.
        "permission_requests",
        "INSERT INTO permission_requests (activation, role, tool, input, asked_at, expires_at)
             VALUES ((SELECT MIN(id) FROM activations), 'x', 'x', 'x', 1, 1);",
    ),
    (
        // `error` is set exactly when the job `failed`: a queued one has none.
        "summary_jobs",
        "INSERT INTO summary_jobs (topic, upto, state, reserve, at)
             VALUES ((SELECT MIN(id) FROM posts), (SELECT MIN(id) FROM posts), 'queued', 1, 1);",
    ),
    (
        // `recorded_by` and `said_at` are set exactly for an `owner_session`
        // decision: the generic seed sets both with another kind.
        "decisions",
        "INSERT INTO decisions (ticket_id, n, kind, text, at, recorded_by, said_at)
             VALUES ((SELECT MIN(id) FROM tickets), 1, 'owner_session', 'x', 1, 'x', 1);",
    ),
    (
        // A `spec_gap` miss names a ticket, a finding and what it was against
        // and no post; any other names a post and none of those.
        "misses",
        "INSERT INTO misses (post_id, kind, by, why, at)
             VALUES ((SELECT MIN(id) FROM posts), 'context', 'x', 'x', 1);",
    ),
    (
        // `issue` is 0 unless the kind is `issue`.
        "holds",
        "INSERT INTO holds (ticket_id, kind, issue, until, set_at)
             VALUES ((SELECT MIN(id) FROM tickets), 'sighting', 0, NULL, 1);",
    ),
    (
        // `error` is set exactly when the job `failed`.
        "summary_jobs",
        "INSERT INTO summary_jobs (topic, upto, state, reserve, at)
             VALUES ((SELECT MIN(id) FROM posts), (SELECT MIN(id) FROM posts), 'queued', 0, 1);",
    ),
];

fn seed_table(conn: &Connection, table: &str, done: &mut BTreeSet<String>) -> rusqlite::Result<()> {
    if !done.insert(table.to_string()) {
        return Ok(());
    }
    // (column, parent table, parent column or the parent's key).
    let mut statement = conn.prepare(&format!(r#"PRAGMA foreign_key_list("{table}")"#))?;
    let parents: Vec<(String, String, Option<String>)> = statement
        .query_map([], |row| Ok((row.get(3)?, row.get(2)?, row.get(4)?)))?
        .collect::<Result<_, _>>()?;
    for (_, parent, _) in &parents {
        if parent != table {
            seed_table(conn, parent, done)?;
        }
    }
    let create: String = conn.query_row(
        "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    let empty: bool = conn.query_row(
        &format!(r#"SELECT NOT EXISTS (SELECT 1 FROM "{table}")"#),
        [],
        |row| row.get(0),
    )?;
    let all = columns(conn, table);
    if !empty {
        // A column a later migration added is null in the row seeded before
        // it: fill it, so a rebuild that leaves its data out shows.
        let first = format!(
            r#"({keys}) = (SELECT {keys} FROM "{table}" ORDER BY {keys} LIMIT 1)"#,
            keys = key_columns(&all).join(", ")
        );
        let mut sets = Vec::new();
        for column in all.iter().filter(|c| !c.generated && c.pk == 0) {
            if let Some(value) = column_value(&create, &parents, table, column) {
                sets.push(format!(r#""{0}" = COALESCE("{0}", {value})"#, column.name));
            }
        }
        let update = |sets: &[String]| {
            let update = conn.execute(
                &format!(r#"UPDATE "{table}" SET {} WHERE {first}"#, sets.join(", ")),
                [],
            );
            match update {
                // An append-only table refuses the update by trigger.
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER =>
                {
                    Ok(true)
                }
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_CHECK =>
                {
                    Ok(false)
                }
                other => other.map(|_| true),
            }
        };
        // All at once, so a CHECK across columns sees them together. When one
        // refuses (`kind` decides which of two columns may be set), fill each
        // column on its own and leave the ones a CHECK refuses null.
        if !sets.is_empty() && !update(&sets)? {
            for set in &sets {
                update(std::slice::from_ref(set))?;
            }
        }
        return Ok(());
    }
    if let Some((_, sql)) = SEEDS.iter().find(|(t, _)| *t == table) {
        return conn.execute_batch(sql);
    }
    let mut names = Vec::new();
    let mut values = Vec::new();
    for column in all.iter().filter(|c| !c.generated) {
        let Some(value) = column_value(&create, &parents, table, column) else {
            continue;
        };
        names.push(format!(r#""{}""#, column.name));
        values.push(value);
    }
    conn.execute(
        &format!(
            r#"INSERT INTO "{table}" ({}) VALUES ({})"#,
            names.join(", "),
            values.join(", ")
        ),
        [],
    )
    .map(|_| ())
}

/// The SQL value to put in `column`, or none for a column that points at
/// another row of its own table and may be null.
fn column_value(
    create: &str,
    parents: &[(String, String, Option<String>)],
    table: &str,
    column: &Column,
) -> Option<String> {
    let parent = parents.iter().find(|(from, _, _)| *from == column.name);
    match parent {
        // A row cannot point at another of its own table's rows yet.
        Some((_, parent, _)) if parent == table && !column.not_null => None,
        Some((_, parent, to)) => {
            let to = match to {
                Some(to) => to.clone(),
                None => "rowid".to_string(),
            };
            Some(format!(r#"(SELECT "{to}" FROM "{parent}" LIMIT 1)"#))
        }
        None => Some(value_for(create, column)),
    }
}

/// A value for `column` that its table's CHECKs, read from `create`, allow.
fn value_for(create: &str, column: &Column) -> String {
    let name = &column.name;
    let check = |pattern: &str| create.contains(&pattern.replace("{}", name));
    if check("{} % 600000 = 0") {
        return "600000".to_string();
    }
    if check("json_valid({})") {
        return "'{}'".to_string();
    }
    if check("date({})") {
        return "'2026-12-03'".to_string();
    }
    // `<column> IN (<first>, ...)`: the first value listed.
    for at in create.match_indices(&format!("{name} IN (")) {
        let preceded = create[..at.0]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if preceded {
            let rest = &create[at.0 + at.1.len()..];
            let first = rest.split([',', ')']).next().unwrap().trim();
            return first.to_string();
        }
    }
    match column.kind.as_str() {
        "INTEGER" | "INT" => "1",
        "REAL" => "1.5",
        "BLOB" => "x'01'",
        _ => "'x'",
    }
    .to_string()
}

/// Seeds findings 1..=3 (and the review they hang on), deletes `gone` of
/// them, runs `branch_cause`, and returns the id the next finding takes.
fn next_finding_after_branch_cause(gone: &[i64]) -> i64 {
    let (_, sql) = MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612181400_branch_cause")
        .unwrap();
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE tickets (id INTEGER PRIMARY KEY);
         CREATE TABLE reviews (id INTEGER PRIMARY KEY);
         CREATE TABLE misses (finding_id INTEGER REFERENCES findings (id));
         CREATE TABLE findings (
             id INTEGER PRIMARY KEY AUTOINCREMENT, review_id INTEGER NOT NULL,
             body TEXT NOT NULL, state TEXT NOT NULL, cause TEXT,
             blocks_main INTEGER NOT NULL DEFAULT 0, follow_up INTEGER,
             unasked INTEGER NOT NULL DEFAULT 0, severity TEXT) STRICT;
         INSERT INTO reviews (id) VALUES (1);
         INSERT INTO findings (review_id, body, state) VALUES (1, 'a', 'open'), (1, 'b', 'open'), (1, 'c', 'open');",
    )
    .unwrap();
    for id in gone {
        conn.execute("DELETE FROM findings WHERE id = ?1", [id])
            .unwrap();
    }
    conn.execute_batch(&format!("BEGIN; {sql} COMMIT;"))
        .unwrap();
    conn.execute(
        "INSERT INTO findings (review_id, body, state, cause) VALUES (1, 'd', 'open', 'branch')",
        [],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[test]
fn the_branch_cause_rebuild_keeps_the_findings_counter() {
    // The highest id deleted: it must not come back.
    assert_eq!(next_finding_after_branch_cause(&[3]), 4);
    // Every finding deleted: an empty table keeps its counter.
    assert_eq!(next_finding_after_branch_cause(&[1, 2, 3]), 4);
    // None deleted.
    assert_eq!(next_finding_after_branch_cause(&[]), 4);
}

#[test]
fn topic_badges_upgrade_after_permissions_are_removed() {
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(
        crate::types::Timestamp(1_000),
    ));
    let store = super::Store::bare(Connection::open_in_memory().unwrap(), clock).unwrap();
    let old: Vec<_> = MIGRATIONS
        .iter()
        .copied()
        .filter(|(name, _)| *name <= "202612210400_alert_batches")
        .collect();
    store.migrate_with(&old).unwrap();
    let applied: bool = store
        .conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM migrations WHERE name = '202612201301_no_permissions')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(applied);
    let permissions: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name = 'permission_requests'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(permissions, 0);
    store.migrate_with(MIGRATIONS).unwrap();
    let tables: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name IN ('live_roots', 'topic_last', 'closed_unstamped')",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(tables, 3);
}
