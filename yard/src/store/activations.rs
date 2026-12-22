//! Activations (`docs/design/roles.md`, sections 3, 5 and 8; ticket R5):
//! the store queues one for each subject event of a role with `activations`
//! on, in the transaction that writes the event; `yardd`'s engine
//! (`crate::activations`) starts and ends them. Which queued ones may start,
//! how one ended and whether it starts again are decided here, from the
//! store, so every rule reads the same rows the writes do.
//!
//! Holds: an activation's row, starting, listing and caps; topics attached
//! to a session. `wake` holds what queues one, `end` how one ends.
//!
//! Edit it for: `yard activation list`, `show`, `cost`; `yard topic attach`,
//! `detach` (`docs/design/roles.md`, sections 3, 5, 6, 7 and 8).

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::commitments::{YARDD, format_at};
use super::lessons::{Subject, SubjectKind};
use super::posts::OWNER;
use super::{Post, PostKind, Store, StoreError, parsed};
use crate::types::{TicketId, Timestamp};

mod end;
pub use end::{DECLARED_WHY_MAX, Declare, Declared, EndReason, Ended, Exit};
mod wake;
pub use wake::{Activating, WAKE_ON_FORMS, WakeOn};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The start of every token-cap card's key.
const TOKEN_CAP: &str = "token-cap ";

/// The key of `role`'s token-cap card for UTC `day`.
fn token_cap_key(role: &str, day: &str) -> String {
    format!("{TOKEN_CAP}{role} {day}")
}

/// The key of the failed-activation alert of `role` on `subject`, the
/// subject it was raised for.
///
/// A subject that is no park, post or topic (a commitment, a `wake_on`
/// match) is keyed by its ticket when it has one (D-1075-1, 3).
fn failed_key(role: &str, subject: Subject, ticket: Option<TicketId>) -> String {
    if let (SubjectKind::Due | SubjectKind::Improve, Some(ticket)) = (subject.kind, ticket) {
        return format!("{}ticket:{ticket}", failed_prefix(role));
    }
    // A topic and its root post are one subject, as `session_before` and
    // `queue_activation` read them: both are keyed as the topic.
    let subject = match subject.kind {
        SubjectKind::Post => Subject {
            kind: SubjectKind::Topic,
            ..subject
        },
        _ => subject,
    };
    format!("{}{subject}", failed_prefix(role))
}

/// What every failed-activation key of `role` starts with.
pub(super) fn failed_prefix(role: &str) -> String {
    format!("activation-failed {role} ")
}

/// The default `attach_stale_secs` (section 8).
pub const ATTACH_STALE_SECS: u64 = 900;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationState {
    Queued,
    Running,
    Ended,
}

/// An `activations` row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Activation {
    pub id: i64,
    pub role: String,
    /// `<kind>:<id>`, or `improve`.
    pub subject: String,
    pub ticket: Option<TicketId>,
    pub state: ActivationState,
    pub end_reason: Option<EndReason>,
    pub key: Option<String>,
    pub handle: Option<String>,
    pub model: Option<String>,
    pub family: Option<String>,
    pub brief_bytes: Option<i64>,
    pub stable_bytes: Option<i64>,
    pub stable_hash: Option<String>,
    pub lessons_applied: Vec<i64>,
    pub lessons_left_out: Vec<i64>,
    pub queued_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub ended_at: Option<Timestamp>,
    pub tokens: Option<i64>,
    /// `unknown` when the job reported no usage (D-169-1, 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<String>,
    /// The session's earlier activation this one follows, and whether the
    /// harness session was resumed (section 10).
    pub resumes: Option<i64>,
    pub resumed: bool,
    /// The session it belongs to (section 10), shown as `S-<id>`.
    pub session_id: Option<i64>,
    /// What the job's record gives, each NULL when it lacks it (section 6).
    pub tokens_in: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    /// First response usage for a fresh activation, or unknown.
    pub call1_input: Option<i64>,
    pub call1_cache_read: Option<i64>,
    pub call1_cache_write: Option<i64>,
    pub tokens_out: Option<i64>,
    pub wall_ms: Option<i64>,
    pub cost_usd: Option<f64>,
    /// Whether `cost_usd` is the session's total so far (P-467).
    pub cost_per_session: Option<bool>,
    pub log: Option<String>,
    pub retry_of: Option<i64>,
    pub again: bool,
    pub uncapped: bool,
    pub started_by: String,
    pub stop_requested_at: Option<Timestamp>,
    /// Its helper jobs, summed: `delegated_jobs` and `delegated_tokens`
    /// (`docs/design/harness.md`, section 1).
    pub delegated: super::Delegated,
    /// The stand-up it belongs to (section 4): an `improve` run of its
    /// round, or one of its `standup` activations, whose subject is the
    /// stand-up's topic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standup: Option<i64>,
    /// The end it declared with `yard activation end`, the last one when
    /// it declared more than once (section 3; D-1156-1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// `yard activation end --waiting-on <ticket>`: the ticket its park
    /// waits on, and why. A clean exit ends it `waiting` while the park is
    /// parked, and that ticket's merge or close wakes the role on the park
    /// (section 3; D-1174-1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait: Option<super::TicketWait>,
}

