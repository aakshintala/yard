//! Which members of the shared sweep are patient: ones that do not make a
//! boundary launch by themselves until `sweep_patient_minutes` (roles.md
//! section 3, "The shared sweep"). Edited for what is patient and how one
//! that may not take a part of its own goes back to waiting.

use rusqlite::{OptionalExtension, params};

use super::SweepItem;
use crate::store::{Store, StoreError};
use crate::values::ids::{Priority, TicketId};

/// The alert keys that are patient. Any other, a new one too, is prompt.
const PATIENT_ALERTS: [&str; 2] = ["yardd:cpu", "yardd:memory"];

impl Store {
    /// How long patient members wait on their own, in ms; 0 when none is
    /// patient, as with a wait shorter than the time between boundaries.
    fn patient_wait_ms(&self) -> i64 {
        let sweep = &self.routing.sweep;
        if sweep.patient_minutes < sweep.minutes {
            return 0;
        }
        i64::try_from(sweep.patient_minutes).unwrap_or(i64::MAX / 60_000) * 60_000
    }

    /// Whether the boundary `boundary` queues a part for `items`, all of one
    /// role, as kind, item and since when: one is prompt, or one has waited
    /// its time.
    pub(super) fn boundary_launches(
        &self,
        items: &[(String, i64, i64)],
        boundary: i64,
    ) -> Result<bool, StoreError> {
        let wait = self.patient_wait_ms();
        for (kind, item, since) in items {
            if wait == 0 || boundary - since >= wait || !self.is_patient(kind, *item)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_patient(&self, kind: &str, item: i64) -> Result<bool, StoreError> {
        match kind {
            "reminder" => {
                let one = self.commitment(item)?;
                // Timed ones alone have a fire time.
                if one.fire_at.is_none() || self.returned(kind, item, one.repeat)? {
                    return Ok(false);
                }
                for ticket in [one.ticket, one.about_ticket].into_iter().flatten() {
                    if self.presses(ticket)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            "alert" => {
                let keys = self
                    .conn
                    .prepare(
                        "SELECT key FROM role_alerts WHERE post = ?1
                         UNION SELECT key FROM alert_copies WHERE post = ?1
                         UNION SELECT key FROM conditions WHERE alert = ?1",
                    )?
                    .query_map([item], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(!keys.is_empty()
                    && keys
                        .iter()
                        .all(|key| PATIENT_ALERTS.contains(&key.as_str()))
                    && !self.returned(kind, item, false)?)
            }
            _ => Ok(false),
        }
    }

    fn presses(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.ticket(ticket)?.priority == Priority::Urgent || self.parked(ticket)?)
    }

    /// Whether an earlier run left the item, or an earlier part's handed it
    /// up. A repeating reminder's clean run delivered the fire it had.
    fn returned(&self, kind: &str, item: i64, repeat: bool) -> Result<bool, StoreError> {
        let clean: Option<Option<bool>> = self
            .conn
            .query_row(
                "SELECT b.clean FROM role_batch_members m JOIN role_batches b ON b.id = m.batch
                 WHERE m.kind = ?1 AND m.item = ?2 AND b.ended_at IS NOT NULL
                 ORDER BY b.id DESC LIMIT 1",
                params![kind, item],
                |row| row.get(0),
            )
            .optional()?;
        let clean = match clean {
            None if kind == "reminder" => {
                // An `--on-time` one waits only once its own run has left it.
                let on_time: bool = self.conn.query_row(
                    "SELECT on_time FROM commitments WHERE id = ?1",
                    [item],
                    |row| row.get(0),
                )?;
                if on_time {
                    return Ok(true);
                }
                // A reminder batch keeps no `clean`: its run's end says it.
                self.conn
                    .query_row(
                        "SELECT (SELECT a.end_reason IN ('settled', 'waiting', 'unsettled')
                                 FROM activations a
                                 WHERE a.subject_kind = 'due' AND a.subject_id = 'R-' || b.id
                                 ORDER BY a.id DESC LIMIT 1)
                         FROM reminder_batch_members m JOIN reminder_batches b ON b.id = m.batch
                         WHERE m.commitment = ?1 AND b.ended_at IS NOT NULL
                         ORDER BY b.id DESC LIMIT 1",
                        [item],
                        |row| row.get(0),
                    )
                    .optional()?
            }
            clean => clean,
        };
        Ok(clean.is_some_and(|clean| !repeat || clean != Some(true)))
    }

    /// When every one of `items` of part `batch`, whose run has not started,
    /// is a patient `--normal-model` reminder that has not waited its time,
    /// none may have a run on the role's model yet: they leave the part and go
    /// on waiting from when they began. Says whether they did.
    pub(crate) fn hold_marked(&self, batch: i64, items: &[SweepItem]) -> Result<bool, StoreError> {
        let wait = self.patient_wait_ms();
        if wait == 0 || items.is_empty() {
            return Ok(false);
        }
        let sweep_at = self.part_of(batch)?.1;
        for item in items {
            let SweepItem::Reminder(one) = item else {
                return Ok(false);
            };
            let since: i64 = self.conn.query_row(
                "SELECT waiting_since FROM role_batch_members
                 WHERE batch = ?1 AND kind = 'reminder' AND item = ?2",
                params![batch, one.id],
                |row| row.get(0),
            )?;
            if !one.normal_model
                || sweep_at - since >= wait
                || !self.is_patient("reminder", one.id)?
            {
                return Ok(false);
            }
        }
        self.joined(|| {
            for item in items {
                let id = item.key().1;
                self.conn.execute(
                    "UPDATE commitments SET waiting_since =
                         (SELECT waiting_since FROM role_batch_members
                          WHERE batch = ?2 AND kind = 'reminder' AND item = ?1)
                     WHERE id = ?1",
                    params![id, batch],
                )?;
                self.conn.execute(
                    "DELETE FROM role_batch_members
                     WHERE batch = ?2 AND kind = 'reminder' AND item = ?1",
                    params![id, batch],
                )?;
            }
            Ok(true)
        })
    }
}
