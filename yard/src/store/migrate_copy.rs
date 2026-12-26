//! `yard migrate-copy <file>`: apply every pending migration to a copy of
//! the store, for `scripts/check-direct-migration.sh`. Not a user command.
//!
//! Holds: The migration of a store copy, with the role names a data step
//! needs read from the copy itself, since a copy has no config beside it.
//!
//! Edit it for: What a copy needs before its migrations run.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use super::{Store, StoreError, store_lock};
use crate::ports::clock::SystemClock;

/// The first argument that makes `yard` answer with [`migrate_copy_main`].
pub const MIGRATE_COPY_ARG: &str = "migrate-copy";

/// Migrate the store copy the one argument names; the exit code.
pub fn migrate_copy_main(args: &[OsString]) -> u8 {
    let [file] = args else {
        let _ = writeln!(std::io::stderr(), "usage: yard migrate-copy <store copy>");
        return 2;
    };
    match migrate_copy(Path::new(file)) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "yard migrate-copy: {error}");
            1
        }
    }
}

/// Apply every pending migration to the store copy at `path`, with no
/// backup: the caller keeps the original. Refuses a store `yardd` runs on.
fn migrate_copy(path: &Path) -> Result<(), StoreError> {
    if !path.is_file() {
        return Err(StoreError::Board(format!(
            "{} is not a file",
            path.display()
        )));
    }
    let _share = store_lock::share(path)?;
    let conn = Store::connect(path)?;
    let roles = roles_in(&conn)?;
    Store::prepare_for(conn, Arc::new(SystemClock), roles)?;
    Ok(())
}

/// The roles the copy knows: each that has a standing topic or has run.
/// None in a store that has no such table yet.
fn roles_in(conn: &rusqlite::Connection) -> Result<Vec<String>, StoreError> {
    let mut roles = std::collections::BTreeSet::new();
    for table in ["standing_topics", "activations"] {
        let held: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )?;
        if held {
            let mut names = conn.prepare(&format!("SELECT DISTINCT role FROM {table}"))?;
            for name in names.query_map([], |row| row.get::<_, String>(0))? {
                roles.insert(name?);
            }
        }
    }
    Ok(roles.into_iter().collect())
}