// A cost is read from JSON, which has no NaN.
impl Eq for Activation {}

impl Activation {
    pub fn subject(&self) -> Result<Subject, StoreError> {
        Subject::parse(&self.subject)
    }

    /// The job runner's key. A worker takes a launch only when the key is
    /// `t-<ticket>-<kind>-<ms>-<id>` and its ticket is the order's, so an
    /// activation's is `t-0-activation-<queued_at>-<id>`: ticket 0 is no
    /// ticket, and no ticket's lock, close or placement applies to it.
    pub fn job_key(&self) -> String {
        format!("t-0-activation-{}-{}", self.queued_at.0, self.id)
    }
}

const COLUMNS: &str = "id, role, subject_kind, subject_id, ticket, state, end_reason, key, handle, \
     model, family, brief_bytes, stable_bytes, stable_hash, lessons_applied, lessons_left_out, \
     queued_at, started_at, ended_at, tokens, usage_unknown, log, retry_of, again, uncapped, \
     started_by, stop_requested_at, resumes, resumed, tokens_in, cache_read, cache_write, \
     tokens_out, wall_ms, cost_usd, cost_per_session, session_id, standup, \
     declared, declared_on, declared_why, declared_at, \
     (SELECT COUNT(*) FROM jobs WHERE jobs.parent = activations.id AND jobs.kind = 'helper'), \
     (SELECT SUM(jobs.tokens) FROM jobs \
       WHERE jobs.parent = activations.id AND jobs.kind = 'helper'), \
     (SELECT COUNT(*) - COUNT(jobs.tokens) FROM jobs \
       WHERE jobs.parent = activations.id AND jobs.kind = 'helper'), \
     pass_post, wait_ticket, wait_why, call1_input, call1_cache_read, call1_cache_write";

