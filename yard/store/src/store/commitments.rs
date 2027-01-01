//! Commitments: "when <trigger> then <text>", owned by a role. `yardd`
//! fires an open commitment once, in the store call that writes what its
//! trigger names, by posting a `due` post from `yardd` to the role
//! (`docs/design/roles.md`, section 2a).
//!
//! Holds: Commitments (`C-<n>`): add, list, done, drop; firing in the store
//! call that appends the matching event or writes the matching post, on ticket
//! close, and on the dispatcher's tick for `at:`. The triggers on what
//! `yardd` itself knows (`live:`, job end, host free, deploy) are parsed
//! in `trigger.rs` and fired in `fact_triggers.rs`. `count:` commitments are
//! added in `count.rs`. Date and time utilities
//! live in `time.rs`.
//!
//! Commitment tests and their shared helpers live in `commitments/tests/`.
//!
//! Edit it for: `yard commitment` store operations (`docs/design/roles.md`).

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

mod ci_ended;
mod count;
mod main_green;
mod reminders;
mod run_ended;
mod shipped;
mod time;
mod trigger;

pub use ci_ended::CiEnd;
pub use shipped::{ReleaseTarget, ReleaseWait};
pub use time::{
    age_words, days_from_civil, format_at, format_stamp, parse_at, parse_day, parse_stamp,
    stamp_before,
};
pub(super) use time::{civil_from_days, file_stamp, parse_file_stamp};
use trigger::Repeating;
pub use trigger::{CommitmentState, Counts, Trigger};

use super::posts::check_sender;
use super::{
    EventRow, Post, PostKind, Store, StoreError, Subject, SubjectKind, Ticket, TicketState, Wake,
    parsed, text,
};
use crate::values::ids::{TicketId, Timestamp};
#[cfg(test)]
use crate::values::step::ParkReason;

/// The most bytes a commitment's text, or a `done` or `drop` text, may have.
pub const TEXT_MAX_BYTES: usize = 400;

/// The sender of every `due` post.
pub const YARDD: &str = "yardd";

/// The trigger forms a commitment may name, as the refusal of any other
/// lists them.
pub const TRIGGER_FORMS: &str = "ticket:<id>:closed, ticket:<id>:merged, \
     ticket:<id>:parked, ticket:<id>:parked:<reason>, post:<kind>, \
     post:<kind>:<ticket>, topic:<id>:closed, live:<ticket>, job:<id>:ended, \
     ticket:<id>:job_ended, ticket:<id>:ci_ended, main:<owner>/<name>:green:<sha>, \
     run:<owner>/<name>:<run id>:ended, \
     release:<ticket>, release:<ticket>:prerelease, release:<ticket>:nightly, \
     host:<name>:free, deploy:done, at:<YYYY-MM-DDTHH:MM>[Z], \
     at:<YYYY-MM-DD H:MM am|pm ZONE> (as yard prints it), \
     in:<n>m, in:<n>h, in:<n>d";

/// The trigger forms a repeating commitment may name (section 2a), as the
/// refusal of any other lists them.
pub const REPEAT_FORMS: &str = "ticket:*:new, ticket:*:closed, ticket:*:merged, \
     ticket:*:parked, ticket:*:parked:<reason>, post:<kind> (not post:due), every:<n>h, \
     every:<n>d";

/// The most repeating commitments a role may hold (section 2a).
pub const REPEAT_MAX: usize = 10;

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

/// `post:due` names a post no commitment matches.
pub(super) fn due_refused() -> StoreError {
    StoreError::Repeat(
        "post:due is refused: a due post matches no commitment, so a fire cannot fire another"
            .to_string(),
    )
}

/// `in:<n>m`, `in:<n>h` or `in:<n>d` as `at:` from `now`, rounded up to the
/// minute so the stored trigger and `fire_at` agree; `at:` without `Z`, a
/// time in the owner's zone, as `at:...Z`. Any other trigger is returned as
/// written.
pub(super) fn resolve_in(written: &str, now: Timestamp) -> Result<String, StoreError> {
    let Some(span) = written.strip_prefix("in:") else {
        let whole = match written
            .strip_prefix("at:")
            .and_then(super::local_time::whole_minute)
        {
            Some(minute) => format!("at:{minute}"),
            None => written.to_string(),
        };
        return match super::local_time::typed_at(&whole) {
            Some(typed) => typed,
            None => Ok(whole),
        };
    };
    let bad = || StoreError::BadTrigger(written.to_string());
    let unit = match span.chars().last() {
        Some('m') => MINUTE_MS,
        Some('h') => 60 * MINUTE_MS,
        Some('d') => DAY_MS,
        _ => return Err(bad()),
    };
    let digits = &span[..span.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let at = digits
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(unit))
        .and_then(|span| now.0.checked_add(span))
        .and_then(|at| at.checked_add(MINUTE_MS - 1))
        .map(|at| at - at.rem_euclid(MINUTE_MS))
        .filter(|at| *at < MAX_AT)
        .ok_or_else(bad)?;
    Ok(format!("at:{}", format_at(Timestamp(at))))
}

