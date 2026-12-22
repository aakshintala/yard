//! Activations (`docs/design/roles.md`, sections 3, 5 and 8; ticket R5):
//! the store queues one for each subject event of a role with `activations`
//! on, in the transaction that writes the event; `yardd`'s engine
//! (`crate::activations`) starts and ends them. Which queued ones may start,
//! how one ended and whether it starts again are decided here, from the
//! store, so every rule reads the same rows the writes do.
//!
//! Holds: Activations queued on a subject event in the store call that writes
//! it; topics attached to a session.
//!
//! Edit it for: `yard activation list`, `show`, `cost`, `end`; `yard topic attach`,
//! `detach` (`docs/design/roles.md`, sections 3, 5, 6, 7 and 8).

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::commitments::{CommitmentState, Trigger, YARDD, format_at};
use super::lessons::{Subject, SubjectKind, Wake};
use super::posts::OWNER;
use super::{EventRow, Post, PostKind, Store, StoreError, Ticket, TicketState, parsed, text};
use crate::types::{TicketId, Timestamp};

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

/// What the store needs of a role with `activations` on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activating {
    /// The role's `wake_on` triggers, as written.
    pub wake_on: Vec<String>,
    pub max_parallel: u32,
    pub max_minutes: u64,
    pub max_tokens_per_day: Option<u64>,
    /// The self-improvement run's period in hours; 0 for none (section 4).
    pub improve_every_hours: u64,
    /// `lessons_always_max_bytes`: a lesson change applied at a stand-up's
    /// close is held to it as `yard lesson add` is (section 4).
    pub always_max_bytes: usize,
}

/// A `wake_on` trigger (section 3): a commitment trigger form, or one with
/// `*` for the ticket, or `ticket:*:new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeOn {
    /// `ticket:*:new`.
    NewTicket,
    /// `ticket:*:<closed|merged|parked[:reason]>`: the same event on any
    /// ticket.
    AnyTicket(Trigger),
    /// A commitment trigger form other than `at:` and `topic:`.
    Trigger(Trigger),
}

/// The forms a `wake_on` entry may take, as its refusal lists them.
pub const WAKE_ON_FORMS: &str = "ticket:*:new, ticket:<id|*>:closed, ticket:<id|*>:merged, \
     ticket:<id|*>:parked, ticket:<id|*>:parked:<reason>, post:<kind>, post:<kind>:<ticket>";

impl WakeOn {
    pub fn parse(written: &str) -> Result<WakeOn, String> {
        let bad = || format!("wake_on \"{written}\" is not one of: {WAKE_ON_FORMS}");
        if written == "ticket:*:new" {
            return Ok(WakeOn::NewTicket);
        }
        if let Some(rest) = written.strip_prefix("ticket:*:") {
            // Any ticket: parse it as ticket 1 and match on the event alone.
            return Trigger::parse(&format!("ticket:1:{rest}"))
                .map(WakeOn::AnyTicket)
                .map_err(|_| bad());
        }
        match Trigger::parse(written) {
            Ok(Trigger::At(_) | Trigger::TopicClosed(_)) | Err(_) => Err(bad()),
            Ok(trigger) => Ok(WakeOn::Trigger(trigger)),
        }
    }

    pub(super) fn matches(
        &self,
        role: &str,
        event: Option<&EventRow>,
        post: Option<&Post>,
    ) -> bool {
        match (self, event, post) {
            (WakeOn::AnyTicket(trigger), Some(event), _) => {
                let event = EventRow {
                    ticket: TicketId(1),
                    ..event.clone()
                };
                trigger.matches(&event)
            }
            (WakeOn::Trigger(trigger), Some(event), _) => trigger.matches(event),
            (WakeOn::Trigger(trigger), _, Some(post)) => trigger.matches_post(role, post),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationState {
    Queued,
    Running,
    Ended,
}

/// How an activation ended (section 3, "How an activation ends"; D-169-1, 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Settled,
    Waiting,
    Unsettled,
    Timeout,
    Failed,
    /// `yard activation stop` ended it: not restarted, no alert.
    Stopped,
    /// The harness compacted its session and `restore` did not record it
    /// (section 10): its session is reset and it is restarted once.
    Compacted,
    /// `yardd` found it still running when it started, and its job had
    /// been cut off with no exit recorded (`lost`) by the restart
    /// (D-1114-1): restarted, never counted toward "failed twice".
    Interrupted,
}

impl EndReason {
    /// Whether an activation that ended so is started once more.
    pub fn retried(self) -> bool {
        matches!(
            self,
            EndReason::Unsettled
                | EndReason::Timeout
                | EndReason::Failed
                | EndReason::Compacted
                | EndReason::Interrupted
        )
    }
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

/// An end an activation declared of itself (section 3, "How an activation
/// ends"; D-1156-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Declared {
    /// `settled` or `waiting`.
    pub end: EndReason,
    /// The name it waits on, for `waiting`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// Its `--why` line.
    pub why: String,
    pub at: Timestamp,
    /// The post `yard topic pass` was made on, when the declaration is a
    /// pass (D-1142-1; an alias of `--settled`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post: Option<i64>,
}

/// What `yard activation end` declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declare {
    /// Nothing more is owed on the subject.
    Settled,
    /// The subject waits on this configured role, or the owner.
    WaitingOn(String),
}

/// The longest `--why` line a declaration stores, in bytes after trimming.
pub const DECLARED_WHY_MAX: usize = 300;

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

/// Why the engine ends an activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The job ended: succeeded is `DONE` or `DONE_WITH_CONCERNS`.
    Job { succeeded: bool },
    /// Stopped at `activation_max_minutes`.
    Timeout,
    /// Stopped by `yard activation stop`.
    Stopped,
    /// Stopped because its session was compacted and `restore` did not
    /// record it (section 10).
    Compacted,
    /// Its job was cut off by a restart of `yardd`, which found it still
    /// running when it started (D-1114-1).
    Interrupted,
}

