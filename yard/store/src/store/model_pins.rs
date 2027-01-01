//! A role's move of a parked ticket to another model (`yard unpark
//! --model`, `docs/design/models.md` section 3): the `unparked` that
//! records it, and the pin later jobs at that step read.

use rusqlite::{OptionalExtension, params};

use super::decisions::{Decision, Ruled};
use super::{EventRow, Store, StoreError, text};
use crate::values::ids::TicketId;
use crate::values::runner::JobKind;
use crate::values::step::ParkReport;

pub use crate::values::runner::ModelPin;

impl Store {
    /// Release `ticket`'s park as [`Store::unpark`] does, with the entry
    /// `choose` takes for the park: the parked step's list and the entry on
    /// it. `guard`, then `choose`, run inside the transaction; when either
    /// refuses, nothing is written.
    pub fn unpark_to_model(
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
        let report = self
            .open_park_event(ticket)?
            .and_then(|row| match crate::values::event::Event::from_row(&row) {
                Ok(crate::values::event::Event::Parked(report)) => Some(report),
                _ => None,
            })
            .ok_or_else(|| refused(format!("{ticket} is not parked")))?;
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

    /// [`Store::unpark_to_model`] with a ruling (`yard unpark --model <m>
    /// --ruling <text>`): the ruling is recorded as a decision the next
    /// job's brief carries, as for any ruled unpark, and the same `unparked`
    /// pins the entry `choose` takes. `check` and `choose` run first, inside
    /// the transaction; when either refuses, nothing is written.
    pub fn unpark_to_model_ruled(
        &self,
        ticket: TicketId,
        by: &str,
        ruled: Ruled<'_>,
        choose: impl FnOnce(&ParkReport) -> Result<(JobKind, String), String>,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<Decision, StoreError> {
        self.unpark_ruled(ticket, by, ruled, false, check, Some(Box::new(choose)))
    }

    /// The entry the latest `yard unpark --model` on `ticket` pinned the
    /// list of `step` to, and who named it; `None` when no role moved it.
    /// A later move replaces an earlier one, and a move before the ticket's
    /// latest reopening is over: it lasts until the ticket merges or closes.
    pub fn model_pin(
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
                    crate::values::constants::UNPARKED,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::values::event::Event;
    use crate::values::step::{ParkReason, ParkReport, Step};
    use serde_json::json;

    #[test]
    fn model_move_uses_the_open_park_without_an_extra_history_read() {
        let (mut store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let (name, payload) = Event::Parked(ParkReport {
            step: Step::Build,
            reason: ParkReason::JobFailed,
            seen: "failed".into(),
            logs: vec![],
        })
        .to_row()
        .unwrap();
        store.append_event(id, &name, &payload).unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        store
            .unpark_to_model(
                id,
                "role",
                Some("choose a model"),
                |report| {
                    assert_eq!(report.reason, ParkReason::JobFailed);
                    Ok((JobKind::Build, "model-a".into()))
                },
                || Ok(()),
            )
            .unwrap();
        let rows = operation.taken().event_rows;
        assert!(rows < 260, "loaded {rows} event rows");
        assert_eq!(
            store.model_pin(id, JobKind::Build).unwrap().unwrap().model,
            "model-a"
        );
    }
}
