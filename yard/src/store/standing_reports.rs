//! The standing reports roles write (console-api.md, "Standing reports"): a
//! row a write, never changed. Edited for what a write keeps and which row a
//! read takes. The file's shape is `service/console/reports/standing.rs`'s.

use rusqlite::OptionalExtension;
use serde_json::Value;

use super::{Store, StoreError};
use crate::types::Timestamp;

/// One written report.
#[derive(Debug, Clone, PartialEq)]
pub struct StandingReport {
    pub by: String,
    pub at: Timestamp,
    pub body: Value,
}

impl Store {
    /// Keeps `body` as `repo`'s report, written by `by` now.
    pub fn write_report(&self, repo: &str, by: &str, body: &Value) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reports (repo, \"by\", at, body) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![repo, by, self.now().0, body.to_string()],
        )?;
        Ok(())
    }

    /// `repo`'s newest report, when it has one.
    pub fn latest_report(&self, repo: &str) -> Result<Option<StandingReport>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT \"by\", at, body FROM reports WHERE repo = ?1
                 ORDER BY at DESC, rowid DESC LIMIT 1",
                [repo],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(by, at, body)| {
            let body = serde_json::from_str(&body)?;
            Ok(StandingReport {
                by,
                at: Timestamp(at),
                body,
            })
        })
        .transpose()
    }
}
