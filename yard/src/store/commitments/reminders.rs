//! Timed reminders (`at:`, `in:`, `every:`): the wait for the ten-minute
//! sweep, the frozen batch one run takes, and what returns when it ends
//! (`docs/design/roles.md`, section 2a). Kept apart from alert batches.
//!
//! Holds: `reminder_batches`, the waiting mark on a commitment, `--on-time`.
//!
//! Edit it for: when a fired timed reminder starts a run, or runs again.

use rusqlite::params;

use super::{
    Commitment, CommitmentState, Repeating, TEXT_MAX_BYTES, TRIGGER_FORMS, Trigger, resolve_in,
    text_of,
};
use crate::store::{EndReason, Store, StoreError, Subject, SubjectKind, Wake};
use crate::values::ids::{TicketId, Timestamp};

/// The refusal of `--on-time` on a repeating `every:` trigger.
const ON_TIME_EVERY: &str = "--on-time works with at: or in: only; a repeating reminder waits \
                             for the next sweep";

/// The refusal of `--on-time` on a trigger that waits for an event.
const ON_TIME_EVENT: &str = "--on-time works with at: or in: only; an event reminder waits for \
                             the shared sweep, or with it off starts when the event happens";

/// Refuse `--on-time` unless `trigger` is an `at:` or `in:` one. One that is
/// no trigger at all passes, for the add to refuse in its own words.
pub(super) fn check_on_time(trigger: &str, now: Timestamp) -> Result<(), StoreError> {
    let why = match Repeating::parse(trigger) {
        Ok(Repeating::Every(_)) => ON_TIME_EVERY,
        Ok(Repeating::Wake(_)) => ON_TIME_EVENT,
        Err(_) => match resolve_in(trigger, now).and_then(|written| Trigger::parse(&written)) {
            Ok(Trigger::At(_)) | Err(_) => return Ok(()),
            Ok(_) => ON_TIME_EVENT,
        },
    };
    Err(StoreError::OnTime(why.to_string()))
}

/// The refusal of `--ticket` on a trigger that waits for an event.
const TICKET_EVENT: &str = "--ticket is for a timed reminder (at:, in: or every:); an event \
                            reminder's trigger names what it waits for";

/// The refusal of `--no-event` on anything but a one-time timed reminder.
const NO_EVENT_ELSEWHERE: &str = "--no-event is for a one-time timed reminder (at: or in:) only";

/// The refusal of an `at:` or `in:` add that says nothing it waits for: it
/// lists the events that can be waited on instead.
fn say_what_for() -> StoreError {
    let events = TRIGGER_FORMS
        .split_once(", at:")
        .map_or(TRIGGER_FORMS, |(events, _)| events);
    StoreError::NoEvent(format!(
        "at: and in: need --no-event \"<what you are waiting for>\". Wait on an event instead \
         when one covers it: {events}"
    ))
}

/// Refuse a one-shot `at:` or `in:` add without `--no-event`, and
/// `--no-event` on a repeating or event trigger. A trigger that is none of
/// these passes, for the add to refuse in its own words.
pub(super) fn check_no_event(
    trigger: &str,
    repeat: bool,
    no_event: Option<&str>,
) -> Result<(), StoreError> {
    let timed = !repeat && (trigger.starts_with("at:") || trigger.starts_with("in:"));
    match no_event.map(str::trim) {
        None | Some("") if timed => Err(say_what_for()),
        Some(text) if timed && text.len() > TEXT_MAX_BYTES => Err(StoreError::NoEvent(format!(
            "--no-event is {} bytes; at most {TEXT_MAX_BYTES} are allowed",
            text.len()
        ))),
        Some(_) if !timed && (repeat || Trigger::parse(trigger).is_ok()) => {
            Err(StoreError::NoEvent(NO_EVENT_ELSEWHERE.to_string()))
        }
        _ => Ok(()),
    }
}

impl Store {
    /// Run `add` of a commitment and keep `no_event` with it: what a timed
    /// reminder waits for that no event tells.
    pub(crate) fn add_commitment_standing_in(
        &self,
        no_event: &str,
        add: impl FnOnce() -> Result<Commitment, StoreError>,
    ) -> Result<Commitment, StoreError> {
        self.joined(|| {
            let commitment = add()?;
            self.conn.execute(
                "UPDATE commitments SET no_event = ?2 WHERE id = ?1",
                params![commitment.id, no_event.trim()],
            )?;
            Ok(commitment)
        })
    }

    /// Run `add` of a commitment and mark it as needing the normal model.
    pub(crate) fn add_commitment_on_normal_model(
        &self,
        add: impl FnOnce() -> Result<Commitment, StoreError>,
    ) -> Result<Commitment, StoreError> {
        self.joined(|| {
            let id = add()?.id;
            self.mark_commitment(id, true)
        })
    }

