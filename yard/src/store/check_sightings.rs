//! What the wait pass last saw of a ticket's head checks running
//! (`docs/design/pipeline.md` section 8, `stall:<ticket>`).
//!
//! Holds: The `check_sightings` table, one row a ticket, kept apart from its
//! events so that a read of the checks resets no clock of the ticket's.
//!
//! Edit it for: What is kept of a read of the checks.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// The last read of a ticket's head checks that showed one running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CheckSighting {
    pub(crate) running_at: Timestamp,
    /// Whether no later read has shown none running.
    pub(crate) still_running: bool,
}

impl Store {
    /// A read of `ticket`'s head checks, made now, showed at least one
    /// running (`running`) or none.
    pub(crate) fn see_checks(&self, ticket: TicketId, running: bool) -> Result<(), StoreError> {
        if running {
            self.conn.execute(
                "INSERT INTO check_sightings (ticket, running_at, still_running)
                 VALUES (?1, ?2, 1)
                 ON CONFLICT (ticket) DO UPDATE SET running_at = ?2, still_running = 1",
                params![ticket.0, self.now().0],
            )?;
        } else {
            self.conn.execute(
                "UPDATE check_sightings SET still_running = 0
                 WHERE ticket = ?1 AND still_running = 1",
                params![ticket.0],
            )?;
        }
        Ok(())
    }

    /// `None` when no read of `ticket`'s checks has shown one running.
    pub(crate) fn check_sighting(
        &self,
        ticket: TicketId,
    ) -> Result<Option<CheckSighting>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT running_at, still_running FROM check_sightings WHERE ticket = ?1",
                params![ticket.0],
                |row| {
                    Ok(CheckSighting {
                        running_at: Timestamp(row.get(0)?),
                        still_running: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }
}