fn row_activation(row: &Row<'_>) -> rusqlite::Result<Activation> {
    let kind: String = row.get(2)?;
    let id: Option<String> = row.get(3)?;
    let ids = |index: usize| -> rusqlite::Result<Vec<i64>> {
        let written: String = row.get(index)?;
        serde_json::from_str(&written).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    };
    let at = |index: usize| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    let end_reason: Option<String> = row.get(6)?;
    Ok(Activation {
        id: row.get(0)?,
        role: row.get(1)?,
        subject: match id {
            Some(id) => format!("{kind}:{id}"),
            None => kind,
        },
        ticket: row.get::<_, Option<i64>>(4)?.map(TicketId),
        state: parsed(row, 5)?,
        end_reason: match end_reason {
            Some(_) => Some(parsed(row, 6)?),
            None => None,
        },
        key: row.get(7)?,
        handle: row.get(8)?,
        model: row.get(9)?,
        family: row.get(10)?,
        brief_bytes: row.get(11)?,
        stable_bytes: row.get(12)?,
        stable_hash: row.get(13)?,
        lessons_applied: ids(14)?,
        lessons_left_out: ids(15)?,
        queued_at: Timestamp(row.get(16)?),
        started_at: at(17)?,
        ended_at: at(18)?,
        tokens: row.get(19)?,
        usage: row.get::<_, bool>(20)?.then(|| "unknown".to_string()),
        log: row.get(21)?,
        retry_of: row.get(22)?,
        again: row.get(23)?,
        uncapped: row.get(24)?,
        started_by: row.get(25)?,
        stop_requested_at: at(26)?,
        resumes: row.get(27)?,
        resumed: row.get(28)?,
        tokens_in: row.get(29)?,
        cache_read: row.get(30)?,
        cache_write: row.get(31)?,
        call1_input: row.get(48)?,
        call1_cache_read: row.get(49)?,
        call1_cache_write: row.get(50)?,
        tokens_out: row.get(32)?,
        wall_ms: row.get(33)?,
        cost_usd: row.get(34)?,
        cost_per_session: row.get(35)?,
        session_id: row.get(36)?,
        standup: row.get(37)?,
        delegated: {
            let jobs: i64 = row.get(42)?;
            super::Delegated {
                jobs,
                tokens: match jobs {
                    0 => Some(0),
                    _ => row.get(43)?,
                },
                unknown: row.get(44)?,
            }
        },
        declared: match row.get::<_, Option<String>>(38)? {
            Some(_) => Some(Declared {
                end: parsed(row, 38)?,
                on: row.get(39)?,
                why: row.get::<_, Option<String>>(40)?.unwrap_or_default(),
                at: Timestamp(row.get::<_, Option<i64>>(41)?.unwrap_or_default()),
                post: row.get(45)?,
            }),
            None => None,
        },
        wait: match (
            row.get::<_, Option<i64>>(46)?,
            row.get::<_, Option<String>>(47)?,
        ) {
            (Some(ticket), Some(why)) => Some(super::TicketWait {
                ticket: TicketId(ticket),
                why,
            }),
            _ => None,
        },
    })
}

/// What the engine records when it starts an activation's job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Started {
    pub key: String,
    pub model: Option<String>,
    pub family: Option<String>,
    pub brief_bytes: usize,
    pub stable_bytes: usize,
    pub stable_hash: String,
    pub lessons_applied: Vec<i64>,
    pub lessons_left_out: Vec<i64>,
    /// The session's earlier activation this one follows, resumed or not
    /// (section 3, "Resume").
    pub resumes: Option<i64>,
}

/// Whether a queued activation may start now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Start,
    /// Another activation of its subject or ticket is ahead of it, or the
    /// role is at `max_parallel`.
    Held,
    /// The role is past `max_tokens_per_day` for the UTC day.
    Capped,
}

