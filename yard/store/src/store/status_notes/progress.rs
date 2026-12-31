//! The Progress section of a status note's facts pack (`docs/design/roles.md`,
//! section 3, "The status note"; t-3309): the tickets the repo merged in the
//! last 24 hours against its daily average over the 7 days before, so that
//! "What's going right" always has a before and after figure to give.
//!
//! Holds: the section's text. The two periods are the ones the Cost section
//! judges, from `cost.rs`, so both sections count merges the same way.
//!
//! Edit it for: what the pack says of progress.

use crate::store::{Store, StoreError};
use crate::values::ids::Timestamp;

impl Store {
    /// The Progress section of the pack of a note started at `started`: the
    /// last 24 hours, then the daily average of the 7 days before them. Both
    /// lines are always given, even when nothing merged.
    pub(super) fn progress_section(
        &self,
        repo: &str,
        started: Timestamp,
    ) -> Result<Vec<String>, StoreError> {
        let compared = self.compared(repo, started)?;
        Ok(vec![
            format!("- Tickets merged, last 24 hours: {}.", compared.day.merged),
            format!(
                "- Tickets merged, daily average of the 7 days before: {:.1}.",
                f64::from(compared.week.merged) / 7.0
            ),
        ])
    }
}
