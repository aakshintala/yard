//! `yard config reload` under write load leaves the store's SQLite locks
//! alone (t-781): an outside read-write connection that opens and closes
//! after the reload must not take itself for the last one, checkpoint and
//! delete the WAL under `yardd`'s open store.
//!
//! The closer runs in another process: within one, SQLite shares a file's
//! lock state between connections, so it would never take itself for the
//! last. It opens through the `unix-excl` VFS, which trusts the database
//! file's locks alone, as an older `sqlite3` does. The bundled SQLite's
//! default VFS also checks the `-shm` file's locks, which a dropped fd on
//! the database leaves in place, so it would not show the bug.

use crate::StoreConfig;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::tests::{live, reload, server, write};
use crate::service::server::Response;
use crate::store::Store;
use crate::testing::TempDir;

/// Set in the child [`close_from_another_process`] starts: the database
/// [`a_read_write_connection_opens_and_closes`] opens.
const CLOSER_DATABASE: &str = "YARD_TEST_RELOAD_CLOSER_DATABASE";

/// Run [`a_read_write_connection_opens_and_closes`] in a child of this test
/// binary, on `database`.
fn close_from_another_process(database: &std::path::Path) {
    let exe = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let child = format!("{module}::a_read_write_connection_opens_and_closes");
    let out = crate::testing::command(&exe)
        .args(["--exact", child.as_str(), "--test-threads=1"])
        .env(CLOSER_DATABASE, database)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("1 passed"), "the child ran nothing: {text}");
}

/// The closer's half: nothing unless [`CLOSER_DATABASE`] names a database.
/// While the store holds its locks the closer is refused, which is right;
/// when it gets in, it reads and closes, and its close checkpoints and
/// deletes the WAL if it finds itself alone.
#[test]
fn a_read_write_connection_opens_and_closes() {
    // hermetic: the test below sets it for this child process.
    let Some(database) = std::env::var_os(CLOSER_DATABASE) else {
        return;
    };
    let closer = rusqlite::Connection::open_with_flags_and_vfs(
        &database,
        rusqlite::OpenFlags::default(),
        c"unix-excl",
    )
    .unwrap();
    // Refused for a lock is right; any other failure is not.
    match closer.query_row("SELECT count(*) FROM tickets", [], |row| {
        row.get::<_, i64>(0)
    }) {
        Ok(_) => {}
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) => {}
        Err(error) => panic!("the closer's query failed for another reason: {error}"),
    }
}

#[test]
fn a_reload_under_write_load_next_to_a_read_write_closer_keeps_the_store_whole() {
    let dir = TempDir::new("reload", "locks");
    let path = write(&dir, |text| text);
    let live = live(&path);
    let database = live.get().database.clone();
    let wal = std::path::PathBuf::from(format!("{}-wal", database.display()));
    let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(crate::ports::clock::SystemClock);
    drop(Store::open_configured(&live.get(), clock.clone()).unwrap());

    // The writer: `yardd`'s store, open and writing for the whole test.
    let stop = Arc::new(AtomicBool::new(false));
    let written = Arc::new(AtomicUsize::new(0));
    // The closer's window: `pause` asks the writer to stop between writes,
    // `idle` says it has, its store still open.
    let pause = Arc::new(AtomicBool::new(false));
    let idle = Arc::new(AtomicBool::new(false));
    let writer = {
        let (stop, pause, idle, written, database, clock) = (
            stop.clone(),
            pause.clone(),
            idle.clone(),
            written.clone(),
            database.clone(),
            clock.clone(),
        );
        std::thread::spawn(move || {
            let store = Store::open(&database, clock).unwrap();
            while !stop.load(Ordering::SeqCst) {
                if pause.load(Ordering::SeqCst) {
                    idle.store(true, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    continue;
                }
                idle.store(false, Ordering::SeqCst);
                let n = written.load(Ordering::SeqCst);
                let name = format!("written-{n}");
                store
                    .new_ticket(&crate::store::testing::new_ticket(&name, &[]))
                    .unwrap();
                written.fetch_add(1, Ordering::SeqCst);
                // A pause between writes lets the reload's own write in.
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            store
        })
    };
    // A writer that ended (a panic, a failed write) fails the test here
    // instead of leaving it waiting.
    let until = |what: &str, done: &dyn Fn() -> bool| {
        while !done() {
            assert!(!writer.is_finished(), "the writer ended while {what}");
            std::thread::yield_now();
        }
    };
    let wait_for = |more: usize| {
        let target = written.load(Ordering::SeqCst) + more;
        until("the test waited for writes", &|| {
            written.load(Ordering::SeqCst) >= target
        });
    };
    wait_for(20);

    match reload(&server(&live)) {
        Response::Ok(_) => {}
        Response::Error(error) => panic!("{error}"),
    }
    wait_for(20);

    pause.store(true, Ordering::SeqCst);
    until("the test waited for it to idle", &|| {
        idle.load(Ordering::SeqCst)
    });
    close_from_another_process(&database);
    pause.store(false, Ordering::SeqCst);
    wait_for(20);
    assert!(
        wal.exists(),
        "the closer took itself for the last connection and removed the WAL"
    );

    stop.store(true, Ordering::SeqCst);
    let store = writer.join().unwrap();
    let written = written.load(Ordering::SeqCst);
    drop(store);

    let check = rusqlite::Connection::open(&database).unwrap();
    let integrity: String = check
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let kept: i64 = check
        .query_row(
            "SELECT count(*) FROM tickets WHERE title LIKE 'written-%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        kept as usize, written,
        "writes made after the closer were lost"
    );
}