/// What the engine read of the job when it ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ended {
    pub log: Option<String>,
    /// Last stderr line, read by the local activation runner for the host hold.
    pub startup_error: Option<String>,
    /// The job's reported total; None when it reported none.
    pub tokens: Option<u64>,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    /// The job's wall time as its record gives it.
    pub wall_ms: Option<u64>,
    pub cost_usd: Option<f64>,
    /// Whether `cost_usd` is the harness session's total so far (P-467).
    pub cost_per_session: Option<bool>,
    /// The context in tokens the job's newest turn read (section 10).
    pub last_context: Option<u64>,
    /// How many of its owner messages, counted from the last, the session
    /// was not seen to take; None when the job did not say.
    pub owner_unread: Option<u32>,
}

// A cost is read from JSON, which has no NaN.
impl Eq for Ended {}

impl Store {
    fn activating(&self, role: &str) -> Option<&Activating> {
        self.routing.activating.get(role)
    }

    /// Queue an activation of `role` on `subject` unless one of the role's is
    /// queued or running on it: that one is marked `again` instead, so a new
    /// event that came while it ran is not lost (section 5). Returns the new
    /// row's id. A `post` and a `topic` subject with one id are one subject:
    /// a topic's root is both. For the caller's transaction.
    pub(super) fn queue_activation(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        uncapped: bool,
        started_by: &str,
    ) -> Result<Option<i64>, StoreError> {
        let (kind, id) = (text(&subject.kind)?, subject.written_id());
        let live: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT id, state FROM activations
                 WHERE role = ?1 AND subject_id IS ?3
                   AND (subject_kind = ?2
                        OR (subject_kind IN ('post', 'topic') AND ?2 IN ('post', 'topic')))
                   AND state IN ('queued', 'running')
                 ORDER BY id LIMIT 1",
                params![role, kind, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((live, state)) = live {
            if state == "running" {
                self.conn
                    .execute("UPDATE activations SET again = 1 WHERE id = ?1", [live])?;
            }
            if uncapped {
                self.conn.execute(
                    "UPDATE activations SET uncapped = 1 WHERE id = ?1 AND state = 'queued'",
                    [live],
                )?;
            }
            return Ok(None);
        }
        self.insert_activation(role, subject, ticket, uncapped, started_by, None)
            .map(Some)
    }

    pub(super) fn insert_activation(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        uncapped: bool,
        started_by: &str,
        retry_of: Option<i64>,
    ) -> Result<i64, StoreError> {
        let id: i64 = self.conn.query_row(
            "INSERT INTO activations
                 (role, subject_kind, subject_id, ticket, state, queued_at, uncapped, started_by, retry_of)
             VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6, ?7, ?8) RETURNING id",
            params![
                role,
                text(&subject.kind)?,
                subject.written_id(),
                ticket.map(|ticket| ticket.0),
                self.now().0,
                uncapped,
                started_by,
                retry_of
            ],
            |row| row.get(0),
        )?;
        // Its session, by the table of section 10, in the same transaction.
        self.assign_session(id, role, subject, ticket)?;
        Ok(id)
    }

