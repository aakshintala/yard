//! Holding a ticket: a date, a sighting or an issue keeps it from starting.
//!
//! Holds: `hold`, `clear_hold`, `note_hold_cleared`, `holds`, `is_held`, the
//! writes they share with a caller's transaction, and the record of a merge
//! or start that passed a red main's or release run's hold.
//!
//! Edit it for: putting, ending or reading a ticket's holds, and recording
//! a hold passed.

use rusqlite::{OptionalExtension, ToSql, params};

use super::super::{EventRow, Store, StoreError};
#[cfg(any(test, feature = "test-support"))]
use super::HOLD_MAIN;
use super::{HELD, Hold, TICKET_FIXES_MAIN, UNKNOWN_FILER, bad_why};
use crate::values::ids::{IssueNumber, TicketId, Timestamp};

/// The event a hold cleared with a `--why` is recorded as: its holds and the
/// reason.
pub const HOLD_CLEARED: &str = "ticket.hold_cleared";

/// A hold as its row's key and date: kind, issue (0 unless an issue hold)
/// and `until`.
fn hold_row(hold: &Hold) -> (&'static str, i64, Option<i64>) {
    match hold {
        Hold::Date { until } => ("date", 0, Some(until.0)),
        Hold::Sighting => ("sighting", 0, None),
        Hold::Issue { issue } => ("issue", issue.0, None),
    }
}

impl Store {
    /// Whether the ticket has a hold that has not ended.
    pub fn is_held(&self, id: TicketId) -> Result<bool, StoreError> {
        self.is_held_at(id, self.now())
    }

