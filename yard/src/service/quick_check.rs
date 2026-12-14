//! `pragma quick_check` on the store at `yardd`'s start (t-745, D-745-1).
//! A store that fails it is left as it is: `yardd` writes nothing to it,
//! leaves a marker file beside it and exits 3. The next start that passes
//! posts the saved failure as one alert and renames the marker.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::store::{NewPost, OWNER, PostKind, Store, StoreError, YARDD, format_stamp};
use crate::types::Timestamp;

/// The exit code of a `yardd` whose store fails quick_check.
pub const EXIT: u8 = 3;

/// How many quick_check rows the marker keeps.
const KEPT: usize = 20;

/// The marker a failed check leaves: `<store>.quick_check_failed`.
pub fn marker(database: &Path) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(".quick_check_failed");
    PathBuf::from(name)
}

/// Run quick_check on the store, read-only, before anything writes it.
/// Passes when there is no store yet. On a failure it writes the marker,
/// holding `now` and the first rows, and returns one line naming the store
/// and the first row.
pub fn at_start(database: &Path, now: Timestamp) -> Result<(), String> {
    if !database.exists() {
        return Ok(());
    }
    let rows = match rows(database) {
        Ok(rows) if rows == ["ok"] => return Ok(()),
        Ok(rows) => rows,
        Err(error) => vec![error.to_string()],
    };
    let first = rows.first().cloned().unwrap_or_default();
    let mut text = format!("{}\n", format_stamp(now));
    for row in rows.iter().take(KEPT) {
        text.push_str(row);
        text.push('\n');
    }
    let marker = marker(database);
    let written = match std::fs::write(&marker, text) {
        Ok(()) => String::new(),
        Err(error) => format!(
            " (the marker {} cannot be written: {error})",
            marker.display()
        ),
    };
    Err(format!(
        "the store {} fails quick_check, so nothing was written to it: {first}{written}",
        database.display()
    ))
}

fn rows(database: &Path) -> rusqlite::Result<Vec<String>> {
    let conn = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let mut statement = conn.prepare("PRAGMA quick_check")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    rows.collect()
}

/// After a passing check and the store's open: when a marker is left from
/// an earlier failure, post it as an alert from `yardd` to the owner and
/// one to the coordinator, and rename the marker to
/// `<marker>.<unix ms>` so it is kept and not posted again.
pub fn alert_earlier(store: &Store, database: &Path, now: Timestamp) -> Result<(), StoreError> {
    let marker = marker(database);
    let Ok(text) = std::fs::read_to_string(&marker) else {
        return Ok(());
    };
    let (at, saved) = text.split_once('\n').unwrap_or((text.as_str(), ""));
    let body = format!(
        "The store failed quick_check at {}; it passes now. What it said then:\n{}",
        at.trim(),
        saved.trim_end()
    );
    // `yardd` may not copy names in, so each gets the alert addressed.
    for addressee in [OWNER, "coordinator"] {
        store.new_post(&NewPost {
            sender: YARDD.to_string(),
            addressee: Some(addressee.to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: body.clone(),
        })?;
    }
    let mut kept = marker.clone().into_os_string();
    kept.push(format!(".{}", now.0));
    // The alert is posted; a marker that will not move is said, not fatal,
    // and is posted again at the next start.
    if let Err(error) = std::fs::rename(&marker, PathBuf::from(kept)) {
        eprintln!(
            "yardd: the marker {} cannot be renamed: {error}",
            marker.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
