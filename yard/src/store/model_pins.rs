//! A role's move of a parked ticket to another model (`yard unpark
//! --model`, `docs/design/models.md` section 3): the `unparked` that
//! records it, and the pin later jobs at that step read.

use rusqlite::{OptionalExtension, params};

use super::decisions::open_park_report;
use super::{EventRow, Store, StoreError, text};
use crate::conductor::ParkReport;
use crate::ports::job_runner::JobKind;
use crate::types::TicketId;

/// The entry a role pinned a step of a ticket to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelPin {
    /// The entry, `<model>[:<effort>]`.
    pub(crate) model: String,
    /// The role that named it.
    pub(crate) by: String,
}

impl Store {
    /// Release `ticket`'s park as [`Store::unpark`] does, with the entry
    /// `choose` takes for the park: the parked step's list and the entry on
    /// it. `guard`, then `choose`, run inside the transaction; when either
    /// refuses, nothing is written.
    pub(crate) fn unpark_to_model(
        &self,
        ticket: TicketId,
        by: &str,
        why: Option<&str>,
        choose: impl FnOnce(&ParkReport) -> Result<(JobKind, String), String>,
        guard: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let refused = |reason| StoreError::Refused { ticket, reason };
        let snapshot = self.workflow_snapshot(ticket)?;
        let tx = self.join()?;
        if why.is_some_and(|why| why.trim().is_empty()) {
            return Err(StoreError::BlankWhy);
        }
        guard().map_err(refused)?;
        let rows = self.events(ticket)?;
        let report =
            open_park_report(&rows).ok_or_else(|| refused(format!("{ticket} is not parked")))?;
        let (step, model) = choose(&report).map_err(refused)?;
        let row = self.unpark_moving(
            ticket,
            by,
            (false, why.map(str::trim)),
            Some((step, &model)),
            Some(snapshot),
            || Ok(()),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// The entry the latest `yard unpark --model` on `ticket` pinned the
    /// list of `step` to, and who named it; `None` when no role moved it.
    /// A later move replaces an earlier one, and a move before the ticket's
    /// latest reopening is over: it lasts until the ticket merges or closes.
    pub(crate) fn model_pin(
        &self,
        ticket: TicketId,
        step: JobKind,
    ) -> Result<Option<ModelPin>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(payload, '$.model'), json_extract(payload, '$.by')
                 FROM events
                 WHERE ticket_id = ?1 AND name = ?2 AND json_extract(payload, '$.step') = ?3
                   AND json_type(payload, '$.model') = 'text'
                   AND seq > COALESCE((SELECT MAX(seq) FROM events
                                       WHERE ticket_id = ?1 AND name = ?4), 0)
                 ORDER BY seq DESC LIMIT 1",
                params![
                    ticket.0,
                    crate::dispatcher::UNPARKED,
                    text(&step)?,
                    super::TICKET_REOPENED
                ],
                |row| {
                    Ok(ModelPin {
                        model: row.get(0)?,
                        by: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }
}
