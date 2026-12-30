//! `run:<owner>/<name>:<run id>:ended`: one workflow run has ended
//! (`docs/design/roles.md`, section 2a). The dispatcher reads the run and
//! fires here.
//!
//! Holds: the open waits on runs and their firing.
//!
//! Edit it for: which commitments wait on a run.

use rusqlite::params;

use super::{CommitmentState, Trigger, text_of};
use crate::store::{Store, StoreError};

impl Store {
    /// The open commitments that wait for a run, as (id, repo, run).
    pub fn run_waits(&self) -> Result<Vec<(i64, String, i64)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, trigger FROM commitments
             WHERE state = ?1 AND trigger LIKE 'run:%' ORDER BY id",
        )?;
        let rows = statement.query_map(params![text_of(CommitmentState::Open)?], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut waits = Vec::new();
        for row in rows {
            let (id, written) = row?;
            if let Trigger::RunEnded { repo, run } = Trigger::parse(&written)? {
                waits.push((id, repo, run));
            }
        }
        Ok(waits)
    }

    /// Fire the `run:` commitment `id` with `line`, unless it was ended
    /// while the run was read.
    pub fn fire_run_ended(&self, id: i64, line: &str) -> Result<(), StoreError> {
        self.joined(|| {
            let commitment = self.commitment(id)?;
            if commitment.state == CommitmentState::Open {
                self.fire(&commitment, line, None)?;
            }
            Ok(())
        })
    }
}
