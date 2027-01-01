//! The "What changed" and "How to check" text yardd last wrote on a
//! ticket's pull request from its handoffs, so a later write can tell new
//! text from a section edited on the pull request
//! (`docs/design/descriptions.md`, section 4).

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::TicketId;

/// The two sections' text from the handoff; "" is a section with none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrWritten {
    pub changed: String,
    pub check: String,
}

impl Store {
    pub fn pr_written(&self, ticket: TicketId) -> Result<Option<PrWritten>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT changed, checked FROM pr_written WHERE ticket_id = ?1",
                params![ticket.0],
                |row| {
                    Ok(PrWritten {
                        changed: row.get(0)?,
                        check: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn set_pr_written(&self, ticket: TicketId, written: &PrWritten) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO pr_written (ticket_id, changed, checked) VALUES (?1, ?2, ?3)",
            params![ticket.0, written.changed, written.check],
        )?;
        Ok(())
    }
}
