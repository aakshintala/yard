//! What `yardd` was doing in each five minutes, with its memory
//! (`docs/contracts.md`, Service).
//!
//! Holds: The `yardd_work` table and its retention.
//!
//! Edit it for: What is kept of a window's work, or how long.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::yardd_samples::YARDD_SAMPLE_DAYS;
use super::{Store, StoreError};
use crate::types::Timestamp;

/// One kind of work over a window. A figure is `None` when memory could not
/// be read. The maxima are over the kind's runs, and take in whatever else
/// ran at the same time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct WorkKind {
    pub(crate) runs: u64,
    /// The most memory grew from a run's start to its end.
    pub(crate) rise_bytes: Option<u64>,
    /// The most the process's peak grew over a run: a spike freed again.
    pub(crate) peak_rise_bytes: Option<u64>,
    /// The most memory read at a run's start or end.
    pub(crate) high_bytes: Option<u64>,
}

impl WorkKind {
    /// Take in more noted of the same kind in the same window.
    pub(crate) fn add(&mut self, more: WorkKind) {
        self.runs += more.runs;
        self.rise_bytes = self.rise_bytes.max(more.rise_bytes);
        self.peak_rise_bytes = self.peak_rise_bytes.max(more.peak_rise_bytes);
        self.high_bytes = self.high_bytes.max(more.high_bytes);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WorkWindow {
    /// When the window started.
    pub(crate) at: i64,
    /// When the run of `yardd` that did the work started.
    pub(crate) run_started: i64,
    pub(crate) kinds: BTreeMap<String, WorkKind>,
}

impl Store {
    /// Add `windows` to what is kept of each, and delete those
    /// older than [`YARDD_SAMPLE_DAYS`] at `now`.
    pub(crate) fn save_yardd_work(
        &self,
        windows: &[WorkWindow],
        now: i64,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            for window in windows {
                let kept: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT kinds FROM yardd_work WHERE at = ?1 AND run_started = ?2",
                        params![window.at, window.run_started],
                        |row| row.get(0),
                    )
                    .optional()?;
                let mut kinds: BTreeMap<String, WorkKind> = match kept {
                    Some(kept) => serde_json::from_str(&kept)?,
                    None => BTreeMap::new(),
                };
                for (name, kind) in &window.kinds {
                    kinds.entry(name.clone()).or_default().add(kind.clone());
                }
                self.conn.execute(
                    "INSERT OR REPLACE INTO yardd_work (at, run_started, kinds)
                     VALUES (?1, ?2, ?3)",
                    params![
                        window.at,
                        window.run_started,
                        serde_json::to_string(&kinds)?
                    ],
                )?;
            }
            self.conn.execute(
                "DELETE FROM yardd_work WHERE at < ?1",
                [now - YARDD_SAMPLE_DAYS * 86_400_000],
            )?;
            Ok(())
        })
    }

    /// The windows that started at or after `since`, oldest first.
    pub(crate) fn yardd_work(&self, since: Timestamp) -> Result<Vec<WorkWindow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT at, run_started, kinds FROM yardd_work
             WHERE at >= ?1 ORDER BY at, run_started",
        )?;
        let mut rows = statement.query([since.0])?;
        let mut windows = Vec::new();
        while let Some(row) = rows.next()? {
            let kinds: String = row.get(2)?;
            windows.push(WorkWindow {
                at: row.get(0)?,
                run_started: row.get(1)?,
                kinds: serde_json::from_str(&kinds)?,
            });
        }
        Ok(windows)
    }
}
