//! `main:<owner>/<name>:green:<sha>`: the repo's main has passed at or after
//! a commit (`docs/design/roles.md`, section 2a). The dispatcher reads main
//! and fires here.
//!
//! Holds: the open waits on main and their firing.
//!
//! Edit it for: what the `due` post says.

use rusqlite::params;

use super::{CommitmentState, Trigger, text_of};
use crate::store::{Store, StoreError};
use crate::values::ids::CommitSha;

impl Store {
    /// The open commitments that wait for a main, as (id, repo, sha).
    pub(crate) fn main_waits(&self) -> Result<Vec<(i64, String, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, trigger FROM commitments
             WHERE state = ?1 AND trigger LIKE 'main:%' ORDER BY id",
        )?;
        let rows = statement.query_map(params![text_of(CommitmentState::Open)?], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut waits = Vec::new();
        for row in rows {
            let (id, written) = row?;
            if let Trigger::MainGreen { repo, sha } = Trigger::parse(&written)? {
                waits.push((id, repo, sha));
            }
        }
        Ok(waits)
    }

    /// Fire the `main:` commitment `id`: main passed at `green`.
    pub(crate) fn fire_main_green(&self, id: i64, green: &CommitSha) -> Result<(), StoreError> {
        self.joined(|| {
            let line = format!("main passed at {}", &green.0[..green.0.len().min(7)]);
            self.fire(&self.commitment(id)?, &line, None)?;
            Ok(())
        })
    }
}
