//! What an activation's brief reads from the store beyond posts, lessons
//! and commitments (`docs/design/roles.md`, sections 3 and 6): earlier
//! activations, tickets joined by a blocker edge and decision times. The
//! factory's state is in `factory`.
//!
//! Holds: The facts the brief's parts are read from.
//!
//! Edit it for: A fact a brief part needs (`docs/design/roles.md`, sections 3
//! and 6).

use std::collections::BTreeMap;

use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// An ended activation on the same subject or ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EarlierActivation {
    pub(crate) id: i64,
    pub(crate) subject: String,
    /// The ticket the activation was about, if any.
    pub(crate) ticket: Option<TicketId>,
    pub(crate) end_reason: String,
    pub(crate) ended_at: Timestamp,
    pub(crate) final_text: String,
    /// For the newest, when it was a resume that failed: the activation it
    /// resumed and that one's final text, which the failed resume's own
    /// does not stand for.
    pub(crate) resumed_text: Option<(i64, String)>,
}

impl Store {
    /// The ended activations of `role` on `subject` (`<kind>:<id>`) or, when
    /// `ticket` is given, on `ticket` whatever their subject (the session
    /// `Store::session_before` follows), newest first; a topic and its root
    /// post being one subject, as `Store::session_before` has it; with no subject, the
    /// role's newest. The newest carries its final text, read
    /// from its log (the brief shows only that one's); the others, and one
    /// whose log cannot be read, carry none.
    pub(crate) fn earlier_activations(
        &self,
        role: &str,
        subject: Option<&str>,
        ticket: Option<TicketId>,
    ) -> Result<Vec<EarlierActivation>, StoreError> {
        let (kind, id) = match subject {
            Some(subject) => match subject.split_once(':') {
                Some((kind, id)) => (Some(kind), Some(id)),
                None => (Some(subject), None),
            },
            None => (None, None),
        };
        let by_ticket = kind.is_some() && ticket.is_some();
        let mut statement = self.conn.prepare(
            "SELECT id, subject_kind, subject_id, end_reason, ended_at, log, resumed, resumes, ticket
             FROM activations
             WHERE role = ?1 AND state = 'ended'
               AND (?2 IS NULL
                    OR (subject_id IS ?3
                        AND (subject_kind = ?2
                             OR (subject_kind IN ('post', 'topic')
                                 AND ?2 IN ('post', 'topic'))))
                    OR (?4 AND ticket = ?5))
             ORDER BY ended_at DESC, id DESC",
        )?;
        let rows = statement.query_map(
            rusqlite::params![role, kind, id, by_ticket, ticket.map(|ticket| ticket.0)],
            |row| {
                let kind: String = row.get(1)?;
                let id: Option<String> = row.get(2)?;
                let end_reason: String = row.get(3)?;
                let resumed: bool = row.get(6)?;
                let resumes: Option<i64> = row.get(7)?;
                Ok((
                    EarlierActivation {
                        id: row.get(0)?,
                        subject: match id {
                            Some(id) => format!("{kind}:{id}"),
                            None => kind,
                        },
                        ticket: row.get::<_, Option<i64>>(8)?.map(TicketId),
                        ended_at: Timestamp(row.get(4)?),
                        final_text: String::new(),
                        resumed_text: None,
                        end_reason: end_reason.clone(),
                    },
                    row.get::<_, Option<String>>(5)?,
                    resumes.filter(|_| resumed && end_reason == "failed"),
                ))
            },
        )?;
        let mut earlier: Vec<EarlierActivation> = Vec::new();
        let mut logs: Vec<(i64, Option<String>)> = Vec::new();
        let mut failed_resume = None;
        for row in rows {
            let (mut activation, log, resumes) = row?;
            if earlier.is_empty() {
                failed_resume = resumes;
                if let Some(log) = &log {
                    activation.final_text = std::fs::read_to_string(log).unwrap_or_default();
                }
            }
            logs.push((activation.id, log));
            earlier.push(activation);
        }
        // A resume that failed leaves nothing of the session's work in its
        // own text: the final text of the activation it resumed stands in.
        if let (Some(from), Some(first)) = (failed_resume, earlier.first_mut()) {
            let log = logs
                .iter()
                .find(|(id, _)| *id == from)
                .and_then(|(_, log)| log.as_ref());
            if let Some(log) = log {
                first.resumed_text = Some((from, std::fs::read_to_string(log).unwrap_or_default()));
            }
        }
        Ok(earlier)
    }

