//! Commitments: "when <trigger> then <text>", owned by a role. `yardd`
//! fires an open commitment once, in the store call that writes what its
//! trigger names, by posting a `due` post from `yardd` to the role
//! (`docs/design/roles.md`, section 2a).

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::posts::check_sender;
use super::{EventRow, Post, PostKind, Store, StoreError, TicketState, parsed, text};
use crate::conductor::ParkReason;
use crate::types::{TicketId, Timestamp};

/// The most bytes a commitment's text, or a `done` or `drop` text, may have.
pub const TEXT_MAX_BYTES: usize = 400;

/// The sender of every `due` post.
pub const YARDD: &str = "yardd";

/// The trigger forms a commitment may name, as the refusal of any other
/// lists them.
pub const TRIGGER_FORMS: &str = "ticket:<id>:closed, ticket:<id>:merged, \
     ticket:<id>:parked, ticket:<id>:parked:<reason>, post:<kind>, \
     post:<kind>:<ticket>, topic:<id>:closed, at:<YYYY-MM-DDTHH:MMZ>, \
     in:<n>m, in:<n>h, in:<n>d";

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentState {
    Open,
    Fired,
    Done,
    Dropped,
}

/// What a commitment waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// `after_merge.done` on the ticket.
    Closed(TicketId),
    /// `merge.done` on the ticket.
    Merged(TicketId),
    /// The next `parked` on the ticket, with that reason when one is named.
    Parked(TicketId, Option<ParkReason>),
    /// The next post of that kind addressed to the role or `all`, about
    /// that ticket when one is named.
    Post(PostKind, Option<TicketId>),
    /// The post that closes the topic with this root: its `answer` or its
    /// `closed` post.
    TopicClosed(i64),
    /// The dispatcher's first tick at or after that time.
    At(Timestamp),
}

impl Trigger {
    /// Parse a trigger in its stored form: any form but `in:`. A ticket is
    /// `t-<n>` or `<n>`. Any other form is refused with the list of forms.
    pub fn parse(written: &str) -> Result<Trigger, StoreError> {
        let bad = || StoreError::BadTrigger(written.to_string());
        if let Some(at) = written.strip_prefix("at:") {
            return parse_at(at).map(Trigger::At).ok_or_else(bad);
        }
        let mut parts = written.split(':');
        let (head, id) = (parts.next(), parts.next().ok_or_else(bad)?);
        let rest = (parts.next(), parts.next(), parts.next());
        let ticket = |id: &str| {
            id.parse::<TicketId>()
                .or_else(|_| format!("t-{id}").parse())
                .map_err(|_| bad())
        };
        let trigger = match (head, rest) {
            (Some("ticket"), (Some("closed"), None, _)) => Trigger::Closed(ticket(id)?),
            (Some("ticket"), (Some("merged"), None, _)) => Trigger::Merged(ticket(id)?),
            (Some("ticket"), (Some("parked"), None, _)) => Trigger::Parked(ticket(id)?, None),
            (Some("ticket"), (Some("parked"), Some(reason), None)) => {
                let reason = serde_json::from_value(serde_json::Value::String(reason.into()))
                    .map_err(|_| bad())?;
                Trigger::Parked(ticket(id)?, Some(reason))
            }
            (Some("post"), (on, None, _)) => {
                let kind = serde_json::from_value(serde_json::Value::String(id.into()))
                    .map_err(|_| bad())?;
                Trigger::Post(kind, on.map(ticket).transpose()?)
            }
            (Some("topic"), (Some("closed"), None, _)) => {
                Trigger::TopicClosed(id.parse().ok().filter(|id| *id > 0).ok_or_else(bad)?)
            }
            _ => return Err(bad()),
        };
        Ok(trigger)
    }

    /// The ticket the trigger names, if any.
    pub fn ticket(&self) -> Option<TicketId> {
        match self {
            Trigger::Closed(ticket) | Trigger::Merged(ticket) | Trigger::Parked(ticket, _) => {
                Some(*ticket)
            }
            Trigger::Post(_, ticket) => *ticket,
            Trigger::TopicClosed(_) | Trigger::At(_) => None,
        }
    }

    /// Whether `event`, on this trigger's ticket, is what it waits for.
    pub(super) fn matches(&self, event: &EventRow) -> bool {
        if self.ticket() != Some(event.ticket) {
            return false;
        }
        match self {
            Trigger::Closed(_) => event.name == "after_merge.done",
            Trigger::Merged(_) => event.name == "merge.done",
            Trigger::Parked(_, None) => event.name == "parked",
            Trigger::Parked(_, Some(reason)) => {
                event.name == "parked"
                    && serde_json::from_value::<ParkReason>(event.payload["reason"].clone())
                        .is_ok_and(|seen| seen == *reason)
            }
            Trigger::Post(..) | Trigger::TopicClosed(_) | Trigger::At(_) => false,
        }
    }

