use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;

use super::*;
use crate::ports::clock::SystemClock;
use crate::store::testing::store_from_before;
use crate::store::testing::{dump, dump_conn, store};
use crate::store::tests::{backups, known, names, recorded, unpacked_copy};
use crate::store::{MIGRATIONS, Store};
use crate::types::Timestamp;

/// The schema the replaced migrations built on a fresh store: what is left
/// of them once their files are gone.
const PRE_SQUASH_SCHEMA: &str = include_str!("../testdata/pre_squash_schema.sql");

/// Every row a fresh store held after the replaced migrations, its clock
/// at 1000, as `testing::dump` writes them.
const PRE_SQUASH_ROWS: &str = include_str!("../testdata/pre_squash_rows.txt");

/// The last migration the baseline replaced.
const LAST: &str = "202612261301_role_sweeps";
const STOP_SWEEPS: &str = "202612271201_stop_sweeps";

/// Every table, index, view and trigger, by kind and name, as its SQL.
fn schema(conn: &Connection) -> String {
    let mut statement = conn
        .prepare(
            "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL
               AND name NOT LIKE 'sqlite_%' AND name <> 'migrations' ORDER BY type, name",
        )
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|sql| format!("{};\n\n", sql.unwrap()))
        .collect()
}

/// The schema of main's whole chain as the replaced migrations left it: the
/// store they built, then each migration after the baseline. A migration
/// that lands on main while a squash is open stays after the baseline, so it
/// is in this chain and in a fresh store's alike.
fn chain_schema() -> String {
    let dir = crate::testing::temp_path("chain");
    let conn = Connection::open(store_from_before(&dir)).unwrap();
    assert_eq!(schema(&conn), PRE_SQUASH_SCHEMA);
    for (name, sql) in MIGRATIONS.iter().filter(|(name, _)| *name != BASELINE) {
        conn.execute_batch(sql)
            .unwrap_or_else(|e| panic!("{name} fails after the replaced migrations: {e}"));
    }
    let chain = schema(&conn);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    chain
}