    /// Queue the activations `post` starts (section 3): a `post` subject
    /// for a `post` from `owner`, or an `alert` or `decision` outside a
    /// topic, addressed to the role, and for an `answer` or `decision` from
    /// `owner` to the role in a topic too; a `topic` subject for each role
    /// subscribed to its topic but its writer, unless a live session is
    /// attached to it; the park subject for a post in a parked ticket's
    /// park topic (D-169-1, 4); and a `due` subject for a `wake_on` match.
    /// For the caller's transaction.
    pub(super) fn activate_on_post(&self, post: &Post) -> Result<(), StoreError> {
        if self.routing.activating.is_empty()
            || matches!(post.kind, PostKind::Event | PostKind::Due | PostKind::Park)
                && post.topic.is_none()
        {
            return Ok(());
        }
        // A stand-up's topic starts only what the stand-up starts (section
        // 4): its roles once each, then the chair, and an objection's one
        // exchange.
        if let Some(root) = post.topic
            && self.standup_of_topic(root)?.is_some()
        {
            return Ok(());
        }
        if post.sender == YARDD
            && let Some(root) = post.topic
            && self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM alert_delivery WHERE post = ?1)",
                [root],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(());
        }
        if post.sender == YARDD
            && post.kind == PostKind::Alert
            && self.activating(&post.addressee).is_some()
            && post.topic.is_none()
        {
            self.track_alert_delivery(post.id, &post.addressee)?;
            return Ok(());
        }
        let subject = |kind| Subject::of(kind, Some(post.id));
        // A role with no daily budget is started only by the owner's post.
        let startable = |role: &str| {
            self.activating(role).is_some()
                && (post.sender == OWNER
                    || !self.routing.unbudgeted.iter().any(|name| name == role))
        };
        let addressed = startable(&post.addressee) && post.sender != post.addressee;
        // A post addressed to a role that starts it as a `post` subject is
        // one activation of it: its `wake_on` match adds none.
        let owner_note = post.kind == PostKind::Post && post.sender == OWNER;
        // The owner's answer or decision to a role starts it in a topic too:
        // an answer is in the question's topic, which it settles, so the
        // topic would start nothing for it (t-1153).
        let owner_reply =
            post.sender == OWNER && matches!(post.kind, PostKind::Answer | PostKind::Decision);
        let starts_addressee = addressed
            && (owner_reply
                || post.topic.is_none()
                    && (owner_note || matches!(post.kind, PostKind::Alert | PostKind::Decision)));
        self.wake_on_post(post, starts_addressee.then_some(post.addressee.as_str()))?;
        // The role an owner's note started as a `post` subject: its topic
        // starts nothing more for it, but still starts each role the note
        // tags, who owe a reply too.
        let mut started: Option<&str> = None;
        // While a live session is attached to the thread, nothing starts
        // for it, an owner's answer included (section 8).
        let attached = match post.topic {
            Some(root) => self.attached_live(root)?.is_some(),
            None => false,
        };
        if post.topic.is_some() && starts_addressee && !attached {
            self.queue_activation(
                &post.addressee,
                subject(SubjectKind::Post),
                post.ticket,
                true,
                YARDD,
            )?;
            started = Some(&post.addressee);
        }
        if post.topic.is_none() {
            // A press of a button, and `yardd`'s item for a reaction, are
            // `post`s that start no thread.
            let root = post.kind.opens_topic() && self.is_root(post)?;
            if starts_addressee {
                self.queue_activation(
                    &post.addressee,
                    subject(SubjectKind::Post),
                    post.ticket,
                    owner_note,
                    YARDD,
                )?;
                if !(owner_note && root) {
                    return Ok(());
                }
                started = Some(&post.addressee);
            } else if !root {
                return Ok(());
            }
        }
        let topic = self.topic(post.id)?;
        if post.kind == PostKind::Event {
            return Ok(());
        }
        // A settled thread still wakes its subscribers for a later post: a
        // reply that tags or follows a role is a new ask of it, busy or
        // idle (a busy role's running activation is marked to go again).
        // A settled park starts nothing (t-1153).
        if !topic.open && topic.root.kind == PostKind::Park {
            return Ok(());
        }
        // While a live session is attached, nothing starts for the topic,
        // a park's included (section 8).
        if self.attached_live(topic.root.id)?.is_some() {
            return Ok(());
        }
        if topic.root.kind == PostKind::Park {
            return self.activate_in_park(&topic.root, post);
        }
        let all = topic.root.id == post.id && post.addressee == "all";
        let extra =
            (self.routing.starting.iter()).filter(|role| all && !topic.subscribers.contains(role));
        for role in topic.subscribers.iter().chain(extra) {
            if *role != post.sender && started != Some(role.as_str()) && startable(role) {
                self.queue_activation(
                    role,
                    Subject::of(SubjectKind::Topic, Some(topic.root.id)),
                    topic.root.ticket,
                    post.sender == OWNER && self.is_standing_topic(topic.root.id)?,
                    YARDD,
                )?;
            }
        }
        Ok(())
    }

    /// A post in a park topic: an event on the park subject while the
    /// ticket is parked, for the taker, from anyone but the taker and
    /// `yardd`. The topic itself starts nothing.
    fn activate_in_park(&self, root: &Post, post: &Post) -> Result<(), StoreError> {
        let taker = &root.addressee;
        let Some(ticket) = root.ticket else {
            return Ok(());
        };
        if post.id == root.id
            || post.sender == *taker
            || post.sender == YARDD
            || self.activating(taker).is_none()
        {
            return Ok(());
        }
        let parked: Option<i64> = self.conn.query_row(
            "SELECT MAX(seq) FROM events
             WHERE ticket_id = ?1 AND name IN ('parked', 'spend.stopped')",
            [ticket.0],
            |row| row.get(0),
        )?;
        if let Some(seq) = parked
            && self.parked(ticket)?
        {
            self.queue_activation(
                taker,
                Subject::of(SubjectKind::Park, Some(seq)),
                Some(ticket),
                false,
                YARDD,
            )?;
        }
        Ok(())
    }

    fn wake_on_post(&self, post: &Post, started: Option<&str>) -> Result<(), StoreError> {
        for (role, activating) in &self.routing.activating {
            if post.sender == *role || started == Some(role.as_str()) {
                continue;
            }
            let woken = activating.wake_on.iter().any(|written| {
                WakeOn::parse(written).is_ok_and(|wake| wake.matches(role, None, Some(post)))
            });
            if woken {
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(post.id),
                    wake: Some(Wake::Post),
                };
                self.queue_activation(role, subject, post.ticket, false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Queue the activations `event` starts: a `park` subject for the
    /// park's taker on `parked` or `spend.stopped`, and a `due` subject for a `wake_on`
    /// match. For the caller's transaction.
    pub(super) fn activate_on_event(&self, event: &EventRow) -> Result<(), StoreError> {
        if self.routing.activating.is_empty() {
            return Ok(());
        }
        if super::parks::is_stop_event(&event.name)
            && let Some(taker) = event.payload["for"].as_str()
            && self.activating(taker).is_some()
        {
            self.queue_activation(
                taker,
                Subject::of(SubjectKind::Park, Some(event.seq)),
                Some(event.ticket),
                false,
                YARDD,
            )?;
        }
        // A park moved to a role: its notice is no thread's post, so the
        // move wakes the new taker, on the stop it now holds.
        if event.name == super::parks::PARK_MOVED
            && let Some(taker) = event.payload["to"].as_str()
            && self.activating(taker).is_some()
        {
            let stop: Option<i64> = self.conn.query_row(
                "SELECT MAX(seq) FROM events
                 WHERE ticket_id = ?1 AND name IN ('parked', 'spend.stopped')",
                [event.ticket.0],
                |row| row.get(0),
            )?;
            if let Some(seq) = stop {
                self.queue_activation(
                    taker,
                    Subject::of(SubjectKind::Park, Some(seq)),
                    Some(event.ticket),
                    false,
                    YARDD,
                )?;
            }
        }
        for (role, activating) in &self.routing.activating {
            let woken = activating.wake_on.iter().any(|written| {
                WakeOn::parse(written).is_ok_and(|wake| wake.matches(role, Some(event), None))
            });
            if woken {
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(event.seq),
                    wake: Some(Wake::Event),
                };
                self.queue_activation(role, subject, Some(event.ticket), false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Queue a `due` subject for each role whose `wake_on` holds
    /// `ticket:*:new`. For the caller's transaction.
    pub(super) fn activate_on_new_ticket(&self, ticket: &Ticket) -> Result<(), StoreError> {
        for (role, activating) in &self.routing.activating {
            if activating
                .wake_on
                .iter()
                .any(|written| written == "ticket:*:new")
            {
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(ticket.id.0),
                    wake: Some(Wake::Ticket),
                };
                self.queue_activation(role, subject, Some(ticket.id), false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Queue the `due` activation a fired commitment starts. For the
    /// caller's transaction.
    pub(super) fn activate_on_fire(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<(), StoreError> {
        if self.activating(role).is_some() {
            self.queue_activation(role, subject, ticket, false, YARDD)?;
        }
        Ok(())
    }

    /// The park topic of the park `event` belongs to: the first `park` post
    /// on its ticket at or after the run of stops with its reason began,
    /// when that post opened a thread. A park writes its notice in no thread
    /// (console-api.md, "A stop's notice"), so only a park of old has one.
    /// The same reason again keeps the topic it opened (parks.md), so the
    /// topic may be older than `event`.
    pub fn park_topic(&self, event: &EventRow) -> Result<Option<i64>, StoreError> {
        let since = match super::parks::stop_reason(&event.name, &event.payload) {
            Some(reason) => {
                let events = self.events(event.ticket)?;
                super::parks::run_since(&events, event, &reason)
            }
            None => event.at,
        };
        let first: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM posts WHERE kind = 'park' AND ticket = ?1 AND at >= ?2
                 ORDER BY id LIMIT 1",
                params![event.ticket.0, since.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(match first {
            Some(id) => self
                .conn
                .query_row(
                    "SELECT root FROM topic_roots WHERE root = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?,
            None => None,
        })
    }

    /// The ticket and text of the record a `wake_on` trigger matched.
    pub fn woken_by(&self, subject: Subject) -> Result<(Option<TicketId>, String), StoreError> {
        let id = subject
            .id
            .ok_or_else(|| StoreError::BadSubject(subject.to_string()))?;
        match subject.wake {
            Some(Wake::Event) => {
                let event: Option<(i64, String, String)> = self
                    .conn
                    .query_row(
                        "SELECT ticket_id, name, payload FROM events WHERE seq = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let (ticket, name, payload) =
                    event.ok_or_else(|| StoreError::BadSubject(subject.to_string()))?;
                Ok((
                    Some(TicketId(ticket)),
                    format!("event E-{id} on t-{ticket}: {name} {payload}"),
                ))
            }
            Some(Wake::Post) => {
                let post = self.post(id)?;
                Ok((post.ticket, post.brief_body().into_owned()))
            }
            Some(Wake::Ticket) => {
                let ticket = self.ticket(TicketId(id))?;
                Ok((
                    Some(ticket.id),
                    format!(
                        "new ticket {}: {}\n{}",
                        ticket.id, ticket.title, ticket.body
                    ),
                ))
            }
            Some(Wake::Fire) => {
                let post = self.post(id)?;
                Ok((post.ticket, post.body))
            }
            None => Err(StoreError::BadSubject(subject.to_string())),
        }
    }

    /// The ticket of `subject` (section 3's table).
    pub fn subject_ticket(&self, subject: Subject) -> Result<Option<TicketId>, StoreError> {
        let bad = || StoreError::BadSubject(subject.to_string());
        Ok(match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => self.topic(id)?.root.ticket,
            (SubjectKind::Post, Some(id)) => self.post(id)?.ticket,
            (SubjectKind::Park, Some(seq)) => Some(TicketId(
                self.event_ticket(seq)?
                    .ok_or(StoreError::NoParkEvent(seq))?,
            )),
            (SubjectKind::Due, Some(_)) if subject.wake.is_some() => self.woken_by(subject)?.0,
            (SubjectKind::Due, Some(id)) => {
                let commitment = self.commitment(id)?;
                self.commitment_ticket(&commitment)?
            }
            (SubjectKind::Alerts, Some(_)) | (SubjectKind::Improve, None) => None,
            // A status note is about a repo, not a ticket (t-1181).
            (SubjectKind::Status, Some(id)) => {
                self.status_note(id)?;
                None
            }
            _ => return Err(bad()),
        })
    }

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

    /// `yard activation end` (section 3; D-1156-1): running activation `id`
    /// declares its own end, with a one-line `why`. The last declaration
    /// stands. `--settled` is refused, saying what is open, while the store
    /// holds the subject open: a park still parked, an unanswered alert
    /// whose cause yardd closes, another alert not ended, or a commitment
    /// not done or dropped; an improve run settles by its report.
    /// `--waiting-on` names a configured role or the owner.
    pub fn declare_activation_end(
        &self,
        id: i64,
        declare: &Declare,
        why: &str,
    ) -> Result<Activation, StoreError> {
        let refused = |why: String| Err(StoreError::Activation(why));
        let why = why.trim();
        if why.is_empty() {
            return refused("--why is empty: say in one line why".to_string());
        }
        if why.contains(['\n', '\r']) {
            return refused("--why is more than one line".to_string());
        }
        if why.len() > DECLARED_WHY_MAX {
            return refused(format!("--why is over {DECLARED_WHY_MAX} bytes"));
        }
        let tx = self.transaction()?;
        let row = self.activation(id)?;
        if row.state != ActivationState::Running {
            return refused(format!("A-{id} is not running"));
        }
        let subject = row.subject()?;
        let (end, on) = match declare {
            Declare::Settled => {
                if subject.kind == SubjectKind::Improve {
                    return refused(
                        "an improve run settles by its report: write it with the command your \
                         brief names"
                            .to_string(),
                    );
                }
                if let Some(open) = self.held_open(&row, subject)? {
                    return refused(open);
                }
                (EndReason::Settled, None)
            }
            Declare::WaitingOn(name) => {
                if name != OWNER && !self.routing.roles.iter().any(|role| role == name) {
                    return refused(format!("{name} is neither a configured role nor the owner"));
                }
                (EndReason::Waiting, Some(name.clone()))
            }
        };
        self.write_declaration(id, end, on.as_deref(), why, None)?;
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The one write of a declared end, for `yard activation end` and its
    /// alias `yard topic pass` (`pass` is the post it was made on). The
    /// last declaration replaces the one before it, pass included.
    pub(super) fn write_declaration(
        &self,
        id: i64,
        end: EndReason,
        on: Option<&str>,
        why: &str,
        pass: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET declared = ?2, declared_on = ?3, declared_why = ?4,
                 declared_at = ?5, pass_post = ?6,
                 wait_ticket = NULL, wait_why = NULL
             WHERE id = ?1",
            params![id, text(&end)?, on, why, self.now().0, pass],
        )?;
        Ok(())
    }

    /// What the store still holds open on `row`'s subject, which settles by
    /// its own command, worded for a refused `--settled`; None when the
    /// subject is a post or thread the store cannot judge (D-1156-1, 2).
    pub(super) fn held_open(
        &self,
        row: &Activation,
        subject: Subject,
    ) -> Result<Option<String>, StoreError> {
        let Some(id) = subject.id else {
            return Ok(None);
        };
        if self.subject_is_alert(subject)? {
            let post = self.post(id)?;
            let root = post.topic.unwrap_or(id);
            let alert = self.alert_of_post(root)?;
            let open = match &alert {
                Some(alert) => alert.ended_at.is_none(),
                None => self.topic(root)?.open,
            };
            if !open {
                return Ok(None);
            }
            let root_post = self.post(root)?;
            if root_post.addressee != row.role {
                return Ok(Some(format!(
                    "the alert #{root} is still open: it is addressed to {}, not {}; ask its recipient to deal with it",
                    root_post.addressee, row.role
                )));
            }
            match self.check_alert_close(&root_post, &row.role) {
                Err(StoreError::Board(_)) => {
                    if self.alert_delivery_answered(root)? {
                        return Ok(None);
                    }
                    return Ok(Some(format!(
                        "the alert #{root} is still open: reply with yard post --reply-to {root}, then end again"
                    )));
                }
                Err(err) => return Err(err),
                Ok(()) => {}
            }
            let hand = alert.as_ref().is_some_and(|alert| alert.owner.is_none());
            return Ok(Some(if hand {
                format!(
                    "the alert #{root} is still open: close it with yard resolve {root} --by {}, or hand it on with yard alert hand {root} --why <why>",
                    row.role
                )
            } else {
                format!(
                    "the alert #{root} is still open: close it with yard resolve {root} --by {}",
                    row.role
                )
            }));
        }
        Ok(match subject.kind {
            SubjectKind::Alerts => (!self.current_alert_batch_members(id)?.is_empty())
                .then(|| "the alert batch still has current unanswered alerts".to_string()),
            SubjectKind::Park => match row.ticket {
                Some(ticket) if self.park_still_parked(ticket, id)? => Some(format!(
                    "{ticket}'s park is still open: unpark it, answer it, or close the ticket"
                )),
                _ => None,
            },
            SubjectKind::Due => {
                // A plain due subject is the commitment itself; a repeating
                // trigger's fire is its due post, which opens with the
                // commitment's name.
                let commitment = match subject.wake {
                    None => Some(self.commitment(id)?),
                    Some(Wake::Fire) => self.fire_commitment(id)?,
                    Some(_) => None,
                };
                commitment.and_then(|commitment| {
                    matches!(
                        commitment.state,
                        CommitmentState::Open | CommitmentState::Fired
                    )
                    .then(|| {
                        format!(
                            "commitment {} is still open: mark it done or drop it with yard \
                             commitment",
                            commitment.name()
                        )
                    })
                })
            }
            _ => None,
        })
    }

    /// The commitment a fire's due post `post` is about: its body names it
    /// after the headline, `C-<id>: <text>`.
    fn fire_commitment(&self, post: i64) -> Result<Option<super::Commitment>, StoreError> {
        let body = self.post(post)?.body;
        let id = body
            .split("\n\nC-")
            .nth(1)
            .map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .and_then(|digits| digits.parse::<i64>().ok());
        match id {
            Some(id) => Ok(Some(self.commitment(id)?)),
            None => Ok(None),
        }
    }

    /// End a running activation, or a queued one whose start failed: record its end reason, read from the
    /// store, and what its job reported, in one transaction. An
    /// `unsettled`, `timeout` or `failed` end queues one restart (a
    /// `timeout` or `failed` one's resumes its session when it may,
    /// `crate::activations`); a second in a row alerts `owner` instead. A `stopped` end starts
    /// nothing. Another end with a new event on the subject while it ran
    /// queues a new activation.
    pub fn end_activation(
        &self,
        id: i64,
        exit: Exit,
        ended: &Ended,
    ) -> Result<Activation, StoreError> {
        let tx = self.transaction()?;
        // A post still on its way when the session ended was not read in
        // it: it starts the activation again as it would have
        // (`docs/design/harness.md` section 2).
        if self.activation(id)?.state != ActivationState::Ended {
            self.end_pending_sends(id)?;
        }
        let row = self.activation(id)?;
        if row.state == ActivationState::Ended {
            return Err(StoreError::Activation(format!("A-{id} has already ended")));
        }
        let reason = match exit {
            Exit::Stopped => EndReason::Stopped,
            Exit::Timeout => EndReason::Timeout,
            Exit::Compacted => EndReason::Compacted,
            Exit::Interrupted => EndReason::Interrupted,
            Exit::Job { succeeded } => self.end_reason(&row, succeeded)?,
        };
        self.activation_host_ended(reason, ended)?;
        let now = self.now();
        let figure = |value: Option<u64>| value.map(|value| value as i64);
        self.conn.execute(
            "UPDATE activations SET state = 'ended', end_reason = ?2, ended_at = ?3, log = ?4,
                 tokens = ?5, usage_unknown = ?6, tokens_in = ?7, tokens_out = ?8,
                 cache_read = ?9, cache_write = ?10, wall_ms = ?11, cost_usd = ?12,
                 cost_per_session = ?13, last_context = ?14
             WHERE id = ?1",
            params![
                id,
                text(&reason)?,
                now.0,
                ended.log,
                figure(ended.tokens),
                ended.tokens.is_none(),
                figure(ended.tokens_in),
                figure(ended.tokens_out),
                figure(ended.cache_read),
                figure(ended.cache_write),
                figure(ended.wall_ms),
                ended.cost_usd,
                ended.cost_per_session,
                figure(ended.last_context),
            ],
        )?;
        // A model answers only once it has every message it was started with,
        // so a run that used tokens or ended well took them all. Of any
        // other that did not say, none is known to be read.
        let answered = matches!(exit, Exit::Job { succeeded: true })
            || ended
                .tokens
                .or(row.tokens.map(|n| n.max(0) as u64))
                .is_some_and(|tokens| tokens > 0);
        match ended.owner_unread {
            None if answered => {}
            unread => self.end_owner_messages(id, unread)?,
        }
        self.revoke_activation_tokens(id)?;
        let run = crate::session_age::TranscriptSize::of_run(
            ended.last_context,
            ended
                .log
                .as_deref()
                .and_then(crate::session_age::transcript_bytes),
        );
        self.session_ended(row.session_id, now, run, row.resumed)?;
        let subject = row.subject()?;
        // A role that runs well again ends its failed-twice alerts
        // (console-api.md, Alerts a role acts on).
        if matches!(reason, EndReason::Settled | EndReason::Waiting) {
            self.end_failing(&row.role)?;
        }
        // A compacted session lost its state: the subject starts again
        // fresh, and the role is told what the activation wrote (section 10).
        let writes = match reason {
            EndReason::Compacted => {
                if let Some(session) = row.session_id {
                    self.conn.execute(
                        "UPDATE sessions SET job = NULL, reset_at = ?2, reset_by = ?3,
                             reset_why = ?4
                         WHERE id = ?1",
                        params![
                            session,
                            now.0,
                            YARDD,
                            format!("A-{id} was compacted without its state put back")
                        ],
                    )?;
                }
                Some(self.activation_writes(id)?)
            }
            _ => None,
        };
        if subject.kind == SubjectKind::Alerts {
            if let Some(writes) = &writes {
                let (card, more) = super::alerts::writes_list::compacted_card(
                    &row.role,
                    id,
                    self.subject_words(subject, row.ticket)?,
                    writes,
                );
                let post = self.write_card(PostKind::Alert, &row.role, row.ticket, None, &card)?;
                self.continue_card(&post, &more)?;
            }
            self.end_alert_batch(subject.id.unwrap_or_default())?;
            let row = self.activation(id)?;
            tx.commit()?;
            return Ok(row);
        }
        // While a live session is attached to its thread, nothing starts
        // for it: no restart and no follow-up (section 8).
        let attached = self.thread_attached(&row)?;
        // An event came while it ran: whatever it ended as, it starts a
        // fresh one (section 5). A stop dropped the ones before it.
        let mut follow_up = row.again;
        // Its ticket or subject is over, or is itself a failure alert: a
        // failed end alerts no one and restarts nothing (D-1075-1).
        let over = reason.retried() && self.subject_settled(&row, subject)?;
        if over {
            follow_up = false;
        } else if reason.retried() {
            // A restart of a resume that failed is the activation's first
            // fresh start, not a second try: it gets its own restart. The
            // resume of an `unsettled` end is that end's one restart, so a
            // failure of it starts fresh and the fresh start's end is the
            // second in a row. An interrupted activation is skipped in the
            // count: it is no failure, and does not reset it either
            // (D-1114-1, 3).
            let failed_resume = row.resumed && reason == EndReason::Failed;
            let second_try = reason != EndReason::Interrupted && !failed_resume && {
                let mut earlier = row.retry_of;
                loop {
                    let Some(id) = earlier else {
                        break false;
                    };
                    let earlier_row = self.activation(id)?;
                    if earlier_row.end_reason == Some(EndReason::Interrupted) {
                        earlier = earlier_row.retry_of;
                        continue;
                    }
                    // A failed resume is the free one unless it resumed an
                    // unsettled end: its predecessor, past any interrupted
                    // one, is then a restart, not the first try.
                    let mut before = earlier_row.retry_of;
                    while let Some(id) = before {
                        let row = self.activation(id)?;
                        if row.end_reason != Some(EndReason::Interrupted) {
                            break;
                        }
                        before = row.retry_of;
                    }
                    break !(earlier_row.resumed
                        && earlier_row.end_reason == Some(EndReason::Failed)
                        && before.is_none());
                }
            };
            match second_try {
                // A failure alert's own activation alerts no one, however
                // it ends twice, and restarts no more (D-1075-1, 4).
                true if self.subject_is_alert(subject)? => {}
                true => self.failed_twice(&row, subject, reason, writes.as_deref())?,
                false => {
                    if let Some(writes) = &writes {
                        let (card, more) = super::alerts::writes_list::compacted_card(
                            &row.role,
                            id,
                            self.subject_words(subject, row.ticket)?,
                            writes,
                        );
                        let post =
                            self.write_card(PostKind::Alert, &row.role, row.ticket, None, &card)?;
                        // A list too long for the detail goes on in the
                        // alert's topic, before the end is recorded (D-527-1).
                        self.continue_card(&post, &more)?;
                    }
                    if !attached {
                        let retry = self.insert_activation(
                            &row.role,
                            subject,
                            row.ticket,
                            row.uncapped,
                            YARDD,
                            Some(id),
                        )?;
                        // A restart is of the same stand-up (section 4).
                        if let Some(standup) = row.standup {
                            self.set_standup(retry, standup)?;
                        }
                    }
                    // The restart reads the new event too.
                    follow_up = false;
                }
            }
        }
        if follow_up && !attached {
            let next =
                self.insert_activation(&row.role, subject, row.ticket, false, YARDD, None)?;
            if let Some(standup) = row.standup {
                self.set_standup(next, standup)?;
            }
        }
        // A run's lesson changes with no stand-up, and an objection's
        // exchange (section 4).
        self.standup_activation_ended(&row)?;
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// `row` ended badly twice: raise its role's failed-twice alert, or add
    /// its work to the one open (console-api.md, Alerts a role acts on).
    fn failed_twice(
        &self,
        row: &Activation,
        subject: Subject,
        reason: EndReason,
        writes: Option<&[String]>,
    ) -> Result<(), StoreError> {
        let id = row.id;
        let reason = text(&reason)?;
        let doing = self.subject_words(subject, row.ticket)?;
        let work = self.alert_work_of(subject, row.ticket)?;
        if let Some(alert) = self.failing_alert(&row.role)? {
            let doing: String = doing
                .iter()
                .map(|part| match part {
                    super::cards::Part::Words(text) | super::cards::Part::Fill(text) => {
                        text.as_str()
                    }
                })
                .collect();
            let mut line = format!(
                "Also failed twice on {doing}, not restarted: it ended {} both times.",
                super::cards::ended_words(&reason)
            );
            if let Some(writes) = writes {
                line.push_str(&format!("\nA-{id} wrote:\n{}", writes.join("\n")));
            }
            return self.add_failed_work(&alert, &work, &line);
        }
        let looker = self
            .routing
            .yardd_replies_to
            .clone()
            .unwrap_or_else(|| self.routing.unknown_filer.clone());
        let mut card = super::cards::failed_twice_card(&row.role, doing, &reason, &looker);
        card.detail = Some(format!(
            "activation A-{id} of {} on {subject} ended {reason} twice in a row",
            row.role
        ));
        // The last stop of a compacted chain: one alert carries both the
        // failure and the writes (D-207-1).
        let mut more = Vec::new();
        if let Some(writes) = writes {
            card.evidence
                .push(super::alerts::writes_list::writes_evidence(id, writes));
            let held = card.detail.as_ref().map_or(0, |detail| detail.len() + 2);
            let room = super::cards::POST_MAX_BYTES.saturating_sub(card.held_len() + held);
            if let (Some(detail), Some(list)) = (
                &mut card.detail,
                super::alerts::writes_list::writes_detail(id, writes, room),
            ) {
                detail.push_str(&format!("\n\n{}", list.detail));
                more = list.more;
            }
        }
        let key = failed_key(&row.role, subject, row.ticket);
        let post = self.raise_alert(super::alerts::Raise {
            kind: super::alerts::AlertKind::ActivationFailed,
            key: key.clone(),
            card,
            ticket: row.ticket,
            subject: Some(row.role.clone()),
            away: None,
        })?;
        // A list too long for the detail goes on in the alert's topic, and
        // in each copy's (D-527-1).
        if let Some(post) = post {
            if let Some(alert) = self.open_alert(&key)? {
                self.count_first_work(alert.id, &work)?;
            }
            self.continue_card(&post, &more)?;
            for copy in self.alert_copies(&key)? {
                self.continue_card(&self.post(copy)?, &more)?;
            }
        }
        Ok(())
    }

    /// Whether the work of `row` is over (D-1075-1): its ticket is closed,
    /// or its subject is closed or answered. A failed end of it raises no
    /// alert and restarts nothing.
    fn subject_settled(&self, row: &Activation, subject: Subject) -> Result<bool, StoreError> {
        if let Some(ticket) = row.ticket
            && self.ticket(ticket)?.state == TicketState::Closed
        {
            return Ok(true);
        }
        let Some(id) = subject.id else {
            return Ok(false);
        };
        Ok(match subject.kind {
            SubjectKind::Topic | SubjectKind::Post => {
                let post = self.post(id)?;
                let root = post.topic.unwrap_or(id);
                let yardd_alert = subject.kind == SubjectKind::Post
                    && post.kind == PostKind::Alert
                    && post.sender == YARDD
                    && post.addressee == row.role;
                self.refuse_settled(root).is_err()
                    || (!yardd_alert
                        && self.conn.query_row(
                            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = ?1 AND id > ?2
                                        AND (reply_to = ?2 OR topic = ?2))",
                            params![row.role, id],
                            |row| row.get(0),
                        )?)
            }
            SubjectKind::Park => match row.ticket {
                Some(ticket) => self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND seq > ?2
                                    AND name IN ('unparked', 'close.requested'))",
                    params![ticket.0, id],
                    |row| row.get(0),
                )?,
                None => false,
            },
            SubjectKind::Due if subject.wake.is_none() => matches!(
                self.commitment(id)?.state,
                CommitmentState::Done | CommitmentState::Dropped
            ),
            SubjectKind::Alerts => self.current_alert_batch_members(id)?.is_empty(),
            SubjectKind::Due | SubjectKind::Improve | SubjectKind::Status => false,
        })
    }

    /// Whether `subject` is a failure alert, or a thread of one: no alert
    /// is raised about an alert (D-1075-1, 4).
    fn subject_is_alert(&self, subject: Subject) -> Result<bool, StoreError> {
        let Some(id) = subject.id else {
            return Ok(false);
        };
        Ok(match (subject.kind, subject.wake) {
            (SubjectKind::Topic | SubjectKind::Post, _) | (SubjectKind::Due, Some(Wake::Post)) => {
                let post = self.post(id)?;
                post.kind == PostKind::Alert
                    || self.post(post.topic.unwrap_or(id))?.kind == PostKind::Alert
            }
            _ => false,
        })
    }

    /// Section 3's end reason of a job that exited.
    fn end_reason(&self, row: &Activation, succeeded: bool) -> Result<EndReason, StoreError> {
        let subject = row.subject()?;
        // The role declared its end with `yard activation end`: on a clean
        // exit the last declaration stands, whatever it wrote after it
        // (D-1156-1, 2). `--settled` was refused while the store still held
        // the subject open.
        if succeeded && let Some(declared) = &row.declared {
            return Ok(declared.end);
        }
        // A repeating commitment stays open through its fires: a clean exit
        // settles the fire, any other ends it `failed` (section 3).
        if subject.kind == SubjectKind::Due && subject.wake == Some(Wake::Fire) {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Failed,
            });
        }
        // A stand-up activation replies only when it has something: ending
        // with no write is the usual end, so a clean exit settles it
        // (section 4).
        if row.standup.is_some() && subject.kind == SubjectKind::Topic {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Failed,
            });
        }
        // A status note posts only when the owner has something to read:
        // ending with no post is a settled end, so a clean exit settles it
        // (section 3, "The status note"; t-1181).
        if subject.kind == SubjectKind::Status {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Failed,
            });
        }
        let wake = subject.kind == SubjectKind::Due && subject.wake.is_some();
        // A `wake_on` match has nothing to settle: a clean exit settles it,
        // any other is `unsettled` (D-169-1, 5).
        // A self-improvement run settles by posting its report, the next
        // run's input (section 4); a clean exit with none is `unsettled`, and
        // any other exit is `failed`, whatever it posted first: a failed run
        // is not the last run (D-173-1, 5).
        if subject.kind == SubjectKind::Improve {
            if !succeeded {
                return Ok(EndReason::Failed);
            }
            return Ok(match self.improve_reported(row.id)? {
                true => EndReason::Settled,
                false => EndReason::Unsettled,
            });
        }
        if wake {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Unsettled,
            });
        }
        if !succeeded {
            return Ok(EndReason::Failed);
        }
        let id = subject.id.unwrap_or_default();
        // A repeating commitment stays open through its fires: a clean exit
        // settles the fire (section 3).
        if subject.kind == SubjectKind::Due && self.commitment(id)?.repeat {
            return Ok(EndReason::Settled);
        }
        let settled = match subject.kind {
            SubjectKind::Topic => {
                let topic = self.topic(id)?;
                if topic.waits_on_other(&row.role) {
                    return Ok(EndReason::Waiting);
                }
                !topic.open
            }
            // A post nobody can reply to (no topic, not a root: a notice)
            // settles on the clean exit; any other, on the role's reply, or
            // once its thread is resolved: an alert whose cause ended, as a
            // second review's on the head's approval (t-1158).
            SubjectKind::Post
                if matches!(
                    self.refuse_settled(self.post(id)?.topic.unwrap_or(id)),
                    Err(StoreError::Settled(_))
                ) =>
            {
                true
            }
            SubjectKind::Post
                if {
                    let post = self.post(id)?;
                    post.kind == PostKind::Alert
                        && post.sender == YARDD
                        && post.addressee == row.role
                } =>
            {
                return Ok(EndReason::Unsettled);
            }
            SubjectKind::Post => self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = ?1 AND id > ?2
                                AND (reply_to = ?2 OR topic = ?2))
                     OR EXISTS (SELECT 1 FROM posts p WHERE p.id = ?2 AND p.topic IS NULL
                                AND p.id NOT IN (SELECT root FROM topic_roots))",
                params![row.role, id],
                |row| row.get(0),
            )?,
            SubjectKind::Park => {
                let ticket = row.ticket.ok_or(StoreError::NoParkEvent(id))?;
                let parked = self.park_still_parked(ticket, id)?;
                // `yard activation end --waiting-on <ticket>`: the park
                // stays parked until that ticket merges or closes, whose
                // merge or close wakes the role on it again (D-1174-1).
                if parked && row.wait.is_some() {
                    return Ok(EndReason::Waiting);
                }
                !parked
            }
            SubjectKind::Due => matches!(
                self.commitment(id)?.state,
                CommitmentState::Done | CommitmentState::Dropped
            ),
            SubjectKind::Alerts => self.current_alert_batch_members(id)?.is_empty(),
            SubjectKind::Improve | SubjectKind::Status => true,
        };
        if !settled && (self.awaits_opened_topic(row)? || self.awaits_its_writes(row)?) {
            return Ok(EndReason::Waiting);
        }
        Ok(match settled {
            true => EndReason::Settled,
            false => EndReason::Unsettled,
        })
    }

    /// Whether `row` opened a topic on its own ticket while it ran, and
    /// another role owes the next post in it (section 3, `waiting`).
    fn awaits_opened_topic(&self, row: &Activation) -> Result<bool, StoreError> {
        let (Some(ticket), Some(started)) = (row.ticket, row.started_at) else {
            return Ok(false);
        };
        let mut statement = self.conn.prepare(
            "SELECT id FROM posts
             WHERE sender = ?1 AND ticket = ?2 AND topic IS NULL AND at >= ?3
               AND kind IN ('question', 'post')",
        )?;
        let roots = statement
            .query_map(params![row.role, ticket.0, started.0], |row| {
                row.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for root in roots {
            let topic = self.topic(root)?;
            if topic.waits_on_other(&row.role) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `row`, about its subject, posted to another name or added a
    /// commitment, and nothing addressed to its role has arrived since
    /// (section 3, `waiting`; D-1071-1). A write is about the subject when
    /// it carries the activation's ticket, or no ticket. A post to `all`
    /// counts only when it carries the activation's ticket and another name
    /// was a recipient when it was written (t-1156): it was put to that name.
    fn awaits_its_writes(&self, row: &Activation) -> Result<bool, StoreError> {
        let ticket = row.ticket.map(|ticket| ticket.0);
        let (last, last_post): (Option<i64>, Option<i64>) = self.conn.query_row(
            "SELECT MAX(at), MAX(post) FROM (
                 SELECT at, id AS post FROM posts p
                 WHERE activation = ?1 AND sender = ?2
                   AND (ticket IS NULL OR ticket IS ?3)
                   AND (addressee NOT IN (?2, 'all')
                        OR (addressee = 'all' AND ?3 IS NOT NULL AND ticket = ?3
                            AND EXISTS (SELECT 1 FROM post_recipients r
                                        WHERE r.post = p.id
                                          AND r.name NOT IN (?2, 'all'))))
                 UNION ALL
                 SELECT created_at AS at, NULL AS post FROM commitments
                 WHERE activation = ?1 AND (ticket IS NULL OR ticket IS ?3))",
            params![row.id, row.role, ticket],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let Some(last) = last else {
            return Ok(false);
        };
        let arrived: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts p
                            WHERE (p.at > ?2 OR (p.at = ?2 AND p.kind <> 'park' AND p.id > ?3)) AND p.sender <> ?1 AND p.kind <> 'closed'
                              AND (p.addressee = ?1
                                   OR EXISTS (SELECT 1 FROM post_recipients r
                                              WHERE r.post = p.id AND r.name = ?1)))",
            params![row.role, last, last_post.unwrap_or(0)],
            |row| row.get(0),
        )?;
        Ok(!arrived)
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
