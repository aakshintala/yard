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
const DROPPED_COLUMNS: &[(&str, &str, &str, &str)] = &[(
    "202612031900_job_tier",
    "jobs",
    "weight",
    "the tier a job ran at replaced its weight, which no read used after it",
)];

/// Tables a migration deletes rows from on purpose: `(migration, table, why)`.
const DELETED_ROWS: &[(&str, &str, &str)] = &[];

/// The versions that two or more migrations already share:
/// `(version, slugs, why it is harmless)`. Each group touches different
/// tables or adds different columns, so either order gives the same schema.
/// This list never grows: a new migration takes a version no other has.
const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[
    (
        "202612022357",
        &["decision_makers", "role_status"],
        "one adds columns to decisions, the other creates role_status",
    ),
    (
        "202612022358",
        &["commitments", "main_states"],
        "one rebuilds posts and creates commitments, the other creates main_states",
    ),
    (
        "202612031200",
        &["run_event_seq", "token_replaces"],
        "one adds a column to runs, the other to tokens",
    ),
    (
        "202612031600",
        &[
            "decision_seq",
            "filed_by_unknown",
            "job_providers",
            "job_usage",
        ],
        "decisions, tickets and jobs each touched by one; the two on jobs add different columns",
    ),
    (
        "202612031700",
        &["github_call_actor", "owner_session"],
        "one adds a column to github_calls, the other rebuilds decisions",
    ),
    (
        "202612031900",
        &["job_tier", "topic_members"],
        "one changes jobs, the other rebuilds posts and creates topic_members",
    ),
];

#[test]
fn no_two_migrations_share_a_version_but_the_listed_ones() {
    let shared = shared_versions(MIGRATIONS);
    assert!(shared.is_empty(), "{}", shared.join("\n"));
}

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

/// Each table's row count and, per column, how many rows hold a value.
type Counts = BTreeMap<String, (i64, BTreeMap<String, i64>)>;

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
        [
            "0002_rebuild: things.id held a value in 1 rows, now 0",
            "0002_rebuild: things.name held a value in 1 rows, now 0",
            "0002_rebuild: things.note held a value in 1 rows, now 0",
            "0002_rebuild: things had 1 rows, now 0",
        ]
    );
    let nulled = rebuild("INSERT INTO things_new SELECT id, name, NULL FROM things;");
    assert_eq!(
        losses(&[("0001_things", create), ("0002_rebuild", &nulled)]),
        ["0002_rebuild: things.note held a value in 1 rows, now 0"]
    );
    let whole = rebuild("INSERT INTO things_new SELECT id, name, note FROM things;");
    assert!(losses(&[("0001_things", create), ("0002_rebuild", &whole)]).is_empty());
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
        let before = counts(&conn);
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(sql)
            .unwrap_or_else(|e| panic!("{name} fails on seeded rows: {e}"));
        tx.commit().unwrap();
        let after = counts(&conn);
        for (table, (rows, columns)) in &before {
            let now = after.get(table);
            for (column, held) in columns {
                let dropped = DROPPED_COLUMNS
                    .iter()
                    .any(|(m, t, c, _)| m == name && t == table && c == column);
                match now.and_then(|(_, now)| now.get(column)) {
                    None if !dropped => lost.push(format!("{name}: {table}.{column} is gone")),
                    Some(now) if now < held && !deleting(name, table) => lost.push(format!(
                        "{name}: {table}.{column} held a value in {held} rows, now {now}"
                    )),
                    _ => {}
                }
            }
            if let Some((now, _)) = now
                && now < rows
                && !deleting(name, table)
            {
                lost.push(format!("{name}: {table} had {rows} rows, now {now}"));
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

fn counts(conn: &Connection) -> Counts {
    tables(conn)
        .into_iter()
        .map(|table| {
            let columns: BTreeMap<String, i64> = columns(conn, &table)
                .into_iter()
                .map(|column| {
                    let held = conn
                        .query_row(
                            &format!(r#"SELECT COUNT("{}") FROM "{table}""#, column.name),
                            [],
                            |row| row.get(0),
                        )
                        .unwrap();
                    (column.name, held)
                })
                .collect();
            let rows = conn
                .query_row(&format!(r#"SELECT COUNT(*) FROM "{table}""#), [], |row| {
                    row.get(0)
                })
                .unwrap();
            (table, (rows, columns))
        })
        .collect()
}

struct Column {
    name: String,
    kind: String,
    not_null: bool,
}

fn columns(conn: &Connection, table: &str) -> Vec<Column> {
    let mut statement = conn
        .prepare(&format!(r#"PRAGMA table_info("{table}")"#))
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(Column {
                name: row.get(1)?,
                kind: row.get::<_, String>(2)?.to_uppercase(),
                not_null: row.get(3)?,
            })
        })
        .unwrap()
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
const SEEDS: &[(&str, &str)] = &[(
    // `ticket_id <> blocked_by` needs a second ticket.
    "deps",
    "INSERT INTO tickets (repo, title, body, state, kind, internal, created_at)
         VALUES ('x', 'x', 'x', 'x', 'x', 0, 1);
     INSERT INTO deps (ticket_id, blocked_by)
         VALUES ((SELECT MIN(id) FROM tickets), last_insert_rowid());",
)];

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
    let empty: bool = conn.query_row(
        &format!(r#"SELECT NOT EXISTS (SELECT 1 FROM "{table}")"#),
        [],
        |row| row.get(0),
    )?;
    if !empty {
        return Ok(());
    }
    if let Some((_, sql)) = SEEDS.iter().find(|(t, _)| *t == table) {
        return conn.execute_batch(sql);
    }
    let create: String = conn.query_row(
        "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    let mut names = Vec::new();
    let mut values = Vec::new();
    for column in columns(conn, table) {
        let parent = parents.iter().find(|(from, _, _)| *from == column.name);
        let value = match parent {
            // A row cannot point at another of its own table's rows yet.
            Some((_, parent, _)) if parent == table && !column.not_null => continue,
            Some((_, parent, to)) => {
                let to = match to {
                    Some(to) => to.clone(),
                    None => "rowid".to_string(),
                };
                format!(r#"(SELECT "{to}" FROM "{parent}" LIMIT 1)"#)
            }
            None => value_for(&create, &column),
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

/// A value for `column` that its table's CHECKs, read from `create`, allow.
fn value_for(create: &str, column: &Column) -> String {
    let name = &column.name;
    let check = |pattern: &str| create.contains(&pattern.replace("{}", name));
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