    /// The ticket of the event `seq`, if there is one.
    pub(crate) fn event_ticket(&self, seq: i64) -> Result<Option<i64>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT ticket_id FROM events WHERE seq = ?1",
                [seq],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The tickets joined to `ticket` by a blocker edge in either
    /// direction, by id.
    pub(crate) fn joined_tickets(&self, ticket: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT blocked_by FROM deps WHERE ticket_id = ?1
             UNION SELECT ticket_id FROM deps WHERE blocked_by = ?1 ORDER BY 1",
        )?;
        let rows = statement.query_map([ticket.0], |row| Ok(TicketId(row.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When each of `ticket`'s decisions was recorded, by number, with its
    /// row id: the order of writing across every ticket.
    pub(crate) fn decision_times(
        &self,
        ticket: TicketId,
    ) -> Result<BTreeMap<i64, (Timestamp, i64)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT n, at, id FROM decisions WHERE ticket_id = ?1")?;
        let rows = statement.query_map([ticket.0], |row| {
            Ok((row.get(0)?, (Timestamp(row.get(1)?), row.get(2)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The step the position fold places `ticket` at, with the kind of its
    /// unfinished job if it has one.
    pub(crate) fn step_words(&self, ticket: TicketId) -> Result<String, StoreError> {
        use crate::values::position::Position;
        use crate::values::position::Shape;
        use crate::values::position::place;
        use crate::values::step::Step;
        use rusqlite::OptionalExtension;
        // An unreadable event is logged, counted and skipped, as a park
        // after failed passes does: the line is a summary, not the
        // conductor's decision.
        let facts = crate::store::event_read::lenient_facts(self, ticket)?;
        let shape = Shape::from(&self.ticket(ticket)?);
        let step = match place(shape, &facts, None).position {
            Position::Run(step) | Position::Wait { step, .. } => step,
            Position::Park(report) => report.step,
            Position::Finished => Step::AfterMerge,
        };
        let job: Option<String> = self
            .conn
            .query_row(
                "SELECT jobs.kind FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE runs.ticket_id = ?1 AND jobs.state IS NULL ORDER BY jobs.id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        let step = match job {
            Some(job) => format!("step {step}, {job} job running"),
            None => format!("step {step}"),
        };
        Ok(step)
    }

    /// What a running ticket is doing and where: its step as the position
    /// fold places it, with the kind of its unfinished job if it has one;
    /// and the host in its claim holder's name, else the host of its latest
    /// run.
    pub(super) fn current_step(
        &self,
        ticket: TicketId,
        holder: &str,
    ) -> Result<(String, String), StoreError> {
        use rusqlite::OptionalExtension;
        let step = self.step_words(ticket)?;
        // The claim holder is where the ticket is now: a run row of an
        // earlier host is stale until the new run's row is created.
        let host = match holder.strip_prefix("run@") {
            Some(host) => host.to_string(),
            None => self
                .conn
                .query_row(
                    "SELECT host FROM runs WHERE ticket_id = ?1 ORDER BY id DESC LIMIT 1",
                    [ticket.0],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or_else(|| holder.to_string()),
        };
        Ok((step, host))
    }
}

#[cfg(test)]
mod tests {
    use crate::store::testing::{count_operation, store, ticket};
    use serde_json::json;

    #[test]
    fn step_summary_does_not_read_a_long_ticket_history() {
        let (mut store, _) = store();
        let id = ticket(&store, "building", &[]).id;
        store
            .append_event(
                id,
                "claim.done",
                &json!({"holder": "run@box", "worktree": {"path": "w", "branch": "yard/t-1"}}),
            )
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "note", &json!({})).unwrap();
        }
        let operation = count_operation(&mut store);
        assert_eq!(store.step_words(id).unwrap(), "step questions");
        assert_eq!(operation.taken().event_rows, 1);
    }
}
