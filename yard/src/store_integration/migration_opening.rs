//! Opening refuses databases needing migration without touching their files.

use crate::ports::clock::SystemClock;
use crate::store::Store;
use rusqlite::Connection;
use std::sync::Arc;

fn recorded(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT name FROM migrations ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn open_refuses_a_store_one_migration_behind_and_leaves_it_unchanged() {
    let dir = crate::testing::temp_path("open-behind");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    let last: String = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT name FROM migrations ORDER BY name DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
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
    let last: String = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT name FROM migrations ORDER BY name DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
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
