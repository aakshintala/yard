//! Putting a store's connection into WAL mode, waiting out a busy store.
//!
//! SQLite takes the lock for a switch into WAL without calling the busy
//! handler, so `busy_timeout` does not cover `PRAGMA journal_mode = WAL`:
//! several connections opening a store that is new, or not yet WAL, at once
//! can get SQLITE_BUSY straight away. A worker listener check that opened its
//! store then refused the worker with "database is locked" (t-573). Here a
//! store already in WAL is left as it is, and a busy switch is tried again
//! until the same five seconds every other statement waits have passed.

use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode};

use super::StoreError;

/// How long a busy store is waited for, as `busy_timeout` waits.
pub(super) const BUSY_WAIT: Duration = Duration::from_secs(5);

/// Put `conn` into WAL mode, or say what mode it stayed in.
pub(super) fn into_wal(conn: &Connection) -> Result<(), StoreError> {
    retry_busy(|| switch(conn))
}

fn retry_busy(mut attempt: impl FnMut() -> rusqlite::Result<String>) -> Result<(), StoreError> {
    let deadline = Instant::now() + BUSY_WAIT;
    loop {
        match attempt() {
            Ok(mode) if mode == "wal" => return Ok(()),
            Ok(mode) => return Err(StoreError::NotWal(mode)),
            Err(error) if busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn switch(conn: &Connection) -> rusqlite::Result<String> {
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if mode == "wal" {
        return Ok(mode);
    }
    conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
}

fn busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::*;

    #[test]
    fn many_connections_switching_a_new_store_at_once_all_get_wal() {
        let dir = crate::store::testing::TempDir::new("store-wal", "race");
        for round in 0..40 {
            let path = dir.join(format!("round-{round}.db"));
            let barrier = Arc::new(Barrier::new(8));
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    let path = path.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        let conn = Connection::open(&path).unwrap();
                        conn.busy_timeout(BUSY_WAIT).unwrap();
                        barrier.wait();
                        into_wal(&conn)
                    })
                })
                .collect();
            for thread in threads {
                thread.join().unwrap().unwrap();
            }
        }
    }

    fn busy_error() -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None)
    }

    #[test]
    fn a_busy_switch_is_tried_again_and_then_succeeds() {
        let mut calls = 0;
        let result = retry_busy(|| {
            calls += 1;
            if calls <= 3 {
                Err(busy_error())
            } else {
                Ok("wal".to_string())
            }
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(calls, 4, "three busy attempts, then the one that succeeds");
    }

    #[test]
    fn a_store_busy_until_released_then_switches_to_wal() {
        let dir = crate::store::testing::TempDir::new("store-wal", "released");
        let path = dir.join("released.db");
        let holder = Connection::open(&path).unwrap();
        holder
            .execute_batch("CREATE TABLE t (x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);")
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            holder.execute_batch("COMMIT").unwrap();
        });
        let conn = Connection::open(&path).unwrap();
        conn.busy_timeout(Duration::from_millis(10)).unwrap();
        let started = Instant::now();
        into_wal(&conn).unwrap();
        release.join().unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(250),
            "the switch could not have succeeded before the blocker released"
        );
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[test]
    fn a_store_held_past_the_wait_is_still_refused() {
        let dir = crate::store::testing::TempDir::new("store-wal", "held");
        let path = dir.join("held.db");
        let holder = Connection::open(&path).unwrap();
        holder
            .execute_batch("CREATE TABLE t (x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);")
            .unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.busy_timeout(Duration::from_millis(10)).unwrap();
        let started = Instant::now();
        let error = into_wal(&conn).unwrap_err();
        assert!(started.elapsed() >= BUSY_WAIT, "gave up early");
        assert!(matches!(error, StoreError::Sqlite(_)), "{error:?}");
    }
}
