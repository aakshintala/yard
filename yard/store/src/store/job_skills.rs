//! The skills pinned on a job's row (`docs/design/skills.md`).
//!
//! Holds: the write and the read of `jobs.skills`. Edit it for: what is kept
//! of a job's skills. What a pin holds is `yard_values::skills::Pin`.

use rusqlite::{OptionalExtension as _, params};

use super::{Store, StoreError};
use crate::values::ids::JobId;
use crate::values::skills::Pin;

impl Store {
    pub fn set_job_skills(&self, job: JobId, pin: &Pin) -> Result<(), StoreError> {
        let text = serde_json::to_string(pin).map_err(StoreError::Json)?;
        self.conn.execute(
            "UPDATE jobs SET skills = ?2 WHERE id = ?1",
            params![job.0, text],
        )?;
        Ok(())
    }

    /// What the job keyed `key` was given; `None` for a job given none.
    pub fn job_skills(&self, key: &str) -> Result<Option<Pin>, StoreError> {
        let text: Option<Option<String>> = self
            .conn
            .query_row("SELECT skills FROM jobs WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        text.flatten()
            .map(|text| serde_json::from_str(&text).map_err(StoreError::Json))
            .transpose()
    }
}
