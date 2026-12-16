//! Test stores copied from one migrated template (t-853).
//!
//! In a test build, [`Store::open`] and [`Store::open_backed_up`] given a path
//! with no file at it copy this process's template there instead of running
//! every migration on a new file. The template is migrated once, with the
//! clock at [`TEMPLATE_AT`]; a copy has the times the migrations recorded
//! rewritten to the opening clock's, so it holds what a store migrated at
//! that time holds (tested below). A path that cannot be written is left to
//! SQLite to report, as before.
//!
//! Test connections also run with `synchronous = OFF` ([`Store::connect`]):
//! a test store never outlives an OS crash. Neither applies outside tests.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use super::Store;
use crate::ports::clock::fake::FakeClock;
use crate::types::Timestamp;

/// The clock the template is migrated at.
const TEMPLATE_AT: Timestamp = Timestamp(0);

/// The rows a migration's data step writes with the clock, set to the opening
/// clock in a copy. A migration that records a time anywhere else fails
/// `a_store_from_the_template_holds_what_a_migrated_one_holds`.
const TIMED: &[&str] = &[
    "UPDATE migrations SET applied_at = ?1",
    "UPDATE ticket_blocks_from SET from_at = ?1",
];

/// Put a copy of the template at `path`, with `now` as its migrations' time,
/// when nothing is there. Does nothing when a file is there, or when the copy
/// cannot be made: the open then goes on as it would without a template.
/// True when this call put the copy there.
pub(super) fn seed(path: &Path, now: Timestamp) -> bool {
    if std::fs::symlink_metadata(path).is_ok() {
        return false;
    }
    let Some(template) = template() else {
        return false;
    };
    let Some(name) = path.file_name() else {
        return false;
    };
    // Made beside `path` under another name and linked into place, so a
    // second opener of the same path sees no file or a whole one.
    let mut part = name.to_os_string();
    part.push(format!(".template-{}", super::next_instance()));
    let part = path.with_file_name(part);
    let linked = std::fs::copy(template, &part).is_ok()
        && retime(&part, now).is_ok()
        && std::fs::hard_link(&part, path).is_ok();
    let _ = std::fs::remove_file(&part);
    linked
}

/// Set the times the migrations recorded in the store at `path` to `now`.
fn retime(path: &Path, now: Timestamp) -> rusqlite::Result<()> {
    let conn = rusqlite::Connection::open(path)?;
    conn.pragma_update(None, "synchronous", "OFF")?;
    let tx = conn.unchecked_transaction()?;
    for sql in TIMED {
        tx.execute(sql, [now.0])?;
    }
    tx.commit()?;
    // Closing checkpoints the WAL into the file and removes it, so the
    // linked file is whole on its own.
    conn.close().map_err(|(_, error)| error)
}

/// This process's template: a store migrated at [`TEMPLATE_AT`], closed.
/// `None` when it could not be made.
fn template() -> Option<&'static Path> {
    static TEMPLATE: OnceLock<Option<PathBuf>> = OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            let dir = crate::testing::temp_path("store-template");
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join("template.db");
            let clock = Arc::new(FakeClock::new(TEMPLATE_AT));
            let store = Store::prepare(Store::connect(&path).ok()?, clock).ok()?;
            drop(store);
            Some(path)
        })
        .as_deref()
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    /// Every table's and index's SQL, and every row of every table, in a
    /// stable order: what two stores holding the same thing print the same.
    fn dump(path: &Path) -> Vec<String> {
        let conn = Connection::open(path).unwrap();
        let mut out = Vec::new();
        let mut schema = conn
            .prepare(
                "SELECT type, name, COALESCE(sql, '') FROM sqlite_schema
                 ORDER BY type, name",
            )
            .unwrap();
        let entries: Vec<(String, String, String)> = schema
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (kind, name, sql) in &entries {
            out.push(format!("{kind} {name}: {sql}"));
            if kind != "table" {
                continue;
            }
            let mut rows = conn
                .prepare(&format!("SELECT * FROM \"{name}\" ORDER BY 1"))
                .unwrap();
            let width = rows.column_count();
            let mut found = rows.query([]).unwrap();
            while let Some(row) = found.next().unwrap() {
                let values: Vec<String> = (0..width)
                    .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                    .collect();
                out.push(format!("{name} row: {}", values.join(", ")));
            }
        }
        out
    }

    #[test]
    fn a_store_from_the_template_holds_what_a_migrated_one_holds() {
        let dir = crate::testing::TempDir::new("store-template", "same");
        let now = Timestamp(1_000);
        let copied = dir.join("copied.db");
        drop(Store::open(&copied, Arc::new(FakeClock::new(now))).unwrap());
        let migrated = dir.join("migrated.db");
        let clock = Arc::new(FakeClock::new(now));
        drop(Store::prepare(Store::connect(&migrated).unwrap(), clock).unwrap());
        let (copied, migrated) = (dump(&copied), dump(&migrated));
        assert!(
            migrated
                .iter()
                .any(|line| line.starts_with("migrations row:")),
            "{migrated:?}"
        );
        assert_eq!(copied, migrated);
    }

    /// The `applied_at` of every migration in the store at `path`, read
    /// without opening it as a Store, so no migration can run.
    fn applied_at(path: &Path) -> Vec<i64> {
        let conn = Connection::open(path).unwrap();
        let mut stmt = conn.prepare("SELECT applied_at FROM migrations").unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn seeding_puts_a_migrated_store_there_before_any_open_and_reuses_one_template() {
        let dir = crate::testing::TempDir::new("store-template", "seeded");
        let (first, second) = (dir.join("first.db"), dir.join("second.db"));
        assert!(seed(&first, Timestamp(1_000)));
        assert!(seed(&second, Timestamp(2_000)));
        // Already migrated, at each opener's own time, with no Store opened.
        let (one, two) = (applied_at(&first), applied_at(&second));
        assert!(!one.is_empty());
        assert_eq!(one.len(), two.len());
        assert!(one.iter().all(|at| *at == 1_000), "{one:?}");
        assert!(two.iter().all(|at| *at == 2_000), "{two:?}");
        // A file already there is left alone.
        assert!(!seed(&first, Timestamp(3_000)));
        assert!(applied_at(&first).iter().all(|at| *at == 1_000));
        // One template for the process: the same file both times.
        assert_eq!(template(), template());
        assert!(template().is_some());
    }

    #[test]
    fn a_store_from_the_template_is_the_openers_alone_and_in_wal() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testing::TempDir::new("store-template", "mode");
        let path = dir.join("yard.db");
        let store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(5)))).unwrap();
        let mode: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let synchronous: i64 = store
            .conn
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 0);
        let bits = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(bits, 0o600);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.contains(".template-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_path_whose_directory_is_missing_is_still_refused() {
        let dir = crate::testing::TempDir::new("store-template", "missing");
        let path = dir.join("no-such-dir/yard.db");
        assert!(Store::open(&path, Arc::new(FakeClock::new(Timestamp(5)))).is_err());
    }
}
