//! Test stores copied from one migrated template (t-853, t-1530).
//!
//! In a test build, [`Store::open`] and [`Store::open_backed_up`] given a path
//! with no file at it copy the template there instead of running every
//! migration on a new file, and [`Store::in_memory`] restores it into memory.
//! The template is kept beside the test binary, named for that build of it,
//! so every process running it shares one: nextest gives each test its own
//! process. A rebuild makes a new one and removes the old. It is migrated
//! with the clock at [`TEMPLATE_AT`]; a copy has the times the migrations recorded
//! rewritten to the opening clock's, so it holds what a store migrated at
//! that time holds (tested below). A path that cannot be written is left to
//! SQLite to report, as before.
//!
//! Test connections also run with `synchronous = OFF` ([`Store::connect`]):
//! a test store never outlives an OS crash. Neither applies outside tests.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, MAIN_DB, backup::Progress};

use super::{Store, StoreError};
use crate::values::clock::Clock;
use crate::values::clock::fake::FakeClock;
use crate::values::ids::Timestamp;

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

/// A store in memory holding the template, its migrations' times the
/// clock's. `None` when there is no template or it cannot be read.
pub(super) fn in_memory(clock: &Arc<dyn Clock>) -> Option<Result<Store, StoreError>> {
    let mut conn = Connection::open_in_memory().ok()?;
    conn.restore(MAIN_DB, template()?, None::<fn(Progress)>)
        .ok()?;
    retime_on(&conn, clock.now()).ok()?;
    Some(Store::prepare(conn, clock.clone()))
}

/// Set the times the migrations recorded in the store at `path` to `now`.
fn retime(path: &Path, now: Timestamp) -> rusqlite::Result<()> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "synchronous", "OFF")?;
    retime_on(&conn, now)?;
    conn.close().map_err(|(_, error)| error)
}

fn retime_on(conn: &Connection, now: Timestamp) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for sql in TIMED {
        tx.execute(sql, [now.0])?;
    }
    tx.commit()
}

/// The template: a store migrated at [`TEMPLATE_AT`], closed. `None` when it
/// could not be made.
fn template() -> Option<&'static Path> {
    static TEMPLATE: OnceLock<Option<PathBuf>> = OnceLock::new();
    TEMPLATE.get_or_init(|| shared().or_else(own)).as_deref()
}

/// The template every process of this test binary shares, beside it.
fn shared() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let built = std::fs::metadata(&exe).ok()?;
    let nanos = built.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let binary = exe.file_name()?.to_str()?;
    let prefix = format!("{binary}.template-");
    let name = format!("{prefix}{}-{}.db", nanos.as_nanos(), built.len());
    let path = exe.with_file_name(&name);
    if !path.exists() {
        remove_others(exe.parent()?, &prefix, &name);
        make(&path)?;
    }
    Some(path)
}

/// Remove the templates, whole or partly made, of earlier builds of a binary.
fn remove_others(dir: &Path, prefix: &str, current: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with(prefix) && !name.starts_with(current))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A template for this process alone, when the shared one cannot be made.
fn own() -> Option<PathBuf> {
    let dir = crate::store::testing::temp_path("store-template");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("template.db");
    make(&path)?;
    Some(path)
}

/// Put a migrated store at `path`, unless one is there. It is made under a
/// name of this process's and renamed into place, so processes making it at
/// once each leave a whole file.
fn make(path: &Path) -> Option<()> {
    if path.exists() {
        return Some(());
    }
    let mut part = path.file_name()?.to_os_string();
    part.push(format!(
        ".{}-{}",
        std::process::id(),
        super::next_instance()
    ));
    let part = path.with_file_name(part);
    let made = migrate_new(&part).is_some() && std::fs::rename(&part, path).is_ok();
    if !made {
        let _ = std::fs::remove_file(&part);
    }
    made.then_some(())
}

fn migrate_new(path: &Path) -> Option<()> {
    let clock = Arc::new(FakeClock::new(TEMPLATE_AT));
    let store = Store::prepare(Store::connect(path).ok()?, clock).ok()?;
    // Out of WAL, so the one file is the whole store and a database in
    // memory can take its pages; `Store::connect` puts a copy back in WAL.
    store
        .conn
        .pragma_update(None, "journal_mode", "DELETE")
        .ok()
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
        let dir = crate::store::testing::TempDir::new("store-template", "same");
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
        let dir = crate::store::testing::TempDir::new("store-template", "seeded");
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
        // One template: the same file both times.
        assert_eq!(template(), template());
        assert!(template().is_some());
    }

    #[test]
    fn a_store_from_the_template_is_the_openers_alone_and_in_wal() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::store::testing::TempDir::new("store-template", "mode");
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
    fn a_template_already_made_is_not_migrated_again() {
        use std::os::unix::fs::MetadataExt;
        let dir = crate::store::testing::TempDir::new("store-template", "made");
        let path = dir.join("template.db");
        make(&path).unwrap();
        let first = std::fs::metadata(&path).unwrap();
        make(&path).unwrap();
        let second = std::fs::metadata(&path).unwrap();
        assert_eq!(
            (first.ino(), first.mtime_nsec()),
            (second.ino(), second.mtime_nsec())
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn only_the_templates_of_other_builds_are_removed() {
        let dir = crate::store::testing::TempDir::new("store-template", "others");
        let keep = ["yard-1.template-2.db", "yard-1.template-2.db.9-0", "yard-1"];
        let gone = ["yard-1.template-1.db", "yard-1.template-1.db.9-0"];
        for name in keep.iter().chain(&gone) {
            std::fs::write(dir.join(name), "").unwrap();
        }
        remove_others(&dir, "yard-1.template-", "yard-1.template-2.db");
        assert!(keep.iter().all(|name| dir.join(name).exists()));
        assert!(!gone.iter().any(|name| dir.join(name).exists()));
    }

    #[test]
    fn a_store_in_memory_holds_what_a_migrated_one_holds() {
        let dir = crate::store::testing::TempDir::new("store-template", "memory");
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
        let restored = in_memory(&clock).unwrap().unwrap();
        let migrated = dir.join("migrated.db");
        drop(Store::prepare(Store::connect(&migrated).unwrap(), clock).unwrap());
        let copy = dir.join("restored.db");
        restored
            .conn
            .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
            .unwrap();
        assert_eq!(dump(&copy), dump(&migrated));
    }

    #[test]
    fn a_path_whose_directory_is_missing_is_still_refused() {
        let dir = crate::store::testing::TempDir::new("store-template", "missing");
        let path = dir.join("no-such-dir/yard.db");
        assert!(Store::open(&path, Arc::new(FakeClock::new(Timestamp(5)))).is_err());
    }

    /// nextest runs every test in its own process, so a template kept per
    /// process is migrated again by every test that opens a store (t-1530).
    #[test]
    fn a_second_test_process_reuses_the_migrated_template() {
        const CHILD: &str = "YARD_TEMPLATE_TEST_CHILD";
        const MARK: &str = "template at ";
        let ours = template().unwrap().display().to_string();
        if crate::store::testing::opt_in(CHILD).is_some() {
            println!("\n{MARK}{ours}");
            return;
        }
        let name = "store::template::tests::a_second_test_process_reuses_the_migrated_template";
        let child = crate::store::testing::command(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        let out = String::from_utf8(child.stdout).unwrap();
        let theirs = out
            .lines()
            .find_map(|line| line.strip_prefix(MARK))
            .unwrap();
        assert_eq!(ours, theirs, "each process migrates its own template");
    }
}