/// The first instant of year 10000: `at:` has four year digits.
const MAX_AT: i64 = 253_402_300_800_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Commitment {
    /// Shown as `C-<id>`.
    pub id: i64,
    pub role: String,
    /// The trigger as written.
    pub trigger: String,
    pub ticket: Option<TicketId>,
    pub fire_at: Option<Timestamp>,
    pub text: String,
    pub state: CommitmentState,
    pub created_at: Timestamp,
    pub created_by: String,
    pub activation: Option<i64>,
    pub fired_at: Option<Timestamp>,
    pub fired_post: Option<i64>,
    pub closed_at: Option<Timestamp>,
    pub closed_by: Option<String>,
    pub closed_text: Option<String>,
    /// Added with `--repeat`: it fires on every match and stays open.
    pub repeat: bool,
    /// How many times it has fired.
    pub fires: i64,
    /// On a kept helper job (`yard job run --keep`): the subject its end
    /// starts the role on, written `<kind>:<id>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Added with `--even-if-closed`: its ticket's close fires it.
    pub even_if_closed: bool,
    /// The ticket a timed reminder is about, whose facts its run is given.
    /// Its close settles nothing.
    pub about_ticket: Option<TicketId>,
    /// Marked by its role: the run it wakes is on the role's `model`.
    pub normal_model: bool,
    /// The SELECT of a `count:` commitment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// The number its query last returned, and when it was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_read_at: Option<Timestamp>,
}

/// The closing text of a commitment its role closed `done` by reading a kept
/// helper job (`helper_read` in `activations/helpers.rs`).
pub const CLOSED_BY_READ: &str = "its role read it";

impl Commitment {
    /// `C-<id>`.
    pub fn name(&self) -> String {
        format!("C-{}", self.id)
    }

    /// Closed `done` because its role read the helper job: a `done` or a
    /// hand-up naming it changes nothing.
    pub fn closed_by_read(&self) -> bool {
        self.state == CommitmentState::Done && self.closed_text.as_deref() == Some(CLOSED_BY_READ)
    }
}

pub(super) const COLUMNS: &str = "id, role, trigger, ticket, fire_at, text, state, created_at, created_by, \
     activation, fired_at, fired_post, closed_at, closed_by, closed_text, repeat, fires, \
     subject_kind, subject_id, even_if_closed, about_ticket, normal_model, \
     count_query, count_last, count_read_at";

pub(super) fn row_commitment(row: &Row<'_>) -> rusqlite::Result<Commitment> {
    let time = |index| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(Commitment {
        id: row.get(0)?,
        role: row.get(1)?,
        trigger: row.get(2)?,
        ticket: row.get::<_, Option<i64>>(3)?.map(TicketId),
        fire_at: time(4)?,
        text: row.get(5)?,
        state: parsed(row, 6)?,
        created_at: Timestamp(row.get(7)?),
        created_by: row.get(8)?,
        activation: row.get(9)?,
        fired_at: time(10)?,
        fired_post: row.get(11)?,
        closed_at: time(12)?,
        closed_by: row.get(13)?,
        closed_text: row.get(14)?,
        repeat: row.get(15)?,
        fires: row.get(16)?,
        subject: match (
            row.get::<_, Option<String>>(17)?,
            row.get::<_, Option<String>>(18)?,
        ) {
            (Some(kind), Some(id)) => Some(format!("{kind}:{id}")),
            (kind, _) => kind,
        },
        even_if_closed: row.get(19)?,
        about_ticket: row.get::<_, Option<i64>>(20)?.map(TicketId),
        normal_model: row.get(21)?,
        query: row.get(22)?,
        count: row.get(23)?,
        count_read_at: time(24)?,
    })
}

/// A blank text, or one over [`TEXT_MAX_BYTES`], is refused.
fn check_text(text: &str) -> Result<(), StoreError> {
    if text.trim().is_empty() {
        return Err(StoreError::BlankCommitmentText);
    }
    if text.len() > TEXT_MAX_BYTES {
        return Err(StoreError::CommitmentTextTooLong(text.len()));
    }
    Ok(())
}

