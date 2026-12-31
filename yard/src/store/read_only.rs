//! Reads of a store file that open it read-only (t-745). A process other
//! than `yardd` that only reads the store opens it this way: it migrates,
//! backfills and seeds nothing, so it cannot write a store `yardd` owns
//! (`docs/contracts.md`, Rules 1).
//!
//! Holds: Opens that cannot write: `Store::open_read_only` (no migration, no
//! backfill, no seed; `yard doctor` reads tokens through it),
//! `Store::quick_check` (the `pragma quick_check` rows), and the checks a
//! rehearsal makes (`Store::full_check`, `Store::next_migration`).
//!
//! Edit it for: A reader that must not touch a store `yardd` may be running on.

use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags};

use super::{Store, StoreError};
use crate::values::clock::Clock;

fn connect(path: &Path) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

impl Store {
    /// The store file at `path`, opened read-only and as it is: no
    /// migration runs, so a store of an older schema is read as it stands
    /// and any write through it fails.
    pub(crate) fn open_read_only(path: &Path, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        let mut store = Store::bare(connect(path)?, clock)?;
        store.stops_unkept = !store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'ticket_stops')",
            [],
            |row| row.get(0),
        )?;
        Ok(store)
    }

    /// The rows of `pragma quick_check` on the store file at `path`, read on
    /// a read-only connection: `["ok"]` when it passes.
    pub(crate) fn quick_check(path: &Path) -> Result<Vec<String>, StoreError> {
        let conn = connect(path)?;
        let mut statement = conn.prepare("PRAGMA quick_check")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What `pragma integrity_check` and `pragma foreign_key_check` find in
    /// the store file at `path`, read on a read-only connection; empty when
    /// both pass.
    pub(crate) fn full_check(path: &Path) -> Result<Vec<String>, StoreError> {
        let conn = connect(path)?;
        let mut found: Vec<String> = conn
            .prepare("PRAGMA integrity_check")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        found.retain(|row| row != "ok");
        let mut statement = conn.prepare("PRAGMA foreign_key_check")?;
        let broken = statement.query_map([], |row| {
            let (table, id, parent): (String, Option<i64>, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            let id = id.map(|id| format!(" {id}")).unwrap_or_default();
            Ok(format!(
                "row{id} of {table} names a missing row of {parent}"
            ))
        })?;
        for row in broken {
            found.push(row?);
        }
        Ok(found)
    }

    /// The first migration of this build the store file at `path` does not
    /// record, read on a read-only connection.
    pub(crate) fn next_migration(path: &Path) -> Result<Option<String>, StoreError> {
        let conn = connect(path)?;
        let mut recorded =
            conn.prepare("SELECT EXISTS (SELECT 1 FROM migrations WHERE name = ?1)")?;
        for (name, _) in super::MIGRATIONS {
            if !recorded.query_row([name], |row| row.get::<_, bool>(0))? {
                return Ok(Some((*name).to_string()));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