/// The tables the baseline builds, by name: what a fresh store holds before
/// any migration after the baseline runs.
fn baseline_tables() -> Vec<String> {
    let conn = Connection::open_in_memory().unwrap();
    let (name, sql) = MIGRATIONS[0];
    assert_eq!(name, BASELINE);
    conn.execute_batch(sql).unwrap();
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

/// [`dump_conn`] of only the tables the baseline builds: the rows the squash
/// is about. A table a later migration adds is left out, so it cannot change
/// a comparison with the pre-squash fixtures (t-715).
fn baseline_rows(conn: &Connection) -> String {
    let baseline = baseline_tables();
    let all: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table'
               AND name NOT LIKE 'sqlite_%' AND name <> 'migrations' ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut out = String::new();
    let mut keep = false;
    let mut next = all.iter();
    let mut upcoming = next.next();
    // `dump_conn` writes the tables in name order, each as a `name:` line then
    // its rows. A header is the next table's name, not a line's look, so a
    // table name with a `|` or a `:` is still told from a row.
    for line in dump_conn(conn).split_inclusive('\n') {
        if let Some(table) = upcoming.filter(|t| line == format!("{t}:\n")) {
            keep = baseline.contains(table);
            upcoming = next.next();
        }
        if keep {
            out += line;
        }
    }
    out
}

/// `rows`, a [`baseline_rows`] text, without the tables of the baseline that
/// `conn` no longer has: a later migration dropped them (t-696 drops
/// `topic_members`), so their rows cannot be compared.
fn without_dropped(rows: &str, conn: &Connection) -> String {
    let gone: Vec<String> = baseline_tables()
        .into_iter()
        .filter(|table| {
            let found: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            found == 0
        })
        .map(|table| format!("{table}:\n"))
        .collect();
    let headers: Vec<String> = baseline_tables()
        .into_iter()
        .map(|table| format!("{table}:\n"))
        .collect();
    let mut out = String::new();
    let mut keep = true;
    for line in rows.split_inclusive('\n') {
        if headers.iter().any(|header| header == line) {
            keep = !gone.iter().any(|header| header == line);
        }
        if keep {
            out += line;
        }
    }
    without_dropped_columns(&out, conn)
}

/// The column names of `table` on `conn`, in order.
fn column_names(conn: &Connection, table: &str) -> Vec<String> {
    conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The values of one [`dump_conn`] row line, each with its trailing `|`. A
/// text value is cut at its closing quote, so a `|` inside it splits nothing.
fn row_values(line: &str) -> Vec<&str> {
    let mut values = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let end = if rest.starts_with("Text(\"") {
            let bytes = rest.as_bytes();
            let mut i = 6;
            while !(bytes[i] == b'"' && bytes[i + 1] == b')' && bytes[i + 2] == b'|') {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i + 3
        } else {
            rest.find('|').unwrap() + 1
        };
        values.push(&rest[..end]);
        rest = &rest[end..];
    }
    values
}

/// `rows` without the value of each column of a baseline table that `conn`
/// no longer has: a later migration dropped it (t-1185 drops
/// `push_settings.permission`), so its values cannot be compared. The rows of
/// a table that lost a column are sorted again, as [`dump_conn`] sorts them.
fn without_dropped_columns(rows: &str, conn: &Connection) -> String {
    let baseline = Connection::open_in_memory().unwrap();
    baseline.execute_batch(MIGRATIONS[0].1).unwrap();
    let mut cut: std::collections::HashMap<String, Vec<usize>> = Default::default();
    for table in baseline_tables() {
        let now = column_names(conn, &table);
        let gone: Vec<usize> = column_names(&baseline, &table)
            .iter()
            .enumerate()
            .filter(|(_, name)| !now.contains(name))
            .map(|(i, _)| i)
            .collect();
        if !gone.is_empty() && !now.is_empty() {
            cut.insert(format!("{table}:\n"), gone);
        }
    }
    let headers: Vec<String> = baseline_tables()
        .into_iter()
        .map(|table| format!("{table}:\n"))
        .collect();
    let mut out = String::new();
    let mut gone: Option<&Vec<usize>> = None;
    let mut held: Vec<String> = Vec::new();
    let flush = |out: &mut String, held: &mut Vec<String>, gone: Option<&Vec<usize>>| {
        if gone.is_some() {
            held.sort();
        }
        for row in held.drain(..) {
            *out += &row;
        }
    };
    for line in rows.split_inclusive('\n') {
        if headers.iter().any(|header| header == line) {
            flush(&mut out, &mut held, gone);
            gone = cut.get(line);
            out += line;
        } else if let Some(cols) = gone.filter(|_| line != "\n") {
            let kept: String = row_values(line.trim_end_matches('\n'))
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !cols.contains(i))
                .map(|(_, value)| value)
                .collect();
            held.push(format!("{kept}\n"));
        } else {
            held.push(line.to_string());
        }
    }
    flush(&mut out, &mut held, gone);
    out
}

#[test]
fn the_baseline_builds_the_schema_the_replaced_migrations_built() {
    let (store, _) = store();
    assert_eq!(schema(&store.conn), chain_schema());
}

#[test]
fn the_baseline_seeds_the_rows_the_replaced_migrations_seeded() {
    let (store, _) = store();
    assert_eq!(
        baseline_rows(&store.conn),
        without_dropped(PRE_SQUASH_ROWS, &store.conn)
    );
}

/// A migration after the baseline that adds a table, and a row in it.
const THROWAWAY: (&str, &str) = (
    "299912312359_throwaway",
    "CREATE TABLE throwaway (x INTEGER) STRICT; INSERT INTO throwaway (x) VALUES (7);
     CREATE TABLE \"z|later:\" (x INTEGER) STRICT; INSERT INTO \"z|later:\" (x) VALUES (8);",
);

#[test]
fn a_table_a_later_migration_adds_changes_neither_row_comparison() {
    let mut list = MIGRATIONS.to_vec();
    list.push(THROWAWAY);
    // A fresh store: the baseline's seeded rows still match.
    let (fresh, _) = store();
    fresh.migrate_with(&list).unwrap();
    assert!(dump(&fresh).contains("throwaway:\nInteger(7)|\n"));
    assert!(dump(&fresh).contains("z|later::\nInteger(8)|\n"));
    assert_eq!(
        baseline_rows(&fresh.conn),
        without_dropped(PRE_SQUASH_ROWS, &fresh.conn)
    );
    // A folded store: every row the replaced migrations left is kept.
    let dir = crate::testing::temp_path("fold-throwaway");
    let path = store_from_before(&dir);
    let before = baseline_rows(&Connection::open(&path).unwrap());
    let opened = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups")).unwrap();
    opened.migrate_with(&list).unwrap();
    assert!(dump(&opened).contains("throwaway:\nInteger(7)|\n"));
    assert_eq!(
        baseline_rows(&opened.conn),
        without_dropped(&before, &opened.conn)
    );
    drop(opened);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A migration after the baseline that drops a column a baseline row seeds.
const COLUMN_DROPPER: (&str, &str) = (
    "299912312358_drop_a_seeded_column",
    "ALTER TABLE counters DROP COLUMN value;",
);

#[test]
fn a_column_a_later_migration_drops_changes_neither_row_comparison() {
    let mut list = MIGRATIONS.to_vec();
    list.push(COLUMN_DROPPER);
    // A fresh store: the seeded `claim_gen` counter keeps its name only.
    let (fresh, _) = store();
    fresh.migrate_with(&list).unwrap();
    assert!(dump(&fresh).contains("counters:\nText(\"claim_gen\")|\n"));
    assert_eq!(
        baseline_rows(&fresh.conn),
        without_dropped(PRE_SQUASH_ROWS, &fresh.conn)
    );
    // A folded store: every other value the replaced migrations left is kept.
    let dir = crate::testing::temp_path("fold-drop-column");
    let path = store_from_before(&dir);
    let before = baseline_rows(&Connection::open(&path).unwrap());
    let opened = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups")).unwrap();
    opened.migrate_with(&list).unwrap();
    assert!(dump(&opened).contains("counters:\nText(\"claim_gen\")|\n"));
    assert_eq!(
        baseline_rows(&opened.conn),
        without_dropped(&before, &opened.conn)
    );
    drop(opened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_list_holds_two_squashes_of_names_no_file_has_and_the_baseline_sorts_first() {
    let squashes = squashes();
    let lens: Vec<usize> = squashes.iter().map(Vec::len).collect();
    assert_eq!(lens, [119, 133]);
    assert_eq!(squashes[1].last(), Some(&LAST));
    for name in squashes.iter().flatten() {
        assert!(!MIGRATIONS.iter().any(|(known, _)| known == name), "{name}");
    }
    assert_eq!(MIGRATIONS[0].0, BASELINE);
}

#[test]
fn a_store_at_the_last_replaced_migration_folds_to_the_baseline_and_keeps_every_row() {
    let dir = crate::testing::temp_path("fold");
    let path = store_from_before(&dir);
    let before = {
        let conn = Connection::open(&path).unwrap();
        // The fixture is what the replaced migrations built.
        assert_eq!(schema(&conn), PRE_SQUASH_SCHEMA);
        assert_eq!(recorded(&conn).len(), 134);
        baseline_rows(&conn)
    };
    let backup_dir = dir.join("backups");
    let store = Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap();
    assert_eq!(names(&store), known());
    assert_eq!(schema(&store.conn), chain_schema());
    // Every row is kept.
    assert_eq!(
        baseline_rows(&store.conn),
        without_dropped(&before, &store.conn)
    );
    assert_eq!(store.list_tickets().unwrap().len(), 1);
    let applied: i64 = store
        .conn
        .query_row(
            "SELECT applied_at FROM migrations WHERE name = ?1",
            [BASELINE],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(applied, 1000);
    assert_eq!(store.wait_report(Timestamp(0)).unwrap().1, Timestamp(1000));
    // The copy before the fold is of the store as the old build left it.
    let found = backups(&backup_dir);
    assert_eq!(found.len(), 1);
    assert!(
        found[0].starts_with(&format!("yard-before-{LAST}-")),
        "{found:?}"
    );
    let copy = Connection::open(unpacked_copy(&backup_dir.join(&found[0]))).unwrap();
    assert_eq!(recorded(&copy).len(), 134);
    drop((store, copy));
    // Folded once: the next open changes nothing and copies nothing.
    let store = Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap();
    assert_eq!(names(&store), known());
    assert_eq!(backups(&backup_dir).len(), 1);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn running_build_store_opens_after_squash() {
    let dir = crate::testing::temp_path("running-build-fold");
    let path = store_from_before(&dir);
    let before = baseline_rows(&Connection::open(&path).unwrap());
    let opened = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups")).unwrap();
    assert_eq!(
        baseline_rows(&opened.conn),
        without_dropped(&before, &opened.conn)
    );
    assert_eq!(names(&opened), known());
    assert!(names(&opened).contains(&STOP_SWEEPS.to_string()));
    assert!(schema(&opened.conn).contains("CREATE TABLE stop_waits"));
    drop(opened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn already_applied_stop_sweeps_is_not_reapplied() {
    let dir = crate::testing::temp_path("running-build-stop-applied");
    let path = store_from_before(&dir);
    let conn = Connection::open(&path).unwrap();
    let sql = MIGRATIONS
        .iter()
        .find(|(name, _)| *name == STOP_SWEEPS)
        .unwrap()
        .1;
    conn.execute_batch(sql).unwrap();
    conn.execute(
        "INSERT INTO migrations (name, applied_at) VALUES (?1, 42)",
        [STOP_SWEEPS],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO stop_waits (ticket, stop, role, waiting_since) VALUES (1, 9, 'role', 7)",
        [],
    )
    .unwrap();
    let before = baseline_rows(&conn);
    drop(conn);
    let opened = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups")).unwrap();
    assert_eq!(
        baseline_rows(&opened.conn),
        without_dropped(&before, &opened.conn)
    );
    let waiting: (i64, String, i64) = opened
        .conn
        .query_row(
            "SELECT stop, role, waiting_since FROM stop_waits WHERE ticket = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(waiting, (9, "role".to_string(), 7));
    assert_eq!(names(&opened), known());
    assert!(names(&opened).contains(&STOP_SWEEPS.to_string()));
    let at: i64 = opened
        .conn
        .query_row(
            "SELECT applied_at FROM migrations WHERE name = ?1",
            [STOP_SWEEPS],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(at, 42);
    drop(opened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_store_that_records_only_some_replaced_names_is_refused_unchanged() {
    let dir = crate::testing::temp_path("fold-partial");
    let path = store_from_before(&dir);
    Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM migrations WHERE name = ?1", [LAST])
        .unwrap();
    let error = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups"))
        .err()
        .unwrap();
    assert!(matches!(error, StoreError::BeforeBaseline(_)), "{error}");
    let message = error.to_string();
    assert!(message.contains(LAST), "{message}");
    assert!(
        message.contains("a build from before the squash"),
        "{message}"
    );
    assert_eq!(recorded(&Connection::open(&path).unwrap()).len(), 133);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_store_that_does_not_record_migrations_by_name_is_refused() {
    let dir = crate::testing::temp_path("fold-unnamed");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store/testdata/user_version_13.db"),
        &path,
    )
    .unwrap();
    let backup_dir = dir.join("backups");
    let error = Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir)
        .err()
        .unwrap();
    assert!(matches!(error, StoreError::BeforeBaseline(_)), "{error}");
    assert!(backups(&backup_dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `migrations` table holding `rows` as `(name, applied_at)`.
fn records(rows: &[(&str, i64)]) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE migrations (name TEXT PRIMARY KEY, applied_at INTEGER NOT NULL)",
    )
    .unwrap();
    for (name, at) in rows {
        conn.execute(
            "INSERT INTO migrations (name, applied_at) VALUES (?1, ?2)",
            rusqlite::params![name, at],
        )
        .unwrap();
    }
    conn
}

fn folded(conn: &Connection, squashes: &[Vec<&str>]) -> Result<Vec<(String, i64)>, StoreError> {
    let tx = conn.unchecked_transaction().unwrap();
    fold(&tx, squashes)?;
    tx.commit().unwrap();
    let mut statement = conn
        .prepare("SELECT name, applied_at FROM migrations ORDER BY name")
        .unwrap();
    Ok(statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap())
}

#[test]
fn a_later_squash_folds_a_folded_store_by_the_names_it_replaced() {
    let squashes = [
        vec!["0001_a", "0002_a"],
        vec!["202701010000_b", "202701020000_b"],
    ];
    let owned = |rows: &[(&str, i64)]| -> Vec<(String, i64)> {
        rows.iter().map(|(n, at)| (n.to_string(), *at)).collect()
    };
    // Folded by the first squash, then given the second's migrations.
    let conn = records(&[
        (BASELINE, 5),
        ("202701010000_b", 7),
        ("202701020000_b", 8),
        ("202701030000_later", 9),
    ]);
    assert_eq!(
        folded(&conn, &squashes).unwrap(),
        owned(&[(BASELINE, 5), ("202701030000_later", 9)])
    );
    // Never folded, at the second squash's last migration.
    let conn = records(&[
        ("0001_a", 2),
        ("0002_a", 3),
        ("202701010000_b", 7),
        ("202701020000_b", 8),
    ]);
    assert_eq!(folded(&conn, &squashes).unwrap(), owned(&[(BASELINE, 2)]));
    // Short of one of the second squash's migrations: refused, unchanged.
    let conn = records(&[(BASELINE, 5), ("202701010000_b", 7)]);
    let error = folded(&conn, &squashes).unwrap_err();
    assert!(error.to_string().contains("202701020000_b"), "{error}");
    // From before the second squash and never folded: refused.
    let conn = records(&[("0001_a", 2), ("0002_a", 3)]);
    assert!(matches!(
        folded(&conn, &squashes),
        Err(StoreError::BeforeBaseline(_))
    ));
    // The previous baseline and none of the second squash's names: older
    // than the new baseline, refused.
    let conn = records(&[(BASELINE, 5)]);
    assert!(matches!(
        folded(&conn, &squashes),
        Err(StoreError::BeforeBaseline(_))
    ));
    // Nothing replaced is recorded and the store holds this baseline.
    let conn = records(&[(BASELINE, 5)]);
    set_generation(&conn, 2).unwrap();
    assert_eq!(folded(&conn, &squashes).unwrap(), owned(&[(BASELINE, 5)]));
}

#[test]
fn the_list_reads_squashes_and_skips_comments() {
    let text = "# note\nignored\n## squash one\n0001_a\n\n# aside\n0002_a\n## squash two\n202701010000_b\n";
    assert_eq!(
        read(text),
        [vec!["0001_a", "0002_a"], vec!["202701010000_b"]]
    );
}

#[test]
fn a_second_squash_backs_the_store_up_before_folding() {
    let dir = crate::testing::temp_path("fold-second-backup");
    let _ = std::fs::remove_dir_all(&dir);
    let squashes = [vec!["0001_a"], vec!["202701010000_b"]];
    // Folded by the first squash, then given one the second replaced.
    let conn = records(&[(BASELINE, 5), ("202701010000_b", 7)]);
    set_generation(&conn, 1).unwrap();
    let list = [(BASELINE, "")];
    crate::store::back_up_before_folding(&conn, &list, &squashes, &dir, Timestamp(1_000)).unwrap();
    assert_eq!(backups(&dir).len(), 1);
    // The store the baseline of the newest squash holds needs none.
    let dir = crate::testing::temp_path("fold-second-none");
    let _ = std::fs::remove_dir_all(&dir);
    let conn = records(&[(BASELINE, 5)]);
    set_generation(&conn, 2).unwrap();
    crate::store::back_up_before_folding(&conn, &list, &squashes, &dir, Timestamp(1_000)).unwrap();
    assert!(!dir.exists() || backups(&dir).is_empty());
}

#[test]
fn a_pre_squash_store_that_records_a_newer_migration_is_left_unfolded() {
    let dir = crate::testing::temp_path("fold-newer");
    let path = store_from_before(&dir);
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO migrations (name, applied_at) VALUES ('209901010000_future', 1)",
            [],
        )
        .unwrap();
    let error = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups"))
        .err()
        .unwrap();
    assert!(matches!(error, StoreError::UnknownMigration(_)), "{error}");
    let conn = Connection::open(&path).unwrap();
    assert_eq!(recorded(&conn).len(), 135);
    assert!(recorded(&conn).contains(&LAST.to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_refuses_a_store_one_migration_behind_and_leaves_it_unchanged() {
    let dir = crate::testing::temp_path("open-behind");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    let last = MIGRATIONS.last().unwrap().0;
    Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM migrations WHERE name = ?1", [last])
        .unwrap();
    let before = recorded(&Connection::open(&path).unwrap()).len();
    let result = Store::open(&path, Arc::new(SystemClock));
    let after = recorded(&Connection::open(&path).unwrap()).len();
    let message = result.err().map(|e| e.to_string()).unwrap_or_default();
    assert!(
        message.contains("keep a copy"),
        "refusal expected, got {message:?}"
    );
    assert_eq!(after, before, "Store::open migrated the store");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_leaves_a_rollback_journal_store_byte_for_byte() {
    let dir = crate::testing::temp_path("open-rollback");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    let last = MIGRATIONS.last().unwrap().0;
    {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
        conn.execute("DELETE FROM migrations WHERE name = ?1", [last])
            .unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    let result = Store::open(&path, Arc::new(SystemClock));
    assert!(result.is_err(), "a store one migration behind was opened");
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    let mode: String = Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_refuses_a_store_with_an_empty_migrations_table() {
    let dir = crate::testing::temp_path("open-empty-migrations");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM migrations", [])
        .unwrap();
    let result = Store::open(&path, Arc::new(SystemClock));
    let message = result.err().map(|e| e.to_string()).unwrap_or_default();
    assert!(message.contains("keep a copy"), "got {message:?}");
    let left: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM migrations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
    let _ = std::fs::remove_dir_all(&dir);
}