impl Store {
    /// Queue an activation by hand (`yard activation start`). It is held by
    /// `max_tokens_per_day` like any other start, unless its subject is a
    /// `note` the owner wrote: that one is never held (section 3). Refused for a role with `activations` off and
    /// a subject that already has one queued or running.
    pub fn start_activation(
        &self,
        role: &str,
        subject: Subject,
        by: &str,
    ) -> Result<Activation, StoreError> {
        if self.activating(role).is_none() {
            return Err(StoreError::Activation(format!(
                "{role} has no activations: its [roles.{role}] table needs activations = true, a charter and a model"
            )));
        }
        let tx = self.transaction()?;
        let ticket = self.subject_ticket(subject)?;
        // While a live session is attached to its thread, nothing starts
        // for it, by hand included (section 8).
        if self.subject_attached(role, subject, ticket)? {
            return Err(StoreError::Activation(format!(
                "{subject} is in a topic a live session is attached to; \
                 detach it first (`yard topic detach`)"
            )));
        }
        let owner_note = match (subject.kind, subject.id) {
            (SubjectKind::Post, Some(id)) => {
                let post = self.post(id)?;
                post.kind == PostKind::Post && post.sender == OWNER
            }
            _ => false,
        };
        let id = self
            .queue_activation(role, subject, ticket, owner_note, by)?
            .ok_or_else(|| {
                StoreError::Activation(format!(
                    "{role} already has an activation queued or running on {subject}"
                ))
            })?;
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Average first-call cache writes per role among fresh activations started
    /// in the last `hours`; unknown values are excluded from average and count.
    pub fn call1_cache_write_stats(
        &self,
        hours: u32,
    ) -> Result<Vec<(String, Option<f64>, i64)>, StoreError> {
        let since = self.now().0.saturating_sub(i64::from(hours) * 3_600_000);
        let mut statement = self.conn.prepare(
            "SELECT role, AVG(call1_cache_write), COUNT(call1_cache_write)
             FROM activations WHERE resumed = 0 AND started_at >= ?1
             GROUP BY role ORDER BY role",
        )?;
        let rows =
            statement.query_map([since], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn activation(&self, id: i64) -> Result<Activation, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM activations WHERE id = ?1"),
                [id],
                row_activation,
            )
            .optional()?
            .ok_or(StoreError::NoActivation(id))
    }

    /// Activations, newest first: of `role` when given, queued since
    /// `since` when given.
    pub fn activations(
        &self,
        role: Option<&str>,
        since: Option<Timestamp>,
    ) -> Result<Vec<Activation>, StoreError> {
        self.activations_since(role, since, false)
    }

    /// Like [`Store::activations`], and also every activation that ended at
    /// or after `since`, so each one a day's totals count is listed.
    pub fn activations_queued_or_ended_since(
        &self,
        role: Option<&str>,
        since: Timestamp,
    ) -> Result<Vec<Activation>, StoreError> {
        self.activations_since(role, Some(since), true)
    }

    fn activations_since(
        &self,
        role: Option<&str>,
        since: Option<Timestamp>,
        or_ended: bool,
    ) -> Result<Vec<Activation>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM activations
             WHERE (?1 IS NULL OR role = ?1)
               AND (?2 IS NULL OR queued_at >= ?2 OR (?3 AND ended_at >= ?2))
             ORDER BY id DESC"
        ))?;
        let rows = statement.query_map(
            params![role, since.map(|at| at.0), or_ended],
            row_activation,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every running activation, oldest first.
    pub fn running_activations(&self) -> Result<Vec<Activation>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM activations WHERE state = 'running' ORDER BY id"
        ))?;
        let rows = statement.query_map([], row_activation)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The tokens `role`'s activations have used this UTC day: each one that
    /// ended today, by its reported total, and each running one, by its last
    /// reported figure ([`Store::record_running_tokens`]), whenever it
    /// started; and each of their helper jobs that ended today, by its
    /// reported total, a helper that reported none counting 0
    /// (`docs/design/harness.md`, section 1).
    pub fn activation_tokens_today(&self, role: &str) -> Result<u64, StoreError> {
        let day = self.now().0 - self.now().0.rem_euclid(DAY_MS);
        let used: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(tokens), 0) FROM activations
             WHERE role = ?1 AND (state = 'running' OR ended_at >= ?2)",
            params![role, day],
            |row| row.get(0),
        )?;
        let helpers = self.helper_tokens_since(role, day)?;
        Ok(used.saturating_add(helpers).max(0) as u64)
    }

    /// End a queued alert batch that has no current members at launch.
    pub fn skip_empty_alert_activation(&self, id: i64) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        let row = self.activation(id)?;
        let subject = row.subject()?;
        if row.state != ActivationState::Queued || subject.kind != SubjectKind::Alerts {
            return Ok(false);
        }
        let Some(batch) = subject.id else {
            return Ok(false);
        };
        if !self.current_alert_batch_members(batch)?.is_empty() {
            return Ok(false);
        }
        self.conn.execute(
            "UPDATE activations SET state = 'ended', end_reason = 'settled', ended_at = ?2, again = 0 WHERE id = ?1 AND state = 'queued'",
            params![id, self.now().0],
        )?;
        self.end_alert_batch(batch)?;
        tx.commit()?;
        Ok(true)
    }

    /// The queued activations that may start now, in `queued_at` order
    /// (section 5): none on a subject or, for the same role, a ticket that
    /// has one running or ahead of it in the queue; at most `max_parallel`
    /// running per role; none of a role past `max_tokens_per_day` this UTC
    /// day unless it is uncapped. The first held start of a role in a day
    /// alerts `owner`, once (D-169-1, 2).
    pub fn startable_activations(&self) -> Result<Vec<Activation>, StoreError> {
        if self.activations_held()? {
            return Ok(Vec::new());
        }
        let tx = self.transaction()?;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM activations WHERE state IN ('queued', 'running')
             ORDER BY state = 'queued', queued_at, id"
        ))?;
        let rows = statement
            .query_map([], row_activation)?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        let mut busy_subjects = BTreeSet::new();
        let mut busy_tickets = BTreeSet::new();
        // Activations of one session share a conversation: one at a time.
        let mut busy_sessions = BTreeSet::new();
        let mut running = std::collections::BTreeMap::<String, u32>::new();
        let mut startable = Vec::new();
        for row in rows {
            if row.state == ActivationState::Queued
                && !self.alert_current(Subject::parse(&row.subject)?)?
            {
                self.conn.execute(
                    "UPDATE activations SET state = 'ended', end_reason = 'settled', ended_at = ?2, again = 0 WHERE id = ?1",
                    params![row.id, self.now().0],
                )?;
                if let Ok(subject) = row.subject()
                    && subject.kind == SubjectKind::Alerts
                    && let Some(batch) = subject.id
                {
                    self.end_alert_batch(batch)?;
                }
                continue;
            }
            let subject = (row.role.clone(), row.subject.clone());
            let ticket = row.ticket.map(|ticket| (row.role.clone(), ticket));
            let session = row.session_id;
            let free = |busy_subjects: &BTreeSet<_>,
                        busy_tickets: &BTreeSet<_>,
                        busy_sessions: &BTreeSet<i64>| {
                !busy_subjects.contains(&subject)
                    && ticket
                        .as_ref()
                        .is_none_or(|ticket| !busy_tickets.contains(ticket))
                    && session.is_none_or(|session| !busy_sessions.contains(&session))
            };
            let verdict = match row.state {
                ActivationState::Running => Verdict::Start,
                _ if !free(&busy_subjects, &busy_tickets, &busy_sessions) => Verdict::Held,
                _ => self.may_start(&row, &running)?,
            };
            let starts = verdict == Verdict::Start;
            busy_subjects.insert(subject);
            // A start the cap holds keeps no place on its ticket: an owner's
            // note on it starts past the cap (D-169-1, 2).
            if verdict != Verdict::Capped {
                busy_tickets.extend(ticket);
                busy_sessions.extend(session);
            }
            if starts {
                *running.entry(row.role.clone()).or_default() += 1;
                if row.state == ActivationState::Queued {
                    startable.push(row);
                }
            }
        }
        tx.commit()?;
        Ok(startable)
    }

    /// Whether `row` is within its role's `max_parallel` and token cap;
    /// alerts `owner` on the day's first start the cap holds.
    fn may_start(
        &self,
        row: &Activation,
        running: &std::collections::BTreeMap<String, u32>,
    ) -> Result<Verdict, StoreError> {
        let Some(activating) = self.activating(&row.role) else {
            return Ok(Verdict::Held);
        };
        if running.get(&row.role).copied().unwrap_or(0) >= activating.max_parallel {
            return Ok(Verdict::Held);
        }
        let Some(cap) = activating.max_tokens_per_day else {
            return Ok(Verdict::Start);
        };
        if row.uncapped {
            return Ok(Verdict::Start);
        }
        let used = self.activation_tokens_today(&row.role)?;
        if used < cap {
            return Ok(Verdict::Start);
        }
        let now = self.now();
        let day = format_at(Timestamp(now.0 - now.0.rem_euclid(DAY_MS)));
        let day = &day[..10];
        let first = self.conn.execute(
            "INSERT OR IGNORE INTO activation_cap_alerts (role, day) VALUES (?1, ?2)",
            params![row.role, day],
        )? == 1;
        if first {
            let day_start = now.0 - now.0.rem_euclid(DAY_MS);
            let mut card = super::cards::token_cap_card(
                &row.role,
                used,
                cap,
                Timestamp(day_start + DAY_MS),
                now,
            );
            card.detail = Some(format!(
                "{} used {used} tokens of its max_tokens_per_day of {cap} on {day} (UTC)",
                row.role
            ));
            self.raise_alert(super::alerts::Raise {
                kind: super::alerts::AlertKind::TokenCap,
                key: token_cap_key(&row.role, day),
                card,
                ticket: None,
                subject: Some(row.role.clone()),
                away: None,
            })?;
        }
        Ok(Verdict::Capped)
    }

    /// What an activation on `subject` was doing, in words: its ticket's id
    /// (a headline never holds a ticket's title), else its topic's title,
    /// else what kind of work it was.
    fn subject_words(
        &self,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<Vec<super::cards::Part>, StoreError> {
        use super::cards::{fill, words};
        if let Some(ticket) = ticket {
            return Ok(vec![words(self.ticket(ticket)?.id.to_string())]);
        }
        Ok(match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => {
                vec![words("the thread "), fill(self.topic(id)?.title())]
            }
            (SubjectKind::Post, _) => vec![words("a post to it")],
            (SubjectKind::Due, _) => vec![words("something it had promised to do")],
            (SubjectKind::Improve, _) => vec![words("its improvement work")],
            (SubjectKind::Status, _) => vec![words("its status note")],
            _ => vec![words("its work")],
        })
    }

    /// Close each token-cap card of a UTC day before today: the day turned,
    /// so its role may work again.
    pub fn close_token_caps(&self) -> Result<(), StoreError> {
        let now = self.now();
        let today = format_at(Timestamp(now.0 - now.0.rem_euclid(DAY_MS)));
        for (key, root) in self.open_cards(TOKEN_CAP)? {
            let Some((role, day)) = key[TOKEN_CAP.len()..].rsplit_once(' ') else {
                continue;
            };
            if day == &today[..10] {
                continue;
            }
            let back = super::cards::tokens_back(role);
            self.resolve_topic(root, YARDD, Some(&back))?;
        }
        for key in self.open_alert_keys(super::alerts::AlertKind::TokenCap)? {
            let Some((role, day)) = key
                .strip_prefix(TOKEN_CAP)
                .and_then(|rest| rest.rsplit_once(' '))
            else {
                continue;
            };
            if day == &today[..10] {
                continue;
            }
            self.end_alerts(&key, &super::cards::tokens_back(role))?;
        }
        Ok(())
    }

    /// Mark a queued activation running with what its brief and job are,
    /// and set `last_applied_at` and `last_applied_activation` on every
    /// lesson its brief rendered, in one transaction.
    pub fn mark_running(&self, id: i64, started: &Started) -> Result<Activation, StoreError> {
        let tx = self.transaction()?;
        let now = self.now();
        let changed = self.conn.execute(
            "UPDATE activations SET state = 'running', started_at = ?2, seen_at = COALESCE(seen_at, ?2), key = ?3,
                 model = ?4, family = ?5, brief_bytes = ?6, stable_bytes = ?7, stable_hash = ?8,
                 lessons_applied = ?9, lessons_left_out = ?10, resumes = ?11
             WHERE id = ?1 AND state = 'queued'",
            params![
                id,
                now.0,
                started.key,
                started.model,
                started.family,
                started.brief_bytes as i64,
                started.stable_bytes as i64,
                started.stable_hash,
                serde_json::to_string(&started.lessons_applied)?,
                serde_json::to_string(&started.lessons_left_out)?,
                started.resumes,
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::Activation(format!("A-{id} is not queued")));
        }
        for lesson in &started.lessons_applied {
            self.conn.execute(
                "UPDATE lessons SET last_applied_at = ?2, last_applied_activation = ?3 WHERE id = ?1",
                params![lesson, now.0, id],
            )?;
        }
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The job of running activation `id` launched: a failed-activation
    /// alert its role closed on this work no longer blocks the role. A
    /// start ends no alert, since it proves nothing (D-1369-1). Not before
    /// the launch: a start that fails before it is no restart (D-341-4).
    pub fn activation_restarted(&self, id: i64) -> Result<(), StoreError> {
        self.joined(|| {
            let row = self.activation(id)?;
            let subject = row.subject()?;
            let key = failed_key(&row.role, subject, row.ticket);
            let work = self.alert_work_of(subject, row.ticket)?;
            self.conn.execute(
                "UPDATE role_alerts SET closed_by = NULL
                 WHERE key = ?1 OR (substr(key, 1, length(?2)) = ?2
                   AND id IN (SELECT alert FROM alert_work WHERE work = ?3))",
                params![key, failed_prefix(&row.role), work],
            )?;
            Ok(())
        })
    }

    /// The ended activation of `row`'s session that `row` follows (section
    /// 10, "Sessions"): the newest ended one of the same session. None for
    /// the first of a session, which an `improve` run and a firing of a
    /// commitment or `wake_on` match with no ticket always are.
    pub fn session_before(&self, row: &Activation) -> Result<Option<Activation>, StoreError> {
        let Some(session) = row.session_id else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM activations
                     WHERE session_id = ?1 AND state = 'ended' AND id != ?2
                     ORDER BY ended_at DESC, id DESC LIMIT 1"
                ),
                params![session, row.id],
                row_activation,
            )
            .optional()?)
    }

    /// Record that activation `id`'s job resumed the harness session of the
    /// activation it follows.
    pub fn set_activation_resumed(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET resumed = 1 WHERE id = ?1 AND resumes IS NOT NULL",
            [id],
        )?;
        Ok(())
    }

    /// Keep the last total a running activation's job reported, so the
    /// day's cap counts it before the job ends (D-169-1, 1). The end
    /// replaces it with the job's final figure.
    pub fn record_running_tokens(&self, id: i64, tokens: u64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET tokens = ?2 WHERE id = ?1 AND state = 'running'",
            params![id, i64::try_from(tokens).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    pub fn set_activation_handle(&self, id: i64, handle: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET handle = ?2 WHERE id = ?1",
            params![id, handle],
        )?;
        Ok(())
    }

    /// Ask for an activation to end (`yard activation stop`): a queued one
    /// ends `stopped` now; a running one is marked, and the engine stops its
    /// job and ends it `stopped`. An ended one is refused.
    pub fn stop_activation(&self, id: i64) -> Result<Activation, StoreError> {
        let tx = self.transaction()?;
        let row = self.activation(id)?;
        match row.state {
            ActivationState::Ended => {
                return Err(StoreError::Activation(format!("A-{id} has already ended")));
            }
            ActivationState::Queued => {
                let subject = row.subject()?;
                if subject.kind == SubjectKind::Alerts
                    && let Some(batch) = subject.id
                {
                    self.end_alert_batch(batch)?;
                }
                self.conn.execute(
                    "UPDATE activations SET state = 'ended', end_reason = 'stopped', ended_at = ?2
                     WHERE id = ?1",
                    params![id, self.now().0],
                )?;
            }
            ActivationState::Running => {
                // An event that came before the stop is dropped with the
                // activation; one that comes after it is not (`again` then
                // starts a fresh activation when the stop has ended it).
                self.conn.execute(
                    "UPDATE activations SET stop_requested_at = ?2, again = 0 WHERE id = ?1",
                    params![id, self.now().0],
                )?;
            }
        }
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The context in tokens activation `id`'s newest turn read, when its
    /// job reported one.
    pub fn activation_last_context(&self, id: i64) -> Result<Option<u64>, StoreError> {
        let context: Option<i64> = self.conn.query_row(
            "SELECT last_context FROM activations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        Ok(context.map(|n| n as u64))
    }

    /// The role attached to topic `id` with a fresh heartbeat, if any.
    fn attached_live(&self, id: i64) -> Result<Option<String>, StoreError> {
        let attached: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT role, heartbeat_at FROM topics_attached WHERE topic_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(attached.and_then(|(role, heartbeat)| {
            let stale = self
                .routing
                .attach_stale_secs
                .get(&role)
                .copied()
                .unwrap_or(ATTACH_STALE_SECS);
            (self.now().0 - heartbeat < stale as i64 * 1000).then_some(role)
        }))
    }

    /// Whether a live session is attached to the thread `row` is about: its
    /// topic, the topic of its post, or a park topic of its ticket.
    fn thread_attached(&self, row: &Activation) -> Result<bool, StoreError> {
        self.subject_attached(&row.role, row.subject()?, row.ticket)
    }

    /// Whether a live session is attached to the thread `subject` of `role`
    /// is about.
    fn subject_attached(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<bool, StoreError> {
        let roots: Vec<i64> = match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => vec![id],
            (SubjectKind::Post, Some(id)) => {
                let post = self.post(id)?;
                vec![post.topic.unwrap_or(post.id)]
            }
            (SubjectKind::Park, Some(_)) => match ticket {
                Some(ticket) => {
                    let mut statement = self.conn.prepare(
                        "SELECT id FROM posts WHERE kind = 'park' AND ticket = ?1 AND addressee = ?2",
                    )?;
                    statement
                        .query_map(params![ticket.0, role], |row| row.get(0))?
                        .collect::<Result<_, _>>()?
                }
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        for root in roots {
            if self.attached_live(root)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Attach `role`'s live session to the topic `id` is in (section 8), or,
    /// when it is attached already, renew its heartbeat. Refused, naming
    /// the holder, while another role's heartbeat is fresh, and on a closed
    /// topic. Returns the topic's root id.
    pub fn attach_topic(&self, id: i64, role: &str) -> Result<i64, StoreError> {
        let tx = self.join()?;
        let topic = self.topic(id)?;
        if !topic.open {
            return Err(StoreError::Activation(format!(
                "topic {} is closed",
                topic.root.id
            )));
        }
        if let Some(holder) = self.attached_live(topic.root.id)?
            && holder != role
        {
            return Err(StoreError::Activation(format!(
                "topic {} is attached to {holder}'s session; one session per topic",
                topic.root.id
            )));
        }
        let now = self.now().0;
        self.conn.execute(
            "INSERT INTO topics_attached (topic_id, role, since, heartbeat_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (topic_id) DO UPDATE SET
                 since = CASE WHEN role = excluded.role THEN since ELSE excluded.since END,
                 role = excluded.role, heartbeat_at = excluded.heartbeat_at",
            params![topic.root.id, role, now],
        )?;
        // While attached, nothing starts for the thread: a queued activation
        // of the topic, of a post in it (an owner's note is one) or, for a
        // park topic, of its park is dropped; a running one ends as it would.
        let park = (topic.root.kind == PostKind::Park)
            .then_some(topic.root.ticket)
            .flatten();
        self.conn.execute(
            "DELETE FROM activations
             WHERE state = 'queued' AND (
                 (subject_kind = 'topic' AND subject_id = ?1)
                 OR (subject_kind = 'post'
                     AND CAST(subject_id AS INTEGER) IN
                         (SELECT id FROM posts WHERE id = ?2 OR topic = ?2))
                 OR (subject_kind = 'park' AND ticket = ?3 AND role = ?4))",
            params![
                topic.root.id.to_string(),
                topic.root.id,
                park.map(|ticket| ticket.0),
                topic.root.addressee
            ],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(topic.root.id)
    }

    /// Detach `role`'s session from the topic `id` is in. Refused when
    /// another role holds it.
    pub fn detach_topic(&self, id: i64, role: &str) -> Result<i64, StoreError> {
        let tx = self.join()?;
        let root = self.topic_root(id)?.id;
        let holder: Option<String> = self
            .conn
            .query_row(
                "SELECT role FROM topics_attached WHERE topic_id = ?1",
                [root],
                |row| row.get(0),
            )
            .optional()?;
        match holder {
            Some(holder) if holder != role => {
                return Err(StoreError::Activation(format!(
                    "topic {root} is attached to {holder}, not {role}"
                )));
            }
            _ => {
                self.conn
                    .execute("DELETE FROM topics_attached WHERE topic_id = ?1", [root])?;
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root)
    }

    /// Open a topic with `new` and attach `new.sender`'s session to it, in
    /// one transaction (`yard topic attach --new`).
    pub fn open_attached(&self, new: &super::NewPost) -> Result<Post, StoreError> {
        let tx = self.transaction()?;
        if !new.kind.opens_topic() {
            return Err(StoreError::Activation(format!(
                "a {} post opens no topic: give --kind post, or question to the owner",
                new.kind.word()
            )));
        }
        let post = self.new_post(new)?;
        self.attach_topic(post.id, &new.sender)?;
        tx.commit()?;
        Ok(post)
    }

    /// Closing a topic detaches it. For the caller's transaction.
    pub(super) fn detach_closed(&self, root: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM topics_attached WHERE topic_id = ?1", [root])?;
        Ok(())
    }
}