    /// Whether `post` is what this trigger waits for, for `role`.
    pub(super) fn matches_post(&self, role: &str, post: &Post) -> bool {
        match self {
            Trigger::Post(kind, ticket) => {
                post.kind == *kind
                    && (post.addressee == role || post.addressee == "all")
                    && ticket.is_none_or(|ticket| post.ticket == Some(ticket))
            }
            Trigger::TopicClosed(root) => {
                post.topic == Some(*root)
                    && matches!(post.kind, PostKind::Answer | PostKind::Closed)
            }
            _ => false,
        }
    }
}

/// `in:<n>m`, `in:<n>h` or `in:<n>d` as `at:` from `now`, rounded up to the
/// minute so the stored trigger and `fire_at` agree. Any other trigger is
/// returned as written.
fn resolve_in(written: &str, now: Timestamp) -> Result<String, StoreError> {
    let Some(span) = written.strip_prefix("in:") else {
        return Ok(written.to_string());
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

/// `YYYY-MM-DDTHH:MMZ`, UTC, to ms. None when malformed or not a real date.
fn parse_at(text: &str) -> Option<Timestamp> {
    let b = text.as_bytes();
    let shape = b.len() == 17
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b'Z';
    if !shape {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = &text[range];
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute) = (number(11..13)?, number(14..16)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // A day past the month's end lands in the next month.
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(Timestamp(days * DAY_MS + (hour * 60 + minute) * MINUTE_MS))
}

/// `YYYY-MM-DD` to 00:00 UTC of that day, in ms. None when malformed or
/// not a real date.
pub fn parse_day(text: &str) -> Option<Timestamp> {
    (text.len() == 10)
        .then(|| parse_at(&format!("{text}T00:00Z")))
        .flatten()
}

/// `at` as `YYYY-MM-DDTHH:MMZ`, UTC, seconds dropped.
pub fn format_at(at: Timestamp) -> String {
    let days = at.0.div_euclid(DAY_MS);
    let minutes = at.0.rem_euclid(DAY_MS) / MINUTE_MS;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}Z",
        minutes / 60,
        minutes % 60
    )
}

/// `at` as `YYYYMMDDTHHMMSSZ`, UTC: a timestamp for a file name, which
/// sorts by time.
pub(super) fn file_stamp(at: Timestamp) -> String {
    let days = at.0.div_euclid(DAY_MS);
    let seconds = at.0.rem_euclid(DAY_MS) / 1_000;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The time a [`file_stamp`] names, or `None` for text that is not one.
pub(super) fn parse_file_stamp(text: &str) -> Option<Timestamp> {
    let bytes = text.as_bytes();
    let shape = bytes.len() == 16
        && bytes[8] == b'T'
        && bytes[15] == b'Z'
        && bytes[..8]
            .iter()
            .chain(&bytes[9..15])
            .all(u8::is_ascii_digit);
    if !shape {
        return None;
    }
    let field = |from: usize, to: usize| text[from..to].parse::<i64>().ok();
    let days = days_from_civil(field(0, 4)?, field(4, 6)?, field(6, 8)?);
    let seconds = field(9, 11)? * 3_600 + field(11, 13)? * 60 + field(13, 15)?;
    Some(Timestamp(days * DAY_MS + seconds * 1_000))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's
/// algorithm).
pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `days` after 1970-01-01, the inverse of [`days_from_civil`].
pub(super) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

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
}

impl Commitment {
    /// `C-<id>`.
    pub fn name(&self) -> String {
        format!("C-{}", self.id)
    }
}

const COLUMNS: &str = "id, role, trigger, ticket, fire_at, text, state, created_at, created_by, \
     activation, fired_at, fired_post, closed_at, closed_by, closed_text";

fn row_commitment(row: &Row<'_>) -> rusqlite::Result<Commitment> {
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

/// An age in words, as the console prints one: "1 minute", "2 hours",
/// "3 days", in the largest whole unit.
pub fn age_words(ms: i64) -> String {
    let minutes = (ms / 60_000).max(1);
    let (n, unit) = match minutes {
        m if m < 60 => (m, "minute"),
        m if m < 24 * 60 => (m / 60, "hour"),
        m => (m / (24 * 60), "day"),
    };
    match n {
        1 => format!("1 {unit}"),
        n => format!("{n} {unit}s"),
    }
}

impl Store {
    /// Add an open commitment for `role`: when `trigger`, then `text`.
    /// `in:` is stored as `at:`, and `topic:<id>:closed` names the topic's
    /// root. Refused, writing nothing, on a bad role name, a trigger of
    /// another form, a blank text or one over [`TEXT_MAX_BYTES`], a missing
    /// or closed ticket, a post in no topic or a closed topic, a time not
    /// after now, and when `role` already has `cap` open commitments.
    pub fn add_commitment(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
    ) -> Result<Commitment, StoreError> {
        check_sender(role)?;
        let now = self.now();
        let mut written = resolve_in(trigger, now)?;
        let mut trigger = Trigger::parse(&written)?;
        check_text(text)?;
        let tx = self.transaction()?;
        if let Some(id) = trigger.ticket() {
            let ticket = self.ticket(id)?;
            if ticket.state == TicketState::Closed {
                return Err(StoreError::Closed(ticket.id));
            }
        }
        match trigger {
            Trigger::TopicClosed(id) => {
                let root = self.topic(id)?;
                if !root.open {
                    return Err(StoreError::TopicClosed(root.root.id));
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
                return Err(StoreError::PastTime(written));
            }
            _ => {}
        }
        let fire_at = match trigger {
            Trigger::At(at) => Some(at.0),
            _ => None,
        };
        let open: i64 = tx.query_row(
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
        let id: i64 = tx.query_row(
            "INSERT INTO commitments
             (role, trigger, ticket, fire_at, text, state, created_at, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?1) RETURNING id",
            params![
                role,
                written,
                trigger.ticket().map(|ticket| ticket.0),
                fire_at,
                text,
                text_of(CommitmentState::Open)?,
                now.0
            ],
            |row| row.get(0),
        )?;
        let commitment = self.commitment(id)?;
        tx.commit()?;
        Ok(commitment)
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

    /// Close an open or fired commitment as `done` or `dropped`, by its
    /// role, with `text`. Refused, writing nothing, on any other state, a
    /// blank text for a drop, and a text over [`TEXT_MAX_BYTES`].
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
        let tx = self.transaction()?;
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
        tx.execute(
            "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = role, closed_text = ?4
             WHERE id = ?1",
            params![id, text_of(state)?, self.now().0, text],
        )?;
        let commitment = self.commitment(id)?;
        tx.commit()?;
        Ok(commitment)
    }

    /// Fire every open commitment on `event`'s ticket whose trigger it
    /// matches. For the caller's transaction: [`Store::append_event`] calls
    /// it after the append.
    pub(super) fn fire_on_event(&self, event: &EventRow) -> Result<(), StoreError> {
        for commitment in self.open_on(event.ticket)? {
            let Ok(trigger) = Trigger::parse(&commitment.trigger) else {
                continue;
            };
            if trigger.matches(event) {
                self.fire(&commitment, &format!("event: {}", event.name), None)?;
            }
        }
        self.activate_on_event(event)
    }

    /// Fire every open commitment whose post or topic trigger `post`
    /// matches. For the caller's transaction: [`Store::new_post`] and
    /// [`Store::close_topic`] call it after the insert.
    pub(super) fn fire_on_post(&self, post: &Post) -> Result<(), StoreError> {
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
        for commitment in open {
            let Ok(trigger) = Trigger::parse(&commitment.trigger) else {
                continue;
            };
            if inner_answer && matches!(trigger, Trigger::TopicClosed(_)) {
                continue;
            }
            if trigger.matches_post(&commitment.role, post) {
                self.fire(&commitment, &format!("post: {}", post.id), post.ticket)?;
            }
        }
        self.activate_on_post(post)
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
            posts.extend(self.fire(commitment, &format!("time: {}", format_at(now)), None)?);
        }
        drop(statement);
        tx.commit()?;
        Ok(posts)
    }

    /// Fire every open commitment on a ticket that is closing, except those
    /// waiting on `closed` when `keep_closed`: the after-merge step's
    /// `after_merge.done` fires those. For the caller's transaction.
    pub(super) fn fire_on_close(
        &self,
        ticket: TicketId,
        keep_closed: bool,
    ) -> Result<(), StoreError> {
        for commitment in self.open_on(ticket)? {
            let closed = matches!(Trigger::parse(&commitment.trigger), Ok(Trigger::Closed(_)));
            if !(keep_closed && closed) {
                let line = format!("ticket closed before {}", commitment.trigger);
                self.fire(&commitment, &line, None)?;
            }
        }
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

    /// Post the `due` post to the commitment's role, mark it fired, and fire
    /// the `post:due` commitments that post matches. The body is
    /// `C-<id>: <text>`, then the trigger, then `matched`. None, writing
    /// nothing, when the commitment is no longer open: a firing it set off
    /// fired it first.
    fn fire(
        &self,
        commitment: &Commitment,
        matched: &str,
        about: Option<TicketId>,
    ) -> Result<Option<Post>, StoreError> {
        if self.commitment(commitment.id)?.state != CommitmentState::Open {
            return Ok(None);
        }
        let at = self.now();
        let post = self.insert_post(Post {
            id: 0,
            at,
            sender: YARDD.to_string(),
            addressee: commitment.role.clone(),
            kind: PostKind::Due,
            // A commitment on a topic or a kind of post names no ticket: the
            // due post is about the one the matching post is about.
            ticket: commitment.ticket.or(about),
            reply_to: None,
            body: format!(
                "{}: {}\ntrigger: {}\n{matched}",
                commitment.name(),
                commitment.text,
                commitment.trigger
            ),
            topic: None,
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(super::posts::fit_headline(&format!(
                "{} has owed a reply here for {}",
                commitment.role,
                age_words(at.0 - commitment.created_at.0)
            ))),
            quiet: false,
        })?;
        self.conn.execute(
            "UPDATE commitments SET state = ?2, fired_at = ?3, fired_post = ?4 WHERE id = ?1",
            params![
                commitment.id,
                text_of(CommitmentState::Fired)?,
                at.0,
                post.id
            ],
        )?;
        self.activate_on_fire(&commitment.role, commitment.id, post.ticket)?;
        self.fire_on_post(&post)?;
        Ok(Some(post))
    }
}

fn text_of(state: CommitmentState) -> Result<String, StoreError> {
    text(&state)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::store::{Held, PostFilter};

    const CAP: u32 = 30;

    fn parked(reason: &str) -> serde_json::Value {
        json!({"step": "build", "reason": reason, "seen": "x", "logs": []})
    }

    fn due(store: &Store, role: &str) -> Vec<Post> {
        store
            .read_posts(&PostFilter {
                addressee: role,
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
    }

    fn count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT count(*) FROM commitments", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn triggers_parse_to_their_stored_form_and_any_other_form_is_refused() {
        let t4 = TicketId(4);
        for (written, parsed) in [
            ("ticket:t-4:closed", Trigger::Closed(t4)),
            ("ticket:4:merged", Trigger::Merged(t4)),
            ("ticket:t-4:parked", Trigger::Parked(t4, None)),
            (
                "ticket:4:parked:ci_failed",
                Trigger::Parked(t4, Some(ParkReason::CiFailed)),
            ),
        ] {
            assert_eq!(Trigger::parse(written).unwrap(), parsed);
        }
        for bad in [
            "",
            "ticket",
            "ticket:t-4",
            "ticket:x:closed",
            "ticket:t-0:closed",
            "ticket:t-4:opened",
            "ticket:t-4:closed:x",
            "ticket:t-4:parked:nonsense",
            "ticket:t-4:parked:ci_failed:x",
            "ticket:*:new",
            "post",
            "post:nonsense",
            "post:note:x",
            "post:note:t-4:x",
            "topic:x:closed",
            "topic:0:closed",
            "topic:5",
            "topic:5:open",
            "topic:5:closed:x",
            "at:2026-12-02T10:00",
            "at:2026-12-02 10:00Z",
            "at:2026-02-29T10:00Z",
            "at:2026-04-31T10:00Z",
            "at:2026-13-01T10:00Z",
            "at:2026-12-02T24:00Z",
            "at:2026-12-02T10:60Z",
            "at:+026-12-02T10:00Z",
            "in:5m",
        ] {
            let error = Trigger::parse(bad).unwrap_err();
            assert!(matches!(&error, StoreError::BadTrigger(_)), "{bad}");
            assert!(error.to_string().contains(TRIGGER_FORMS), "{bad}: {error}");
        }
    }

    /// Each trigger, with the events that must fire it and some that must
    /// not, on its own ticket and on another.
    #[test]
    fn each_trigger_fires_once_on_its_event_and_not_on_others() {
        // Every event a trigger names, and two no trigger names.
        let events = [
            ("after_merge.done", json!({"unblocked": []})),
            ("merge.done", json!({"pr": 1, "commit": "c"})),
            ("parked", parked("job_failed")),
            ("parked", parked("ci_failed")),
            ("build.done", json!({})),
            ("after_merge.noted", json!({})),
        ];
        // Each trigger, the event that fires it, and the events that do.
        let cases: [(&str, usize, &[usize]); 4] = [
            ("closed", 0, &[0]),
            ("merged", 1, &[1]),
            ("parked", 2, &[2, 3]),
            ("parked:ci_failed", 3, &[3]),
        ];
        for (suffix, firing, fire) in cases {
            let (name, payload) = events[firing].clone();
            let (store, _) = store();
            let id = ticket(&store, "one", &[]).id;
            let other = ticket(&store, "two", &[]).id;
            let added = store
                .add_commitment("surveyor", &format!("ticket:{id}:{suffix}"), "look", CAP)
                .unwrap();

            store.append_event(other, name, &payload).unwrap();
            for (index, (other_name, other_payload)) in events.iter().enumerate() {
                if !fire.contains(&index) {
                    store.append_event(id, other_name, other_payload).unwrap();
                }
            }
            assert!(due(&store, "surveyor").is_empty(), "{suffix} fired early");
            assert_eq!(
                store.commitment(added.id).unwrap().state,
                CommitmentState::Open
            );

            let event = store.append_event(id, name, &payload).unwrap();
            store.append_event(id, name, &payload).unwrap();
            let posts = due(&store, "surveyor");
            assert_eq!(posts.len(), 1, "{suffix}");
            let post = &posts[0];
            assert_eq!(post.sender, "yardd");
            assert_eq!(post.ticket, Some(id));
            assert_eq!(
                post.body,
                format!(
                    "C-{}: look\ntrigger: ticket:{id}:{suffix}\nevent: {name}",
                    added.id
                )
            );
            let fired = store.commitment(added.id).unwrap();
            assert_eq!(fired.state, CommitmentState::Fired);
            assert_eq!(fired.fired_at, Some(event.at));
            assert_eq!(fired.fired_post, Some(post.id));
        }
    }

    #[test]
    fn two_commitments_on_one_event_both_fire() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let a = store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), "a", CAP)
            .unwrap();
        let b = store
            .add_commitment("flywheel", &format!("ticket:{id}:merged"), "b", CAP)
            .unwrap();
        store
            .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();
        assert_eq!(due(&store, "surveyor").len(), 1);
        assert_eq!(due(&store, "flywheel").len(), 1);
        assert_eq!(
            due(&store, "surveyor")[0].headline.as_deref(),
            Some("surveyor has owed a reply here for 1 minute")
        );
        for c in [a, b] {
            assert_eq!(
                store.commitment(c.id).unwrap().state,
                CommitmentState::Fired
            );
        }
    }

    #[test]
    fn closing_a_ticket_fires_every_open_commitment_on_it() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        for suffix in ["merged", "parked", "parked:ci_failed", "closed"] {
            store
                .add_commitment("surveyor", &format!("ticket:{id}:{suffix}"), "x", CAP)
                .unwrap();
        }
        store.close_ticket(id).unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 4);
        for (post, suffix) in posts
            .iter()
            .zip(["merged", "parked", "parked:ci_failed", "closed"])
        {
            assert!(
                post.body
                    .ends_with(&format!("ticket closed before ticket:{id}:{suffix}")),
                "{}",
                post.body
            );
        }
    }

    #[test]
    fn finishing_a_ticket_fires_closed_on_its_event_and_the_rest_by_the_close_rule() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let parked_one = store
            .add_commitment("surveyor", &format!("ticket:{id}:parked"), "p", CAP)
            .unwrap();
        let closed = store
            .add_commitment("surveyor", &format!("ticket:{id}:closed"), "c", CAP)
            .unwrap();
        let lease = Duration::from_secs(60);
        store.claim(id, "lane", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane",
            lease,
        };
        store
            .finish_ticket(held, |_| {
                Ok(("after_merge.done".to_string(), json!({"unblocked": []})))
            })
            .unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 2);
        assert!(posts[0].body.starts_with(&parked_one.name()));
        assert!(
            posts[0]
                .body
                .ends_with("ticket closed before ticket:t-1:parked")
        );
        assert!(posts[1].body.starts_with(&closed.name()));
        assert!(posts[1].body.ends_with("event: after_merge.done"));

        // A finish whose event is another leaves no `closed` commitment open.
        let two = ticket(&store, "two", &[]).id;
        store
            .add_commitment("flywheel", &format!("ticket:{two}:closed"), "c", CAP)
            .unwrap();
        store.claim(two, "lane", lease).unwrap();
        let held = Held {
            ticket: two,
            holder: "lane",
            lease,
        };
        store
            .finish_ticket(held, |_| Ok(("other.done".to_string(), json!({}))))
            .unwrap();
        let posts = due(&store, "flywheel");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with(&format!("ticket closed before ticket:{two}:closed"))
        );
    }

    #[test]
    fn a_refused_add_writes_nothing() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let closed = ticket(&store, "two", &[]).id;
        store.close_ticket(closed).unwrap();
        let trigger = format!("ticket:{id}:merged");
        for _ in 0..2 {
            store.add_commitment("surveyor", &trigger, "x", 2).unwrap();
        }
        let refusals = [
            store.add_commitment("surveyor", &trigger, "x", 2),
            store.add_commitment("surveyor", &format!("ticket:{closed}:merged"), "x", CAP),
            store.add_commitment("surveyor", "ticket:t-99:merged", "x", CAP),
            store.add_commitment("surveyor", "post:nonsense", "x", CAP),
            store.add_commitment("surveyor", &trigger, &"x".repeat(401), CAP),
            store.add_commitment("surveyor", &trigger, " ", CAP),
            store.add_commitment("all", &trigger, "x", CAP),
        ];
        assert!(matches!(
            &refusals[0],
            Err(StoreError::CommitmentCap { cap: 2, .. })
        ));
        assert!(matches!(&refusals[1], Err(StoreError::Closed(t)) if *t == closed));
        assert!(matches!(&refusals[2], Err(StoreError::NoTicket(_))));
        assert!(matches!(
            &refusals[4],
            Err(StoreError::CommitmentTextTooLong(401))
        ));
        assert!(refusals.iter().all(Result::is_err));
        assert_eq!(count(&store), 2);
        // 400 bytes is allowed, counted in bytes: 200 two-byte characters.
        store
            .add_commitment("flywheel", &trigger, &"é".repeat(200), CAP)
            .unwrap();
        assert!(
            store
                .add_commitment("flywheel", &trigger, &"é".repeat(201), CAP)
                .is_err()
        );
        assert_eq!(count(&store), 3);
    }

    #[test]
    fn done_and_drop_need_an_open_or_fired_commitment() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let add = |text| {
            store
                .add_commitment("surveyor", &format!("ticket:{id}:merged"), text, CAP)
                .unwrap()
        };
        let open = add("a");
        let done = store
            .close_commitment(open.id, CommitmentState::Done, None)
            .unwrap();
        assert_eq!(done.state, CommitmentState::Done);
        assert_eq!(done.closed_by.as_deref(), Some("surveyor"));
        assert!(matches!(
            store.close_commitment(open.id, CommitmentState::Dropped, Some("why")),
            Err(StoreError::CommitmentNotLive { .. })
        ));

        let fired = add("b");
        store
            .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();
        assert!(matches!(
            store.close_commitment(fired.id, CommitmentState::Dropped, None),
            Err(StoreError::BlankCommitmentText)
        ));
        let dropped = store
            .close_commitment(fired.id, CommitmentState::Dropped, Some("moot"))
            .unwrap();
        assert_eq!(dropped.state, CommitmentState::Dropped);
        assert_eq!(dropped.closed_text.as_deref(), Some("moot"));
        assert!(matches!(
            store.close_commitment(fired.id, CommitmentState::Done, None),
            Err(StoreError::CommitmentNotLive { .. })
        ));
        assert!(matches!(
            store.close_commitment(99, CommitmentState::Done, None),
            Err(StoreError::NoCommitment(99))
        ));
    }

    #[test]
    fn ages_read_as_the_console_prints_them() {
        let minute = 60_000;
        assert_eq!(age_words(0), "1 minute");
        assert_eq!(age_words(59 * minute), "59 minutes");
        assert_eq!(age_words(2 * 60 * minute), "2 hours");
        assert_eq!(age_words(3 * 24 * 60 * minute), "3 days");
    }

    #[test]
    fn a_post_of_kind_due_is_only_yardds() {
        let (store, _) = store();
        let error = store
            .new_post(&crate::store::NewPost {
                sender: "surveyor".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Due,
                ticket: None,
                reply_to: None,
                body: "x".into(),
            })
            .unwrap_err();
        assert!(matches!(error, StoreError::DueByPost));
    }
    #[test]
    fn post_topic_and_time_triggers_parse_to_their_forms() {
        let t4 = Some(TicketId(4));
        for (written, parsed) in [
            ("post:note", Trigger::Post(PostKind::Note, None)),
            ("post:question:t-4", Trigger::Post(PostKind::Question, t4)),
            ("post:closed:4", Trigger::Post(PostKind::Closed, t4)),
            ("topic:7:closed", Trigger::TopicClosed(7)),
            ("at:1970-01-01T00:01Z", Trigger::At(Timestamp(60_000))),
            (
                "at:2024-02-29T23:59Z",
                Trigger::At(Timestamp(1_709_251_140_000)),
            ),
        ] {
            assert_eq!(Trigger::parse(written).unwrap(), parsed, "{written}");
        }
        for at in [0, 60_000, 1_709_251_140_000, 4_102_444_740_000] {
            let text = format_at(Timestamp(at));
            assert_eq!(parse_at(&text), Some(Timestamp(at)), "{text}");
        }
        assert_eq!(format_at(Timestamp(1_709_251_140_000)), "2024-02-29T23:59Z");
    }

    #[test]
    fn in_is_stored_as_at_rounded_up_to_the_minute() {
        let now = Timestamp(1_709_251_140_000 + 1_500);
        for (written, stored) in [
            ("in:1m", "at:2024-03-01T00:01Z"),
            ("in:2h", "at:2024-03-01T02:00Z"),
            ("in:1d", "at:2024-03-02T00:00Z"),
            ("note", "note"),
        ] {
            assert_eq!(resolve_in(written, now).unwrap(), stored, "{written}");
        }
        for bad in [
            "in:",
            "in:m",
            "in:0m",
            "in:-1m",
            "in:+1m",
            "in:1",
            "in:1s",
            "in:1 m",
            "in:99999999999999999d",
        ] {
            assert!(
                matches!(resolve_in(bad, now), Err(StoreError::BadTrigger(_))),
                "{bad}"
            );
        }

        let (store, clock) = store();
        clock.advance(Duration::from_millis(59_000));
        let added = store.add_commitment("surveyor", "in:2m", "x", CAP).unwrap();
        assert_eq!(added.trigger, "at:1970-01-01T00:03Z");
        assert_eq!(added.fire_at, Some(Timestamp(180_000)));
        assert_eq!(added.ticket, None);
    }

    fn note(store: &Store, from: &str, to: &str, ticket: Option<TicketId>) -> Post {
        store
            .new_post(&crate::store::NewPost {
                sender: from.into(),
                addressee: Some(to.into()),
                kind: PostKind::Note,
                ticket,
                reply_to: None,
                body: "hi".into(),
            })
            .unwrap()
    }

    #[test]
    fn a_post_trigger_fires_once_on_the_next_post_of_its_kind_to_the_role_or_all() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let any = store
            .add_commitment("surveyor", "post:note", "a", CAP)
            .unwrap();
        let on = store
            .add_commitment("surveyor", &format!("post:note:{id}"), "b", CAP)
            .unwrap();
        assert_eq!(on.ticket, Some(id));

        // Not to the role, or of another kind: none fire.
        note(&store, "owner", "flywheel", Some(id));
        store
            .new_post(&crate::store::NewPost {
                sender: "owner".into(),
                addressee: Some("surveyor".into()),
                kind: PostKind::Alert,
                ticket: Some(id),
                reply_to: None,
                body: "x".into(),
            })
            .unwrap();
        assert!(due(&store, "surveyor").is_empty());

        // To all on another ticket: only the one with no ticket, and its due
        // post is about the ticket of the post that fired it.
        let first = note(&store, "owner", "all", Some(other));
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 1);
        assert_eq!(
            posts[0].body,
            format!("C-{}: a\ntrigger: post:note\npost: {}", any.id, first.id)
        );
        assert_eq!(posts[0].ticket, Some(other));
        assert_eq!(posts[0].at, first.at);
        let fired = store.commitment(any.id).unwrap();
        assert_eq!(fired.state, CommitmentState::Fired);
        assert_eq!(fired.fired_post, Some(posts[0].id));

        // To the role on its ticket: the other fires, and nothing twice.
        let second = note(&store, "owner", "surveyor", Some(id));
        note(&store, "owner", "surveyor", Some(id));
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[1].ticket, Some(id));
        assert!(posts[1].body.ends_with(&format!("post: {}", second.id)));
    }

    #[test]
    fn a_post_trigger_on_a_ticket_follows_the_close_rule() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .add_commitment("surveyor", &format!("post:report:{id}"), "x", CAP)
            .unwrap();
        store.close_ticket(id).unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with(&format!("ticket closed before post:report:{id}"))
        );
        assert!(matches!(
            store.add_commitment("surveyor", &format!("post:report:{id}"), "x", CAP),
            Err(StoreError::Closed(t)) if t == id
        ));
    }

    #[test]
    fn a_topic_trigger_fires_once_on_the_close_or_answer_of_its_topic() {
        let (store, _) = store();
        let root = note(&store, "flywheel", "owner", None);
        let reply = store
            .new_post(&crate::store::NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Reply,
                ticket: None,
                reply_to: Some(root.id),
                body: "ok".into(),
            })
            .unwrap();
        let other = note(&store, "flywheel", "owner", None);
        // Named by a reply in it, the trigger names the root.
        let added = store
            .add_commitment("surveyor", &format!("topic:{}:closed", reply.id), "x", CAP)
            .unwrap();
        assert_eq!(added.trigger, format!("topic:{}:closed", root.id));
        store.close_topic(other.id, "owner", None).unwrap();
        assert!(due(&store, "surveyor").is_empty());

        let closed = store.close_topic(reply.id, "owner", Some("done")).unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 1);
        assert_eq!(
            posts[0].body,
            format!(
                "C-{}: x\ntrigger: topic:{}:closed\npost: {}",
                added.id, root.id, closed.id
            )
        );

        // An answer closes a question's topic, so it fires too.
        let question = store
            .new_post(&crate::store::NewPost {
                kind: PostKind::Question,
                ..crate::store::NewPost {
                    sender: "flywheel".into(),
                    addressee: Some("owner".into()),
                    kind: PostKind::Note,
                    ticket: None,
                    reply_to: None,
                    body: "?".into(),
                }
            })
            .unwrap();
        store
            .add_commitment(
                "surveyor",
                &format!("topic:{}:closed", question.id),
                "y",
                CAP,
            )
            .unwrap();
        store
            .new_post(&crate::store::NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question.id),
                body: "A".into(),
            })
            .unwrap();
        assert_eq!(due(&store, "surveyor").len(), 2);
    }

    #[test]
    fn a_topic_trigger_is_refused_on_a_topic_the_owner_started() {
        let (store, _) = store();
        let root = note(&store, "owner", "flywheel", None);
        let refused =
            store.add_commitment("flywheel", &format!("topic:{}:closed", root.id), "x", CAP);
        assert!(
            matches!(&refused, Err(StoreError::Board(why)) if why.contains("owner started")),
            "{refused:?}"
        );
    }

    #[test]
    fn an_answer_to_a_question_inside_a_topic_fires_no_topic_trigger() {
        let (store, _) = store();
        let root = note(&store, "flywheel", "surveyor", None);
        store
            .add_commitment("switchyard", &format!("topic:{}:closed", root.id), "x", CAP)
            .unwrap();
        let body = r#"{"topic":"t","keep_list":false,"title":"?","context":[],"options":[],"recommendation":"r"}"#;
        let question = store
            .new_post(&crate::store::NewPost {
                sender: "flywheel".into(),
                addressee: Some("surveyor".into()),
                kind: PostKind::Question,
                ticket: None,
                reply_to: Some(root.id),
                body: body.into(),
            })
            .unwrap();
        store
            .new_post(&crate::store::NewPost {
                sender: "surveyor".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question.id),
                body: "A".into(),
            })
            .unwrap();
        assert!(store.topic(root.id).unwrap().open);
        assert!(due(&store, "switchyard").is_empty());
    }

    #[test]
    fn a_topic_trigger_on_a_closed_topic_or_a_post_in_none_is_refused() {
        let (store, _) = store();
        let root = note(&store, "owner", "flywheel", None);
        let alert = store
            .new_post(&crate::store::NewPost {
                sender: "owner".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "x".into(),
            })
            .unwrap();
        store.close_topic(root.id, "owner", None).unwrap();
        let refusals = [
            store.add_commitment("surveyor", &format!("topic:{}:closed", root.id), "x", CAP),
            store.add_commitment("surveyor", &format!("topic:{}:closed", alert.id), "x", CAP),
            store.add_commitment("surveyor", "topic:99:closed", "x", CAP),
        ];
        assert!(matches!(&refusals[0], Err(StoreError::TopicClosed(id)) if *id == root.id));
        assert!(matches!(&refusals[1], Err(StoreError::NotInTopic(_))));
        assert!(matches!(&refusals[2], Err(StoreError::NoPost(99))));
        assert_eq!(count(&store), 0);
    }

    #[test]
    fn a_time_trigger_fires_once_when_its_time_has_come() {
        let (store, clock) = store();
        // The fake clock starts at 1s past the epoch.
        let later = store
            .add_commitment("surveyor", "at:1970-01-01T00:10Z", "b", CAP)
            .unwrap();
        let sooner = store.add_commitment("surveyor", "in:5m", "a", CAP).unwrap();
        assert_eq!(sooner.trigger, "at:1970-01-01T00:06Z");
        assert!(store.fire_due().unwrap().is_empty());

        clock.advance(Duration::from_secs(358));
        assert!(store.fire_due().unwrap().is_empty());
        clock.advance(Duration::from_secs(1));
        let fired = store.fire_due().unwrap();
        assert_eq!(fired.len(), 1);
        assert_eq!(
            fired[0].body,
            format!(
                "C-{}: a\ntrigger: at:1970-01-01T00:06Z\ntime: 1970-01-01T00:06Z",
                sooner.id
            )
        );
        assert!(store.fire_due().unwrap().is_empty());

        clock.advance(Duration::from_secs(3600));
        assert_eq!(store.fire_due().unwrap().len(), 1);
        assert!(store.fire_due().unwrap().is_empty());
        assert_eq!(due(&store, "surveyor").len(), 2);
        assert_eq!(
            store.commitment(later.id).unwrap().state,
            CommitmentState::Fired
        );
    }

    #[test]
    fn a_time_not_after_now_is_refused_and_names_it() {
        let (store, clock) = store();
        clock.advance(Duration::from_secs(119));
        for past in ["at:1970-01-01T00:00Z", "at:1970-01-01T00:02Z"] {
            let error = store
                .add_commitment("surveyor", past, "x", CAP)
                .unwrap_err();
            assert!(
                matches!(&error, StoreError::PastTime(t) if t == past),
                "{past}"
            );
            assert!(error.to_string().contains(past));
        }
        assert!(
            store
                .add_commitment("surveyor", "at:1970-01-01T00:03Z", "x", CAP)
                .is_ok()
        );
        assert_eq!(count(&store), 1);
    }
    #[test]
    fn a_post_to_all_fires_the_senders_own_post_trigger() {
        let (store, _) = store();
        let added = store
            .add_commitment("surveyor", "post:note", "x", CAP)
            .unwrap();
        let own = note(&store, "surveyor", "all", None);
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.ends_with(&format!("post: {}", own.id)));
        assert_eq!(
            store.commitment(added.id).unwrap().state,
            CommitmentState::Fired
        );
    }

    #[test]
    fn a_due_post_fires_post_due_commitments_each_once() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let merged = store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), "m", CAP)
            .unwrap();
        // Both wait on a due post to surveyor; the first's own due post
        // matches the second, which the outer firing already loaded.
        let first = store
            .add_commitment("surveyor", "post:due", "a", CAP)
            .unwrap();
        let second = store
            .add_commitment("surveyor", &format!("post:due:{id}"), "b", CAP)
            .unwrap();
        let other = store
            .add_commitment("flywheel", "post:due", "c", CAP)
            .unwrap();
        store
            .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();

        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 3, "{posts:#?}");
        assert!(posts[0].body.starts_with(&merged.name()));
        assert!(posts[1].body.starts_with(&first.name()));
        assert!(posts[1].body.ends_with(&format!("post: {}", posts[0].id)));
        assert!(posts[2].body.starts_with(&second.name()));
        assert_eq!(
            store.commitment(other.id).unwrap().state,
            CommitmentState::Open
        );
        for c in [&merged, &first, &second] {
            assert_eq!(
                store.commitment(c.id).unwrap().state,
                CommitmentState::Fired
            );
        }
    }
}