impl Store {
    /// Add an open commitment for `role`: when `trigger`, then `text`.
    /// `in:` is stored as `at:`, and `topic:<id>:closed` names the topic's
    /// root. Refused, writing nothing, on a bad role name, a trigger of
    /// another form, a blank text or one over [`TEXT_MAX_BYTES`], a missing
    /// or closed ticket, a post in no topic or a closed topic, a time not
    /// after now, what [`Store::check_fact_trigger`] refuses, and when
    /// `role` already has `cap` open commitments.
    pub fn add_commitment(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
    ) -> Result<Commitment, StoreError> {
        self.add_one_shot(role, trigger, text, cap, false, false)
    }

    /// [`Store::add_commitment`] for `--even-if-closed`: the close of its
    /// ticket fires it, whatever it waits for (section 2a).
    pub fn add_commitment_even_if_closed(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
    ) -> Result<Commitment, StoreError> {
        self.add_one_shot(role, trigger, text, cap, true, false)
    }

    /// [`Store::add_commitment`] for `--on-time`: its fire starts a run at
    /// once instead of waiting for the sweep. Refused for any trigger but
    /// `at:` and `in:` (D-1476-1).
    pub fn add_commitment_on_time(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
        even_if_closed: bool,
    ) -> Result<Commitment, StoreError> {
        self.add_one_shot(role, trigger, text, cap, even_if_closed, true)
    }

    /// Refuse `--on-time` with `--repeat`, or with any trigger but `at:` and
    /// `in:` (D-1476-1).
    pub fn check_on_time(&self, trigger: &str) -> Result<(), StoreError> {
        reminders::check_on_time(trigger, self.now())
    }

    /// Refuse a one-shot `at:` or `in:` add without `--no-event`, naming the
    /// events to wait on, and `--no-event` on any other trigger.
    pub fn check_no_event(
        &self,
        trigger: &str,
        repeat: bool,
        no_event: Option<&str>,
    ) -> Result<(), StoreError> {
        reminders::check_no_event(trigger, repeat, no_event)
    }