    /// Run `add` of a commitment on `trigger` and record `ticket` as the one
    /// it is about, in place of the adding run's (`--ticket`, D-1477-1).
    /// Refused, storing nothing, for a trigger that is not timed or a ticket
    /// that does not exist. A closed one is taken.
    pub(crate) fn add_commitment_about(
        &self,
        ticket: TicketId,
        trigger: &str,
        add: impl FnOnce() -> Result<Commitment, StoreError>,
    ) -> Result<Commitment, StoreError> {
        if !["at:", "in:", "every:"]
            .iter()
            .any(|timed| trigger.starts_with(timed))
        {
            return Err(StoreError::ReminderTicket(TICKET_EVENT.to_string()));
        }
        self.joined(|| {
            self.ticket(ticket)?;
            let id = add()?.id;
            self.conn.execute(
                "UPDATE commitments SET about_ticket = ?2 WHERE id = ?1",
                params![id, ticket.0],
            )?;
            self.commitment(id)
        })
    }

    /// The ticket the run of `role` now adding a reminder is about: its
    /// activation's, or the one of the single reminder it runs on. A sweep's
    /// run is about no one ticket.
    pub(super) fn adding_run_ticket(&self, role: &str) -> Result<Option<TicketId>, StoreError> {
        let Some(id) = self.activation_of(role) else {
            return Ok(None);
        };
        let activation = self.activation(id)?;
        if activation.ticket.is_some() {
            return Ok(activation.ticket);
        }
        match activation
            .subject
            .strip_prefix("due:")
            .and_then(|id| id.parse().ok())
        {
            Some(commitment) => Ok(self.commitment(commitment)?.about_ticket),
            None => Ok(None),
        }
    }

    /// Leave a fired reminder for the role's next sweep. False, writing
    /// nothing, for one added with `--on-time`, whose fire starts its run at
    /// once. An event reminder waits only with the shared sweep on, and never
    /// when the owner's own act fired it. A fire already waiting keeps its
    /// place, so a later `every:` fire does not move it past a boundary it was
    /// due at. `match_post` is the `due` post of a repeating trigger's match,
    /// which waits as itself.
    pub(super) fn wait_for_sweep(
        &self,
        id: i64,
        match_post: Option<i64>,
        at: Timestamp,
    ) -> Result<bool, StoreError> {
        let events = self.routing.sweep.minutes > 0 && !self.owner_wake.get();
        if let Some(post) = match_post {
            if events {
                self.wait_fire(post, at)?;
            }
            return Ok(events);
        }
        Ok(self.conn.execute(
            "UPDATE commitments SET waiting_since = COALESCE(waiting_since, ?2)
             WHERE id = ?1 AND (fire_at IS NOT NULL OR ?3) AND on_time = 0",
            params![id, at.0, events],
        )? > 0)
    }

    /// Run the latest fixed clock boundary, as the alert sweep does: the
    /// reminders waiting since it or before go to one batch and one run per
    /// role, the longest waiting first. A boundary with a batch takes no more
    /// members.
    pub(crate) fn sweep_reminders(&self) -> Result<(), StoreError> {
        let boundary = self.now().0.div_euclid(600_000) * 600_000;
        self.joined(|| {
            let mut statement = self.conn.prepare(
                "SELECT c.role, c.id FROM commitments c
                 WHERE c.waiting_since <= ?1 AND c.state IN (?2, ?3)
                 AND NOT EXISTS (SELECT 1 FROM reminder_batch_members m
                   JOIN reminder_batches b ON b.id = m.batch
                   WHERE m.commitment = c.id AND b.ended_at IS NULL)
                 AND NOT EXISTS (SELECT 1 FROM role_batch_members m
                   JOIN role_batches b ON b.id = m.batch
                   WHERE m.kind = 'reminder' AND m.item = c.id AND b.ended_at IS NULL)
                 ORDER BY c.role, c.waiting_since, c.id",
            )?;
            let waiting = statement
                .query_map(
                    params![
                        boundary,
                        text_of(CommitmentState::Open)?,
                        text_of(CommitmentState::Fired)?
                    ],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            let mut roles = std::collections::BTreeMap::<String, Vec<i64>>::new();
            for (role, id) in waiting {
                roles.entry(role).or_default().push(id);
            }
            for (role, members) in roles {
                if self.activating(&role).is_none() {
                    continue;
                }
                if self.conn.execute(
                    "INSERT OR IGNORE INTO reminder_batches (role, sweep_at) VALUES (?1, ?2)",
                    params![role, boundary],
                )? == 0
                {
                    continue;
                }
                let batch = self.conn.last_insert_rowid();
                for id in members {
                    self.conn.execute(
                        "INSERT INTO reminder_batch_members (batch, commitment, waiting_since)
                         SELECT ?1, id, waiting_since FROM commitments WHERE id = ?2",
                        params![batch, id],
                    )?;
                    self.conn.execute(
                        "UPDATE commitments SET waiting_since = NULL WHERE id = ?1",
                        [id],
                    )?;
                }
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(batch),
                    wake: Some(Wake::Reminders),
                };
                self.queue_activation(&role, subject, None, false, super::YARDD)?;
            }
            Ok(())
        })
    }