    /// [`Store::is_held`] with the clock already read as `now`.
    pub(in crate::store) fn is_held_at(
        &self,
        id: TicketId,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM tickets WHERE id = :id AND {HELD})"),
            rusqlite::named_params! {":id": id.0, ":now": now.0},
            |row| row.get(0),
        )?)
    }

    /// Put a hold on an open ticket. A parked or already held ticket may
    /// retain its claim, but must have no unfinished job. The check, hold and
    /// park release share a transaction so a claim cannot land between them.
    pub fn hold(&self, id: TicketId, hold: &Hold) -> Result<(), StoreError> {
        let tx = self.join()?;
        self.put_hold(id, hold)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// [`Store::hold`] with the reason it is set for (`yard ticket hold --why`):
    /// one line of at most 200 bytes, as a merge hold's is. A hold set again
    /// takes the reason it is set with, so no `why` clears it.
    pub fn hold_why(&self, id: TicketId, hold: &Hold, why: Option<&str>) -> Result<(), StoreError> {
        Self::check_why(id, why)?;
        let tx = self.join()?;
        self.put_hold_why(id, hold, why)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// Refuse a `--why` that is not one line of at most 200 bytes. Callers
    /// check it before any other write or read, so a refusal writes nothing.
    pub fn check_why(id: TicketId, why: Option<&str>) -> Result<(), StoreError> {
        match why.and_then(bad_why) {
            Some(reason) => Err(StoreError::Refused { ticket: id, reason }),
            None => Ok(()),
        }
    }

    /// [`Store::put_hold`] and the reason it is set for, for a caller's
    /// transaction. `why` must have passed [`Store::check_why`].
    pub(in crate::store) fn put_hold_why(
        &self,
        id: TicketId,
        hold: &Hold,
        why: Option<&str>,
    ) -> Result<(), StoreError> {
        let why = why.map(str::trim).filter(|why| !why.is_empty());
        self.put_hold(id, hold)?;
        let (kind, issue, _) = hold_row(hold);
        self.conn.execute(
            "UPDATE holds SET why = ?4 WHERE ticket_id = ?1 AND kind = ?2 AND issue = ?3",
            params![id.0, kind, issue, why],
        )?;
        Ok(())
    }

    /// The writes of [`Store::hold`], for a caller's transaction. A hold set
    /// again starts over: its `set_at` is now and no runs were asked for.
    pub(in crate::store) fn put_hold(&self, id: TicketId, hold: &Hold) -> Result<(), StoreError> {
        self.open_ticket(id)?;
        let live = self
            .conn
            .query_row(
                "SELECT holder, expires_at FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                params![id.0, self.now().0],
                |row| Ok((row.get(0)?, Timestamp(row.get(1)?))),
            )
            .optional()?;
        let parked = self.parked(id)?;
        let held = self.is_held(id)?;
        let running = !self.unfinished_jobs(id)?.is_empty();
        if let Some((holder, expires_at)) = live
            && (!(parked || held) || running)
        {
            return Err(StoreError::AlreadyClaimed {
                ticket: id,
                holder,
                expires_at,
            });
        }
        if running {
            return Err(StoreError::Refused {
                ticket: id,
                reason: format!("{id} has a job running: hold it once it stops"),
            });
        }
        self.note_ticket_action(id, "hold set")?;
        self.insert_hold(id, hold)?;
        if parked {
            self.append_event(
                id,
                crate::values::constants::UNPARKED,
                &serde_json::json!({"by": "yard ticket hold"}),
            )?;
        }
        Ok(())
    }

    /// The insert of [`Store::put_hold`], with no claim checked: for a caller
    /// that knows no job runs, as a parked ticket keeps its claim and runs
    /// none.
    pub(in crate::store) fn insert_hold(
        &self,
        id: TicketId,
        hold: &Hold,
    ) -> Result<(), StoreError> {
        let (kind, issue, until) = hold_row(hold);
        self.conn.execute(
            "INSERT INTO holds (ticket_id, kind, issue, until, set_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (ticket_id, kind, issue) DO UPDATE SET until = excluded.until,
                 set_at = excluded.set_at, runs_asked_at = NULL",
            params![id.0, kind, issue, until, self.now().0],
        )?;
        // A held ticket waits on no limit (worker.md section 6b).
        self.end_open_wait(id)?;
        Ok(())
    }

    /// Remove the ticket's hold of `hold`'s kind (for an issue hold, on that
    /// issue; a date hold's date is not compared), or every start hold with
    /// `None`, external ones included. Returns the start holds it removed,
    /// each as it was stored (a date hold's own date); a hold the ticket lacks
    /// is not returned and changes nothing.
    pub fn clear_hold(&self, id: TicketId, hold: Option<&Hold>) -> Result<Vec<Hold>, StoreError> {
        self.ticket(id)?;
        self.note_ticket_action(id, "hold cleared")?;
        match hold {
            None => {
                self.conn
                    .execute("DELETE FROM external_holds WHERE ticket_id = ?1", [id.0])?;
                self.delete_holds(
                    "DELETE FROM holds WHERE ticket_id = ?1 RETURNING kind, issue, until",
                    params![id.0],
                )
            }
            Some(hold) => {
                let (kind, issue, _) = hold_row(hold);
                self.delete_holds(
                    "DELETE FROM holds WHERE ticket_id = ?1 AND kind = ?2 AND issue = ?3
                     RETURNING kind, issue, until",
                    params![id.0, kind, issue],
                )
            }
        }
    }

    /// Run a `DELETE ... RETURNING kind, issue, until` on `holds` and read
    /// back the holds it removed.
    fn delete_holds(&self, sql: &str, params: &[&dyn ToSql]) -> Result<Vec<Hold>, StoreError> {
        let mut statement = self.conn.prepare(sql)?;
        let rows = statement.query_map(params, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        })?;
        let mut removed = Vec::new();
        for row in rows {
            let (kind, issue, until) = row?;
            removed.push(match kind.as_str() {
                "date" => Hold::Date {
                    until: Timestamp(until.unwrap_or_default()),
                },
                "sighting" => Hold::Sighting,
                _ => Hold::Issue {
                    issue: IssueNumber(issue),
                },
            });
        }
        Ok(removed)
    }

    /// Record the `--why` a hold was cleared with: the event `ticket.hold_cleared`,
    /// with the holds it removed (`holds`) and the reason. A cleared hold keeps
    /// no row, so the event is the only record. Nothing is written for a blank
    /// reason. The reason is checked before any write, as [`Store::hold_why`] does.
    pub fn note_hold_cleared(
        &self,
        id: TicketId,
        holds: &[String],
        why: Option<&str>,
    ) -> Result<(), StoreError> {
        Self::check_why(id, why)?;
        let Some(why) = why.map(str::trim).filter(|why| !why.is_empty()) else {
            return Ok(());
        };
        let tx = self.join()?;
        self.append_event(
            id,
            HOLD_CLEARED,
            &serde_json::json!({"holds": holds, "why": why}),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// Reasons for the active start holds, in the same order as `holds`.
    pub fn hold_reasons(&self, id: TicketId) -> Result<Vec<Option<String>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT why FROM holds WHERE ticket_id = ?1 AND (until IS NULL OR until > ?2)
             ORDER BY CASE kind WHEN 'date' THEN 0 WHEN 'sighting' THEN 1 ELSE 2 END, issue",
        )?;
        let rows = statement.query_map(params![id.0, self.now().0], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The ticket's holds that have not ended: a date hold whose date the
    /// clock has reached has ended by itself. Date first, then sighting, then
    /// issues by number.
    pub fn holds(&self, id: TicketId) -> Result<Vec<Hold>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT kind, issue, until FROM holds
             WHERE ticket_id = ?1 AND (until IS NULL OR until > ?2)
             ORDER BY CASE kind WHEN 'date' THEN 0 WHEN 'sighting' THEN 1 ELSE 2 END, issue",
        )?;
        let holds = statement
            .query_map(params![id.0, self.now().0], |row| {
                let kind: String = row.get(0)?;
                Ok(match kind.as_str() {
                    "date" => Hold::Date {
                        until: Timestamp(row.get(2)?),
                    },
                    "sighting" => Hold::Sighting,
                    _ => Hold::Issue {
                        issue: IssueNumber(row.get(1)?),
                    },
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(holds)
    }

    /// Record that `id`, marked as the fix for its repo's red main, merges
    /// in spite of the red main: append `main.hold_passed` {`ticket`,
    /// `step`, `cause`, `by`, `why`}, which Activity shows with who marked
    /// it and why (`docs/design/order.md`, section 4); no post. `step` is
    /// `merge`; a red main holds no start since t-147.
    ///
    /// The mark is read and the record written in one transaction, so a
    /// ticket whose mark was cleared a moment ago is not passed. Returns
    /// `None`, and writes nothing, when the ticket is not marked or is
    /// closed, or, for a merge, when another open ticket of its repo was
    /// marked earlier: nothing else merges before that one (section 4).
    /// A merge is recorded once per mark: asking again returns the record.
    /// The caller records before it acts, so a failed write holds the act.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_hold_passed(
        &self,
        id: TicketId,
        step: &str,
    ) -> Result<Option<EventRow>, StoreError> {
        self.record_hold_passed_for(id, step, HOLD_MAIN)
    }

    /// [`Store::record_hold_passed`] for the hold `cause` names: [`HOLD_MAIN`]
    /// for a red main, [`HOLD_RELEASE`] for a red release run (order.md,
    /// Amendment 2026-12-09). The record carries the cause, and Activity
    /// says which hold the merge went through.
    pub fn record_hold_passed_for(
        &self,
        id: TicketId,
        step: &str,
        cause: &str,
    ) -> Result<Option<EventRow>, StoreError> {
        let tx = self.join()?;
        let ticket = self.ticket(id)?;
        if !ticket.fixes_main || ticket.fixes_main_at.is_none() {
            return Ok(None);
        }
        if step == "merge" && self.marked_earlier(&ticket)? {
            return Ok(None);
        }
        // Only the pass records after the most recent mark can apply.
        let after = self
            .newest_named(id, &[TICKET_FIXES_MAIN], i64::MAX)?
            .last()
            .map_or(i64::MIN, |event| event.seq);
        let since = self.events_named_between(id, &["main.hold_passed"], after, i64::MAX)?;
        if step == "merge"
            && let Some(done) = since
                .iter()
                .rev()
                .find(|event| event.payload["step"] == "merge")
        {
            return Ok(Some(done.clone()));
        }
        // The event `main.hold_passed` {`ticket`, `step` (`merge`; a record from before t-147
        // may say `start`), `cause` (`main` or `release`; absent on a record from before
        // t-492), `by` and `why` (the mark's, from t-697)}: a ticket marked `fixes_main`
        // merged while its repo's main was red, or its release run was (order.md, "A red
        // release run holds merges"). Activity shows it with who marked the ticket and why
        // (console-api.md, What `yardd` posts); no post. Written before the merge it records:
        // a write that fails holds the merge, which a later pass tries again, and a mark
        // cleared a moment before passes nothing. A merge is recorded once per mark. A merge
        // passes only while no other open ticket of the repo was marked earlier. Not a
        // conductor event.
        let by = ticket.fixes_main_by.as_deref().unwrap_or(UNKNOWN_FILER);
        let why = ticket.fixes_main_why.as_deref().unwrap_or("");
        let row = self.append_event(
            id,
            "main.hold_passed",
            &serde_json::json!({
                "ticket": id, "step": step, "cause": cause, "by": by, "why": why,
            }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(row))
    }
}