    fn add_one_shot(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
        even_if_closed: bool,
        on_time: bool,
    ) -> Result<Commitment, StoreError> {
        check_sender(role)?;
        let now = self.now();
        if on_time {
            self.check_on_time(trigger)?;
        }
        let mut written = resolve_in(trigger, now)?;
        let mut trigger = match Trigger::parse(&written) {
            // A due post matches no commitment: this one would never fire.
            Ok(Trigger::Post(PostKind::Due, _)) => return Err(due_refused()),
            Ok(trigger) => trigger,
            Err(_) if Repeating::parse(&written).is_ok() => {
                return Err(StoreError::Repeat(format!(
                    "\"{written}\" matches more than once: add it with --repeat"
                )));
            }
            Err(error) => return Err(error),
        };
        check_text(text)?;
        let tx = self.join()?;
        if let Some(why) = self.removed_role(role)? {
            return Err(StoreError::Board(why));
        }
        // A ticket is live and released after it closes: `live:` and
        // `release:` check their own.
        if let Some(id) = trigger.ticket()
            && !matches!(trigger, Trigger::Live(_) | Trigger::Released { .. })
        {
            let ticket = self.ticket(id)?;
            if ticket.state == TicketState::Closed {
                return Err(StoreError::Closed(ticket.id));
            }
        }
        self.check_fact_trigger(&trigger)?;
        match trigger {
            Trigger::TopicClosed(id) => {
                let root = self.topic(id)?;
                if !root.open {
                    return Err(StoreError::Settled(root.root.id));
                }
                // Only the owner, or idle close, closes a topic the owner
                // started: nothing a role does waits on a close the owner
                // may never press.
                if root.root.sender == super::posts::OWNER {
                    return Err(StoreError::Board(format!(
                        "topic:{}:closed is refused: the owner started topic {} and only the \
                         owner or idle close closes it",
                        root.root.id, root.root.id
                    )));
                }
                written = format!("topic:{}:closed", root.root.id);
                trigger = Trigger::TopicClosed(root.root.id);
            }
            Trigger::At(at) if at <= now => {
                return Err(StoreError::PastTime(super::shown_trigger(&written)));
            }
            _ => {}
        }
        let fire_at = match trigger {
            Trigger::At(at) => Some(at.0),
            _ => None,
        };
        self.check_cap(role, cap)?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO commitments
             (role, trigger, ticket, fire_at, text, state, created_at, created_by, activation,
              even_if_closed, on_time, about_ticket)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?1, ?8, ?9, ?10, ?11) RETURNING id",
            params![
                role,
                written,
                trigger.ticket().map(|ticket| ticket.0),
                fire_at,
                text,
                text_of(CommitmentState::Open)?,
                now.0,
                self.activation_of(role),
                even_if_closed,
                on_time,
                // Only a timed reminder is told facts.
                fire_at
                    .and(self.adding_run_ticket(role)?)
                    .map(|ticket| ticket.0)
            ],
            |row| row.get(0),
        )?;
        let commitment = self.commitment(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(commitment)
    }

    /// Add a repeating commitment for `role` (section 2a): it fires on every
    /// match of `trigger` and stays open until the role drops it. Refused,
    /// writing nothing, as [`Store::add_commitment`] refuses, and also, each
    /// error naming the limit: for a role with no `max_tokens_per_day`
    /// (`budget`), a trigger that is not a repeating form or is `post:due`,
    /// `every:` under one hour, and past [`REPEAT_MAX`] for the role.
    pub fn add_repeating_commitment(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
        budget: Option<u64>,
    ) -> Result<Commitment, StoreError> {
        check_sender(role)?;
        check_budget(role, budget)?;
        let fire_at = match Repeating::parse(trigger)? {
            Repeating::Every(every) => Some(self.now().0 + every),
            Repeating::Wake(_) => None,
        };
        check_text(text)?;
        let tx = self.join()?;
        if let Some(why) = self.removed_role(role)? {
            return Err(StoreError::Board(why));
        }
        self.check_repeat_room(role)?;
        self.check_cap(role, cap)?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO commitments
             (role, trigger, fire_at, text, state, created_at, created_by, repeat, activation,
              about_ticket)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?1, 1, ?7, ?8) RETURNING id",
            params![
                role,
                trigger,
                fire_at,
                text,
                text_of(CommitmentState::Open)?,
                self.now().0,
                self.activation_of(role),
                fire_at
                    .and(self.adding_run_ticket(role)?)
                    .map(|ticket| ticket.0)
            ],
            |row| row.get(0),
        )?;
        let commitment = self.commitment(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(commitment)
    }

    /// Refused when `role` already holds [`REPEAT_MAX`] repeating ones.
    fn check_repeat_room(&self, role: &str) -> Result<(), StoreError> {
        let held: Vec<String> = self
            .commitments(Some(role), &[CommitmentState::Open])?
            .iter()
            .filter(|commitment| commitment.repeat)
            .map(Commitment::name)
            .collect();
        if held.len() >= REPEAT_MAX {
            return Err(StoreError::Repeat(format!(
                "{role} holds {} repeating commitments, the most a role may hold ({REPEAT_MAX}): \
                 {}; drop one first",
                held.len(),
                held.join(", ")
            )));
        }
        Ok(())
    }

    /// Refused when `role` already has `cap` open commitments.
    fn check_cap(&self, role: &str, cap: u32) -> Result<(), StoreError> {
        let open: i64 = self.conn.query_row(
            "SELECT count(*) FROM commitments WHERE role = ?1 AND state = ?2",
            params![role, text_of(CommitmentState::Open)?],
            |row| row.get(0),
        )?;
        if open >= i64::from(cap) {
            return Err(StoreError::CommitmentCap {
                role: role.to_string(),
                cap,
            });
        }
        Ok(())
    }

    /// The tokens of the activations a commitment's fires started, by its
    /// id, by a fire's `due` post, which opens with the commitment's name, or
    /// by a sweep's batch, whose tokens its members share equally (a shared
    /// sweep's part: the members its run was launched with):
    /// the sum of their `tokens_in`, `cache_read`, `cache_write` and `tokens_out`.
    pub fn commitment_tokens(&self, commitment: &Commitment) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM((COALESCE(tokens_in, 0) + COALESCE(cache_read, 0)
                                 + COALESCE(cache_write, 0) + COALESCE(tokens_out, 0))
                 -- One share for each of its matches in a sweep's part.
                 * MAX(1, (SELECT count(*) FROM role_batch_members m
                           WHERE 'S-' || m.batch = subject_id AND m.launched = 1
                             AND ((m.kind = 'reminder' AND m.item = ?4)
                               OR (m.kind = 'fire'
                                   AND (SELECT body FROM posts WHERE id = m.item) LIKE ?3))))
                 / MAX(1, (SELECT count(*) FROM reminder_batch_members
                           WHERE 'R-' || batch = subject_id),
                          (SELECT count(*) FROM role_batch_members
                           WHERE 'S-' || batch = subject_id AND launched = 1))), 0)
             FROM activations
             WHERE role = ?1 AND subject_kind = 'due'
               AND (subject_id = ?2
                    OR subject_id IN (SELECT 'R-' || batch FROM reminder_batch_members
                                      WHERE commitment = ?4)
                    OR subject_id IN (SELECT 'S-' || m.batch FROM role_batch_members m
                                      WHERE m.launched = 1
                                        AND ((m.kind = 'reminder' AND m.item = ?4)
                                          OR (m.kind = 'fire'
                                              AND (SELECT body FROM posts WHERE id = m.item)
                                                  LIKE ?3)))
                    OR (subject_id LIKE 'F-%'
                        AND (SELECT body FROM posts WHERE id = CAST(substr(subject_id, 3) AS INTEGER))
                            LIKE ?3))",
            params![
                commitment.role,
                commitment.id.to_string(),
                format!("%\n\n{}: %", commitment.name()),
                commitment.id
            ],
            |row| row.get(0),
        )?)
    }

    /// One commitment by id.
    pub fn commitment(&self, id: i64) -> Result<Commitment, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM commitments WHERE id = ?1"),
                [id],
                row_commitment,
            )
            .optional()?
            .ok_or(StoreError::NoCommitment(id))
    }

    /// The ticket a commitment is about: the one in its row, else the
    /// ticket of the topic root for a `topic:<id>:closed` trigger (even when
    /// the closing answer names another), else the ticket of the post that
    /// fired it.
    pub fn commitment_ticket(
        &self,
        commitment: &Commitment,
    ) -> Result<Option<TicketId>, StoreError> {
        if commitment.ticket.is_some() {
            return Ok(commitment.ticket);
        }
        if let Ok(Trigger::TopicClosed(root)) = Trigger::parse(&commitment.trigger)
            && let Some(ticket) = self.topic(root)?.root.ticket
        {
            return Ok(Some(ticket));
        }
        match commitment.fired_post {
            Some(post) => Ok(self.post(post)?.ticket),
            None => Ok(None),
        }
    }

    /// Commitments, oldest first: of `role` when given, in `states`.
    pub fn commitments(
        &self,
        role: Option<&str>,
        states: &[CommitmentState],
    ) -> Result<Vec<Commitment>, StoreError> {
        let words = states
            .iter()
            .map(|state| text_of(*state))
            .collect::<Result<Vec<_>, _>>()?;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE (?1 IS NULL OR role = ?1) AND state IN (SELECT value FROM json_each(?2))
             ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![role, serde_json::to_string(&words)?],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Mark an open or fired commitment as needing the role's normal model,
    /// or clear the mark. Refused, writing nothing, on a closed one.
    pub fn mark_commitment(&self, id: i64, normal_model: bool) -> Result<Commitment, StoreError> {
        self.joined(|| {
            let commitment = self.commitment(id)?;
            if !matches!(
                commitment.state,
                CommitmentState::Open | CommitmentState::Fired
            ) {
                return Err(StoreError::CommitmentNotLive {
                    id,
                    state: text_of(commitment.state)?,
                });
            }
            self.conn.execute(
                "UPDATE commitments SET normal_model = ?2 WHERE id = ?1",
                params![id, normal_model],
            )?;
            self.commitment(id)
        })
    }

    /// Close an open or fired commitment as `done` or `dropped`, by its
    /// role, with `text`. Refused, writing nothing, on any other state, a
    /// blank text for a drop, a text over [`TEXT_MAX_BYTES`], and `done` on
    /// a time trigger that has not fired.
    pub fn close_commitment(
        &self,
        id: i64,
        state: CommitmentState,
        text: Option<&str>,
    ) -> Result<Commitment, StoreError> {
        match (state, text) {
            (CommitmentState::Done, None) => {}
            (CommitmentState::Done | CommitmentState::Dropped, Some(text)) => check_text(text)?,
            _ => return Err(StoreError::BlankCommitmentText),
        }
        // Only `settle_kept` writes the read text: a commitment closed by hand
        // with it would look closed by a read (t-3448).
        if state == CommitmentState::Done && text == Some(CLOSED_BY_READ) {
            return Err(StoreError::ReservedCommitmentText);
        }
        let tx = self.transaction()?;
        let commitment = self.commitment(id)?;
        // Already done by its role's read of a helper job: `done` again is
        // a no-op, not a refusal (t-3448).
        if state == CommitmentState::Done && commitment.closed_by_read() {
            return Ok(commitment);
        }
        if !matches!(
            commitment.state,
            CommitmentState::Open | CommitmentState::Fired
        ) {
            return Err(StoreError::CommitmentNotLive {
                id,
                state: text_of(commitment.state)?,
            });
        }
        // A time trigger's time is the point: finishing it early is not
        // keeping it, so `done` waits for the fire; `drop` does not (t-1070).
        if state == CommitmentState::Done
            && commitment.state == CommitmentState::Open
            && let Some(due) = commitment.fire_at
        {
            return Err(StoreError::NotFired(format!(
                "{} is due at {} and has not fired; finish it after it fires, or drop it \
                 with --why",
                commitment.name(),
                super::shown_at(due)
            )));
        }
        // It stays open until the role drops it (section 2a).
        if commitment.repeat && state == CommitmentState::Done {
            return Err(StoreError::Repeat(format!(
                "{} repeats, so it is never done: end it with \
                 `yard commitment drop {} --why <reason>`",
                commitment.name(),
                commitment.name()
            )));
        }
        tx.execute(
            "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = role, closed_text = ?4,
                 closed_activation = ?5
             WHERE id = ?1",
            params![
                id,
                text_of(state)?,
                self.now().0,
                text,
                self.activation_of(&commitment.role)
            ],
        )?;
        let commitment = self.commitment(id)?;
        tx.commit()?;
        Ok(commitment)
    }

    /// Fire every open commitment on `event`'s ticket whose trigger it
    /// matches. For the caller's transaction: [`Store::append_event`] calls
    /// it after the append.
    pub(super) fn fire_on_event(&self, event: &EventRow) -> Result<(), StoreError> {
        // The role whose own stop this park is (parks.md section 2).
        let stopper = event.payload["stopped_by"]
            .as_str()
            .filter(|_| super::parks::is_stop_event(&event.name));
        for commitment in self.open_on(event.ticket)? {
            let Ok(trigger) = Trigger::parse(&commitment.trigger) else {
                continue;
            };
            if !trigger.matches(event) {
                continue;
            }
            if stopper == Some(commitment.role.as_str()) {
                self.met_by_own_stop(&commitment)?;
            } else {
                self.fire(&commitment, &format!("event: {}", event.name), None)?;
            }
        }
        for commitment in self.open_repeating("ticket:*:%")? {
            if stopper != Some(commitment.role.as_str())
                && let Ok(Repeating::Wake(wake)) = Repeating::parse(&commitment.trigger)
                && wake.matches(&commitment.role, Some(event), None)
            {
                let matched = format!("event: {} on {}", event.name, event.ticket);
                self.fire(&commitment, &matched, Some(event.ticket))?;
            }
        }
        // A park kept parked behind this ticket wakes on its merge
        // (D-1174-1).
        if event.name == "merge.done" {
            self.wake_ticket_waits(event.ticket)?;
        }
        self.activate_on_event(event)
    }

    /// A commitment the role's own stop matches: a one-shot one is done, with
    /// no `due` post; a repeating one stays open and counts no fire.
    fn met_by_own_stop(&self, commitment: &Commitment) -> Result<(), StoreError> {
        if commitment.repeat {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = role, closed_text = ?4,
                 closed_activation = ?5
             WHERE id = ?1 AND state = ?6",
            params![
                commitment.id,
                text_of(CommitmentState::Done)?,
                self.now().0,
                "met by your own stop",
                self.activation_of(&commitment.role),
                text_of(CommitmentState::Open)?
            ],
        )?;
        Ok(())
    }

    /// Fire every repeating `ticket:*:new` commitment on a new ticket. For
    /// the caller's transaction.
    pub(super) fn fire_on_new_ticket(&self, ticket: &Ticket) -> Result<(), StoreError> {
        for commitment in self.open_repeating("ticket:*:new")? {
            let matched = format!("new ticket: {}", ticket.id);
            self.fire(&commitment, &matched, Some(ticket.id))?;
        }
        Ok(())
    }

    /// The open repeating commitments whose trigger is `LIKE` `pattern`.
    fn open_repeating(&self, pattern: &str) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE repeat = 1 AND state = ?1 AND trigger LIKE ?2 ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![text_of(CommitmentState::Open)?, pattern],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Fire every open commitment whose post or topic trigger `post`
    /// matches. For the caller's transaction: [`Store::new_post`] and
    /// [`Store::close_topic`] call it after the insert.
    pub(super) fn fire_on_post(&self, post: &Post) -> Result<(), StoreError> {
        self.fire_on_post_waking(post, !self.outside_silent(post)?)
    }

    /// [`Store::fire_on_post`]; with `wake` false a fired commitment starts
    /// no activation for its role (a withdrawn card starts none). Nor does
    /// the asker's own on the note that closes its question, which starts
    /// the asker itself ([`Store::start_for_close_note`]).
    pub(super) fn fire_on_post_waking(&self, post: &Post, wake: bool) -> Result<(), StoreError> {
        self.caused_by(post, || self.fire_and_wake_on_post(post, wake))
    }

    fn fire_and_wake_on_post(&self, post: &Post, wake: bool) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE state = ?1 AND (trigger LIKE 'post:%' OR trigger LIKE 'topic:%')
             ORDER BY id"
        ))?;
        let open = statement
            .query_map([text_of(CommitmentState::Open)?], row_commitment)?
            .collect::<Result<Vec<_>, _>>()?;
        // An answer to a question inside a topic closes only that question.
        let inner_answer = post.kind == PostKind::Answer
            && match post.reply_to {
                Some(id) => {
                    let target = self.post(id)?;
                    target.kind == PostKind::Question && target.topic.is_some()
                }
                None => false,
            };
        // A stop's notice is part of the stop.
        let stopper = match (post.kind, post.ticket) {
            (PostKind::Park, Some(ticket)) => self.own_stopper(ticket)?,
            _ => None,
        };
        // The note that closes a question starts its asker once, on the
        // thread: the asker's own commitment fires with no second start.
        let started = self.closing_note.borrow().clone();
        for commitment in open {
            let Ok(trigger) = Trigger::parse(&commitment.trigger) else {
                continue;
            };
            if inner_answer && matches!(trigger, Trigger::TopicClosed(_)) {
                continue;
            }
            if trigger.matches_post(&commitment.role, post) {
                if stopper.as_deref() == Some(commitment.role.as_str()) {
                    self.met_by_own_stop(&commitment)?;
                    continue;
                }
                self.fire_waking(
                    &commitment,
                    &format!("post: {}", post.id),
                    post.ticket,
                    wake && started.as_deref() != Some(commitment.role.as_str()),
                )?;
            }
        }
        // A post sent to a running activation of its subject is read there
        // (`docs/design/harness.md` section 2).
        self.send_and_activate_on_post(post)
    }

    /// Fire every open commitment whose time has come, each once, and
    /// return the `due` posts. The dispatcher calls it on each tick.
    pub fn fire_due(&self) -> Result<Vec<Post>, StoreError> {
        let tx = self.transaction()?;
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE state = ?1 AND fire_at IS NOT NULL AND fire_at <= ?2 ORDER BY fire_at, id"
        ))?;
        let due = statement
            .query_map(
                params![text_of(CommitmentState::Open)?, now.0],
                row_commitment,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut posts = Vec::new();
        for commitment in &due {
            posts.extend(self.fire(
                commitment,
                &format!("time: {}", super::shown_at(now)),
                None,
            )?);
        }
        drop(statement);
        tx.commit()?;
        Ok(posts)
    }

    /// Settle every open commitment on a ticket that is closing (section
    /// 2a). One waiting on `closed`, `merged` or `live`, or added with
    /// `--even-if-closed`, fires, except `closed` when `keep_closed`: the
    /// after-merge step's `after_merge.done` fires those. Any other is
    /// closed as `met`, which posts nothing and starts no run. For the
    /// caller's transaction.
    pub(super) fn fire_on_close(
        &self,
        ticket: TicketId,
        keep_closed: bool,
    ) -> Result<(), StoreError> {
        for commitment in self.open_on(ticket)? {
            let trigger = Trigger::parse(&commitment.trigger);
            // A merged ticket goes live after its close.
            if matches!(trigger, Ok(Trigger::Live(_))) && self.merged(ticket)? {
                continue;
            }
            // A release comes after the close; one closed unmerged is told
            // by the dispatcher's next read (`shipped.rs`).
            if matches!(trigger, Ok(Trigger::Released { .. })) {
                continue;
            }
            let closed = matches!(trigger, Ok(Trigger::Closed(_)));
            if keep_closed && closed {
                continue;
            }
            let line = format!("ticket closed before {}", commitment.trigger);
            let fires = commitment.even_if_closed
                || matches!(
                    trigger,
                    Ok(Trigger::Closed(_) | Trigger::Merged(_) | Trigger::Live(_)) | Err(_)
                );
            if fires {
                self.fire(&commitment, &line, None)?;
            } else {
                self.conn.execute(
                    "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = ?4,
                         closed_text = ?5
                     WHERE id = ?1",
                    params![
                        commitment.id,
                        text_of(CommitmentState::Met)?,
                        self.now().0,
                        YARDD,
                        line
                    ],
                )?;
            }
        }
        // A park kept parked behind this ticket wakes on its close too,
        // when it closed unmerged (D-1174-1).
        self.wake_ticket_waits(ticket)
    }

    /// `role`'s `met` commitments that no cleanly ended run's brief has
    /// listed yet, oldest first.
    pub fn unlisted_met(&self, role: &str) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE role = ?1 AND state = ?2 AND listed_at IS NULL ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![role, text_of(CommitmentState::Met)?],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record that the text activation `id` was given lists `commitments`.
    pub fn record_met_listings(&self, id: i64, commitments: &[i64]) -> Result<(), StoreError> {
        for commitment in commitments {
            self.conn.execute(
                "INSERT OR IGNORE INTO commitment_listings (activation, commitment)
                 VALUES (?1, ?2)",
                params![id, commitment],
            )?;
        }
        Ok(())
    }

    /// Activation `id` ended cleanly: what its brief listed is used up.
    pub(super) fn use_met_listings(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE commitments SET listed_at = ?2
             WHERE listed_at IS NULL AND id IN
                 (SELECT commitment FROM commitment_listings WHERE activation = ?1)",
            params![id, self.now().0],
        )?;
        Ok(())
    }

    fn open_on(&self, ticket: TicketId) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments WHERE ticket = ?1 AND state = ?2 ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![ticket.0, text_of(CommitmentState::Open)?],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Post the `due` post to the commitment's role, count the fire, and
    /// mark a one-shot commitment fired; a repeating one stays open, and an
    /// `every:` one moves `fire_at` to its next time after now. The `due`
    /// post is matched against no commitment, so a fire cannot fire another
    /// (section 2a). The body is a headline line, a blank line, `C-<id>: <text>`, then the trigger, then
    /// `matched`. None, writing nothing, when the commitment is no longer
    /// open.
    pub(super) fn fire(
        &self,
        commitment: &Commitment,
        matched: &str,
        about: Option<TicketId>,
    ) -> Result<Option<Post>, StoreError> {
        self.fire_waking(commitment, matched, about, true)
    }

    /// [`Store::fire`]; with `wake` false the role's activation is not
    /// queued.
    fn fire_waking(
        &self,
        commitment: &Commitment,
        matched: &str,
        about: Option<TicketId>,
        wake: bool,
    ) -> Result<Option<Post>, StoreError> {
        if self.commitment(commitment.id)?.state != CommitmentState::Open {
            return Ok(None);
        }
        let at = self.now();
        let post = self.post_due(commitment, matched, about, at)?;
        let state = match commitment.repeat {
            true => CommitmentState::Open,
            false => CommitmentState::Fired,
        };
        let next = match (commitment.repeat, Repeating::parse(&commitment.trigger)) {
            (true, Ok(Repeating::Every(every))) => commitment.fire_at.map(|due| {
                // The next time on the add time's grid after now: a tick
                // that comes late, after a restart, fires once.
                due.0 + every * ((at.0 - due.0).max(0) / every + 1)
            }),
            _ => commitment.fire_at.map(|due| due.0),
        };
        self.conn.execute(
            "UPDATE commitments SET state = ?2, fired_at = ?3, fired_post = ?4,
                 fires = fires + 1, fire_at = ?5
             WHERE id = ?1",
            params![commitment.id, text_of(state)?, at.0, post.id, next],
        )?;
        // A match of a repeating trigger is its own subject: the activation
        // keeps that match and its ticket, and a second match does not fold
        // into the first. An `every:` fire has no match, so its fires fold.
        // A repeating `count:` fire is a match too: each keeps its number.
        let matches = matches!(
            Repeating::parse(&commitment.trigger),
            Ok(Repeating::Wake(_))
        ) || commitment.query.is_some();
        let subject = match commitment.repeat && matches {
            true => Subject {
                kind: SubjectKind::Due,
                id: Some(post.id),
                wake: Some(Wake::Fire),
            },
            false => Subject::of(SubjectKind::Due, Some(commitment.id)),
        };
        // A reminder waits for the role's next sweep, unless it is urgent.
        let match_post = (subject.wake == Some(Wake::Fire)).then_some(post.id);
        if wake && !self.wait_for_sweep(commitment.id, match_post, at)? {
            self.activate_on_fire(&commitment.role, subject, post.ticket)?;
        }
        Ok(Some(post))
    }

    /// Write the `due` post of `commitment` at `at`, changing nothing of the
    /// commitment itself.
    fn post_due(
        &self,
        commitment: &Commitment,
        matched: &str,
        about: Option<TicketId>,
        at: Timestamp,
    ) -> Result<Post, StoreError> {
        self.insert_post(Post {
            id: 0,
            at,
            sender: YARDD.to_string(),
            addressee: commitment.role.clone(),
            kind: PostKind::Due,
            // A commitment on a topic or a kind of post names no ticket: the
            // due post is about the one the matching post is about.
            ticket: commitment.ticket.or(about),
            reply_to: None,
            body: super::headed(
                &format!(
                    "{} has owed a reply here for {}",
                    commitment.role,
                    age_words(at.0 - commitment.created_at.0)
                ),
                &format!(
                    "{}: {}\ntrigger: {}\n{matched}",
                    commitment.name(),
                    commitment.text,
                    super::shown_trigger(&commitment.trigger)
                ),
            ),
            topic: None,
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: true,
            revision: 1,
            edited: false,
        })
    }
}

/// A repeating commitment is held only under a daily budget.
fn check_budget(role: &str, budget: Option<u64>) -> Result<(), StoreError> {
    match budget {
        Some(_) => Ok(()),
        None => Err(StoreError::Repeat(format!(
            "{role} has no max_tokens_per_day: a role holds a repeating commitment only \
             under that daily budget, which the owner sets in [roles.{role}]"
        ))),
    }
}

pub(super) fn text_of(state: CommitmentState) -> Result<String, StoreError> {
    text(&state)
}

#[cfg(test)]
mod tests;
