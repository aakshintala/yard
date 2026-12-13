//! The squash of the migrations into `0000_baseline` (contracts.md,
//! Migrations): the names the baseline replaced, and folding a store's
//! records of them into one record of the baseline at open.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction};

use super::StoreError;

/// The migration that holds the schema and seed rows of every migration it
/// replaced. Its name sorts before every dated name, so a migration from a
/// branch cut before a squash still applies after it.
pub(super) const BASELINE: &str = "0000_baseline";

/// `migrations/replaced.txt`: the names the baseline replaced, a `## squash`
/// line opening each squash's names. `#` lines are comments.
const REPLACED: &str = include_str!("migrations/replaced.txt");

/// The replaced names, one list per squash, oldest first.
pub(super) fn squashes() -> Vec<Vec<&'static str>> {
    read(REPLACED)
}

fn read(text: &str) -> Vec<Vec<&str>> {
    let mut squashes: Vec<Vec<&str>> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("## squash") {
            squashes.push(Vec::new());
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Some(names) = squashes.last_mut()
        {
            names.push(line);
        }
    }
    squashes
}

/// The migration whose `applied_at` said when `condition_spans` began to
/// record: the waits report counts nothing before it (D-158-1).
const SPANS_ADDED: &str = "202612071200_condition_spans";

/// In the caller's transaction: when the store records any replaced name,
/// replace those records with one of [`BASELINE`]. A store must record every
/// name the newest squash replaced, and, unless it records the baseline
/// already, every name an earlier one replaced: else it is older than the
/// baseline and is refused, unchanged.
pub(super) fn fold(tx: &Transaction<'_>, squashes: &[Vec<&str>]) -> Result<(), StoreError> {
    let recorded: BTreeSet<String> = {
        let mut statement = tx.prepare("SELECT name FROM migrations")?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    let replaced: Vec<&str> = squashes.iter().flatten().copied().collect();
    let folded = recorded.contains(BASELINE);
    if folded && generation(tx)? >= squashes.len() {
        return Ok(());
    }
    if !folded && !replaced.iter().any(|name| recorded.contains(*name)) {
        return Ok(());
    }
    // A store that has the baseline of an earlier squash must record every
    // name the newest one replaced, though none is also a way to be older.
    let needed = match squashes.split_last() {
        Some((newest, _)) if folded => newest.clone(),
        _ => replaced.clone(),
    };
    if let Some(missing) = needed.iter().find(|name| !recorded.contains(**name)) {
        return Err(StoreError::BeforeBaseline(format!(
            "it records some of the migrations {BASELINE} replaced but not {missing}"
        )));
    }
    // The waits report reads where its record starts from the baseline's
    // record once this one is gone: keep the start in the cut, which only
    // moves forward.
    let spans: Option<i64> = tx
        .query_row(
            "SELECT applied_at FROM migrations WHERE name = ?1",
            [SPANS_ADDED],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(at) = spans {
        tx.execute(
            "INSERT INTO condition_spans_cut (id, cut_at) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET cut_at = MAX(cut_at, excluded.cut_at)",
            [at],
        )?;
    }
    // The baseline's schema has been in the store since its first migration.
    let first: i64 = tx.query_row("SELECT MIN(applied_at) FROM migrations", [], |row| {
        row.get(0)
    })?;
    for name in &replaced {
        tx.execute("DELETE FROM migrations WHERE name = ?1", [name])?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO migrations (name, applied_at) VALUES (?1, ?2)",
        rusqlite::params![BASELINE, first],
    )?;
    set_generation(tx, squashes.len())?;
    Ok(())
}

/// How many squashes the baseline recorded in the store holds, kept in the
/// file's `application_id`: the baseline's name is the same in every squash,
/// so the records alone cannot say which one a store has.
pub(super) fn generation(conn: &Connection) -> Result<usize, StoreError> {
    let id: i64 = conn.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    Ok(usize::try_from(id).unwrap_or(0))
}

/// Record that the store holds the baseline of the newest squash.
pub(super) fn set_generation(conn: &Connection, squashes: usize) -> Result<(), StoreError> {
    conn.execute_batch(&format!("PRAGMA application_id = {squashes}"))?;
    Ok(())
}

#[cfg(test)]
#[path = "baseline/tests.rs"]
mod tests;
