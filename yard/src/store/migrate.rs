//! The migration runner's steps that are not SQL: what a migration does in
//! Rust, in its transaction, after its SQL file has run.
//!
//! Edit it for: A migration whose data change SQL cannot say: add an arm to
//! [`data_step`] named by the migration. The runner and its backups are in
//! `mod.rs`; the schema itself lives in `migrations/`.

use rusqlite::Transaction;

use super::{StoreError, baseline, blocks};
use crate::types::Timestamp;

/// The part of a migration SQL cannot say, run in its transaction right
/// after its SQL: by the migration's name.
pub(super) fn data_step(
    tx: &Transaction<'_>,
    name: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    match name {
        baseline::BASELINE => {
            baseline::set_generation(tx, baseline::squashes().len())?;
            blocks::start_record(tx, now)
        }
        _ => Ok(()),
    }
}