    /// The members of reminder batch `batch` that are still open or fired:
    /// what its run is about.
    pub(crate) fn current_reminders(&self, batch: i64) -> Result<Vec<Commitment>, StoreError> {
        let mut current = Vec::new();
        for id in self.reminder_members(batch)? {
            let commitment = self.commitment(id)?;
            if matches!(
                commitment.state,
                CommitmentState::Open | CommitmentState::Fired
            ) {
                current.push(commitment);
            }
        }
        Ok(current)
    }

    /// Take `reminders` out of `batch`, whose run has not started and has no
    /// room for them: they wait for the next sweep with the wait they came
    /// with, so ahead of all that began waiting later however long this batch
    /// was queued, and this run is not counted as theirs.
    pub(crate) fn leave_to_next_sweep(
        &self,
        batch: i64,
        reminders: &[i64],
    ) -> Result<(), StoreError> {
        self.joined(|| {
            for id in reminders {
                self.conn.execute(
                    "UPDATE commitments SET waiting_since =
                         (SELECT waiting_since FROM reminder_batch_members
                          WHERE batch = ?2 AND commitment = ?1)
                     WHERE id = ?1",
                    params![id, batch],
                )?;
                self.conn.execute(
                    "DELETE FROM reminder_batch_members WHERE batch = ?2 AND commitment = ?1",
                    params![id, batch],
                )?;
            }
            Ok(())
        })
    }

    /// In the order the sweep took them.
    fn reminder_members(&self, batch: i64) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT commitment FROM reminder_batch_members WHERE batch = ?1 ORDER BY rowid",
        )?;
        Ok(statement
            .query_map([batch], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Whether a run on `subject` is one of timed reminders: a sweep's batch,
    /// or one timed reminder's own (`--on-time`). Such a run is never resumed
    /// or restarted: what it leaves returns to a sweep.
    pub(in crate::store) fn is_reminder_run(&self, subject: Subject) -> Result<bool, StoreError> {
        Ok(match (subject.kind, subject.wake, subject.id) {
            (SubjectKind::Due, Some(Wake::Reminders | Wake::Sweep), _) => true,
            (SubjectKind::Due, None, Some(id)) => self.commitment(id)?.fire_at.is_some(),
            _ => false,
        })
    }

    /// A reminder run on `subject` ended, or was dropped before it started.
    pub(in crate::store) fn end_reminder_run(
        &self,
        subject: Subject,
        reason: EndReason,
    ) -> Result<(), StoreError> {
        let Some(id) = subject.id else {
            return Ok(());
        };
        let clean = matches!(
            reason,
            EndReason::Settled | EndReason::Waiting | EndReason::Unsettled
        );
        let members = match subject.wake {
            Some(Wake::Sweep) => return self.end_role_batch(id, clean),
            Some(Wake::Reminders) => {
                self.end_reminder_batch(id)?;
                self.reminder_members(id)?
            }
            _ => vec![id],
        };
        for member in members {
            self.return_reminder(member, clean)?;
        }
        Ok(())
    }

    pub(in crate::store) fn end_reminder_batch(&self, batch: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE reminder_batches SET ended_at = COALESCE(ended_at, ?2) WHERE id = ?1",
            params![batch, self.now().0],
        )?;
        Ok(())
    }

    /// D-1468-1: a run that did not end cleanly returns what it left to the
    /// next sweep. After a clean one an `every:` fire is delivered, and an
    /// `at:` or `in:` one still open returns once. An `every:` fire that came
    /// during the run is already waiting and keeps its place.
    pub(in crate::store) fn return_reminder(&self, id: i64, clean: bool) -> Result<(), StoreError> {
        let commitment = self.commitment(id)?;
        let returns = match (commitment.repeat, commitment.state) {
            (true, CommitmentState::Open) => !clean,
            (false, CommitmentState::Fired) if clean => {
                let clean_runs: i64 = self.conn.query_row(
                    "UPDATE commitments SET clean_runs = clean_runs + 1 WHERE id = ?1
                     RETURNING clean_runs",
                    [id],
                    |row| row.get(0),
                )?;
                clean_runs < 2
            }
            (false, CommitmentState::Fired) => true,
            _ => false,
        };
        if returns {
            self.conn.execute(
                "UPDATE commitments SET waiting_since = COALESCE(waiting_since, ?2)
                 WHERE id = ?1",
                params![id, self.now().0],
            )?;
        }
        Ok(())
    }
}
