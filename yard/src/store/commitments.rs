//! Commitments: "when <trigger> then <text>", owned by a role. `yardd`
//! fires an open commitment once, in the store call that writes what its
//! trigger names, by posting a `due` post from `yardd` to the role
//! (`docs/design/roles.md`, section 2a).
//!
//! Holds: Commitments (`C-<n>`): add, list, done, drop; firing in the store
//! call that appends the matching event or writes the matching post, on ticket
//! close, and on the dispatcher's tick for `at:`. The triggers on what
//! `yardd` itself knows (`live:`, job end, host free, deploy) are parsed
//! here and fired in `fact_triggers.rs`.
//!
//! Edit it for: `yard commitment`, triggers (`docs/design/roles.md`).

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

mod ci_ended;
mod main_green;
mod reminders;
mod run_ended;

pub use ci_ended::CiEnd;

use super::activations::WakeOn;
use super::posts::check_sender;
use super::{
    EventRow, Post, PostKind, Store, StoreError, Subject, SubjectKind, Ticket, TicketState, Wake,
    parsed, text,
};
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
     post:<kind>:<ticket>, topic:<id>:closed, live:<ticket>, job:<id>:ended, \
     ticket:<id>:job_ended, ticket:<id>:ci_ended, main:<owner>/<name>:green:<sha>, \
     run:<owner>/<name>:<run id>:ended, \
     host:<name>:free, deploy:done, at:<YYYY-MM-DDTHH:MM>[Z], \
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentState {
    Open,
    Fired,
    Done,
    Dropped,
    /// Closed by yardd when its ticket closed: what it waited for no longer
    /// needs a run (section 2a).
    Met,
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
    /// The ticket's merge commit is in the running `yardd`'s build: at the
    /// start of a run whose build is at or after it on its repo's main.
    Live(TicketId),
    /// The end of the job with this id.
    JobEnded(i64),
    /// The end of the next job on the ticket.
    TicketJobEnded(TicketId),
    /// CI has ended on the ticket's head (`ci_ended.rs`).
    CiEnded(TicketId),
    /// The repo's main has passed at this commit, a prefix of its id, or a
    /// later one (`main_green.rs`).
    MainGreen { repo: String, sha: String },
    /// The repo's workflow run with this id has ended (`run_ended.rs`).
    RunEnded { repo: String, run: i64 },
    /// The dispatcher's tick that finds a lane or build slot free on the
    /// connected host with this name.
    HostFree(String),
    /// The start of a `yardd` run on another version than the last run's.
    DeployDone,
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
            (Some("ticket"), (Some("job_ended"), None, _)) => Trigger::TicketJobEnded(ticket(id)?),
            (Some("ticket"), (Some("ci_ended"), None, _)) => Trigger::CiEnded(ticket(id)?),
            (Some("main"), (Some("green"), Some(sha), None))
                if id.split('/').filter(|part| !part.is_empty()).count() == 2
                    && (7..=40).contains(&sha.len())
                    && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                Trigger::MainGreen {
                    repo: id.to_string(),
                    sha: sha.to_string(),
                }
            }
            (Some("run"), (Some(run), Some("ended"), None))
                if id.split('/').filter(|part| !part.is_empty()).count() == 2 =>
            {
                Trigger::RunEnded {
                    repo: id.to_string(),
                    run: run.parse().ok().filter(|run| *run > 0).ok_or_else(bad)?,
                }
            }
            (Some("live"), (None, _, _)) => Trigger::Live(ticket(id)?),
            (Some("job"), (Some("ended"), None, _)) => {
                Trigger::JobEnded(id.parse().ok().filter(|id| *id > 0).ok_or_else(bad)?)
            }
            (Some("host"), (Some("free"), None, _)) if !id.is_empty() => {
                Trigger::HostFree(id.to_string())
            }
            (Some("deploy"), (None, _, _)) if id == "done" => Trigger::DeployDone,
            _ => return Err(bad()),
        };
        Ok(trigger)
    }

    /// The ticket the trigger names, if any.
    pub fn ticket(&self) -> Option<TicketId> {
        match self {
            Trigger::Closed(ticket)
            | Trigger::Merged(ticket)
            | Trigger::Parked(ticket, _)
            | Trigger::Live(ticket)
            | Trigger::TicketJobEnded(ticket)
            | Trigger::CiEnded(ticket) => Some(*ticket),
            Trigger::Post(_, ticket) => *ticket,
            Trigger::TopicClosed(_)
            | Trigger::At(_)
            | Trigger::JobEnded(_)
            | Trigger::MainGreen { .. }
            | Trigger::RunEnded { .. }
            | Trigger::HostFree(_)
            | Trigger::DeployDone => None,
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
            _ => false,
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
                    && (post.kind == PostKind::Answer || super::resolves(post))
            }
            _ => false,
        }
    }
}

/// What a repeating commitment waits for: a `wake_on` form with `*` for the
/// ticket or `post:<kind>`, or `every:`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Repeating {
    Wake(WakeOn),
    /// Every this many ms from add time.
    Every(i64),
}

impl Repeating {
    /// Parse a repeating trigger. Refused, naming the limit: `post:due`,
    /// `every:` under one hour, and any form that could match only once.
    fn parse(written: &str) -> Result<Repeating, StoreError> {
        let forms = || {
            StoreError::Repeat(format!(
                "\"{written}\" is not a repeating trigger; the forms are: {REPEAT_FORMS}"
            ))
        };
        if let Some(span) = written.strip_prefix("every:") {
            let unit = match span.chars().last() {
                Some('m') => MINUTE_MS,
                Some('h') => HOUR_MS,
                Some('d') => DAY_MS,
                _ => return Err(forms()),
            };
            let digits = &span[..span.len() - 1];
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(forms());
            }
            let every = digits
                .parse::<i64>()
                .ok()
                .and_then(|n| n.checked_mul(unit))
                .filter(|every| *every < MAX_AT)
                .ok_or_else(forms)?;
            if unit == MINUTE_MS || every < HOUR_MS {
                return Err(StoreError::Repeat(format!(
                    "\"{written}\" is under the limit: every: is at least 1 hour, \
                     written every:<n>h or every:<n>d"
                )));
            }
            return Ok(Repeating::Every(every));
        }
        match WakeOn::parse(written) {
            Ok(wake @ (WakeOn::NewTicket | WakeOn::AnyTicket(_))) => Ok(Repeating::Wake(wake)),
            Ok(WakeOn::Trigger(Trigger::Post(PostKind::Due, None))) => Err(due_refused()),
            Ok(wake @ WakeOn::Trigger(Trigger::Post(_, None))) => Ok(Repeating::Wake(wake)),
            _ => Err(forms()),
        }
    }
}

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
        return match super::local_time::typed_at(written) {
            Some(typed) => typed.map_err(|time| StoreError::SkippedTime(time.to_string())),
            None => Ok(written.to_string()),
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

/// `YYYY-MM-DDTHH:MMZ`, UTC, to ms. None when malformed or not a real date.
pub fn parse_at(text: &str) -> Option<Timestamp> {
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

/// A GitHub timestamp (`YYYY-MM-DDTHH:MM:SSZ`) `seconds` earlier, in the
/// same form; `None` for text that is not one.
pub fn stamp_before(text: &str, seconds: i64) -> Option<String> {
    let b = text.as_bytes();
    let shape = b.len() == 20
        && [
            (4, b'-'),
            (7, b'-'),
            (10, b'T'),
            (13, b':'),
            (16, b':'),
            (19, b'Z'),
        ]
        .iter()
        .all(|(at, byte)| b[*at] == *byte);
    let field = |from: usize, to: usize| -> Option<i64> {
        let digits = &text[from..to];
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    };
    if !shape {
        return None;
    }
    let days = days_from_civil(field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let second_of_day = field(11, 13)? * 3_600 + field(14, 16)? * 60 + field(17, 19)?;
    let at = days * 86_400 + second_of_day - seconds;
    let (year, month, day) = civil_from_days(at.div_euclid(86_400));
    let of_day = at.rem_euclid(86_400);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        of_day / 3_600,
        of_day / 60 % 60,
        of_day % 60
    ))
}

/// A GitHub timestamp (`YYYY-MM-DDTHH:MM:SSZ`) as a time, or `None` for text
/// that is not one.
pub fn parse_stamp(text: &str) -> Option<Timestamp> {
    let minute = text.get(..16)?;
    let (seconds, tail) = (text.get(17..19)?, text.get(19..)?);
    if tail != "Z" || text.as_bytes().get(16) != Some(&b':') {
        return None;
    }
    let seconds: i64 = seconds
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| seconds.parse().ok())
        .flatten()
        .filter(|seconds| *seconds < 60)?;
    let at = parse_at(&format!("{minute}Z"))?;
    Some(Timestamp(at.0 + seconds * 1_000))
}

/// `at` as GitHub's `YYYY-MM-DDTHH:MM:SSZ`, UTC, milliseconds dropped.
pub fn format_stamp(at: Timestamp) -> String {
    let seconds = at.0.rem_euclid(DAY_MS) / 1_000 % 60;
    let minute = format_at(at);
    format!("{}:{seconds:02}Z", minute.trim_end_matches('Z'))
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
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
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
}

impl Commitment {
    /// `C-<id>`.
    pub fn name(&self) -> String {
        format!("C-{}", self.id)
    }
}

pub(super) const COLUMNS: &str = "id, role, trigger, ticket, fire_at, text, state, created_at, created_by, \
     activation, fired_at, fired_post, closed_at, closed_by, closed_text, repeat, fires, \
     subject_kind, subject_id, even_if_closed, about_ticket, normal_model";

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
        // A ticket is live after it closes: `live:` checks its own.
        if let Some(id) = trigger.ticket()
            && !matches!(trigger, Trigger::Live(_))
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
        if budget.is_none() {
            return Err(StoreError::Repeat(format!(
                "{role} has no max_tokens_per_day: a role holds a repeating commitment only \
                 under that daily budget, which the owner sets in [roles.{role}]"
            )));
        }
        let fire_at = match Repeating::parse(trigger)? {
            Repeating::Every(every) => Some(self.now().0 + every),
            Repeating::Wake(_) => None,
        };
        check_text(text)?;
        let tx = self.join()?;
        if let Some(why) = self.removed_role(role)? {
            return Err(StoreError::Board(why));
        }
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
        self.fire_on_post_waking(post, true)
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
    pub(crate) fn unlisted_met(&self, role: &str) -> Result<Vec<Commitment>, StoreError> {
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
    pub(crate) fn record_met_listings(
        &self,
        id: i64,
        commitments: &[i64],
    ) -> Result<(), StoreError> {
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
        })?;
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
        let subject = match (commitment.repeat, Repeating::parse(&commitment.trigger)) {
            (true, Ok(Repeating::Wake(_))) => Subject {
                kind: SubjectKind::Due,
                id: Some(post.id),
                wake: Some(Wake::Fire),
            },
            _ => Subject::of(SubjectKind::Due, Some(commitment.id)),
        };
        // A reminder waits for the role's next sweep, unless it is urgent.
        let match_post = (subject.wake == Some(Wake::Fire)).then_some(post.id);
        if wake && !self.wait_for_sweep(commitment.id, match_post, at)? {
            self.activate_on_fire(&commitment.role, subject, post.ticket)?;
        }
        Ok(Some(post))
    }
}

pub(super) fn text_of(state: CommitmentState) -> Result<String, StoreError> {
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

    /// A due post's text under its headline line and the blank line.
    fn below(post: &Post) -> &str {
        post.body
            .split_once("\n\n")
            .map_or(&post.body[..], |(_, rest)| rest)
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
            "post:post:x",
            "post:post:t-4:x",
            // The older kinds are `post` now, and no post is `closed`.
            "post:note",
            "post:reply:t-4",
            "post:closed:4",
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
                below(post),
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
            due(&store, "surveyor")[0].headline(),
            "surveyor has owed a reply here for 1 minute"
        );
        for c in [a, b] {
            assert_eq!(
                store.commitment(c.id).unwrap().state,
                CommitmentState::Fired
            );
        }
    }

    fn state(store: &Store, id: i64) -> CommitmentState {
        store
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM commitments WHERE id = ?1"),
                [id],
                row_commitment,
            )
            .unwrap()
            .state
    }

    #[test]
    fn closing_an_unmerged_ticket_fires_closed_merged_and_live_and_meets_the_rest() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let add = |trigger: &str| {
            store
                .add_commitment("surveyor", trigger, "x", CAP)
                .unwrap()
                .id
        };
        let fired = [
            format!("ticket:{id}:merged"),
            format!("live:{id}"),
            format!("ticket:{id}:closed"),
        ]
        .map(|trigger| add(&trigger));
        let met = [
            format!("ticket:{id}:parked"),
            format!("ticket:{id}:parked:ci_failed"),
            format!("post:post:{id}"),
        ]
        .map(|trigger| add(&trigger));
        let kept = store
            .add_commitment_even_if_closed("surveyor", &format!("ticket:{id}:parked"), "k", CAP)
            .unwrap();
        store.close_ticket(id).unwrap();

        for commitment in fired.into_iter().chain([kept.id]) {
            assert_eq!(state(&store, commitment), CommitmentState::Fired);
        }
        for commitment in met {
            assert_eq!(state(&store, commitment), CommitmentState::Met);
        }
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 4);
        for post in &posts {
            assert!(post.body.contains("ticket closed before "), "{}", post.body);
        }
        let listed = store.unlisted_met("surveyor").unwrap();
        assert_eq!(listed.iter().map(|c| c.id).collect::<Vec<_>>(), met);
        assert_eq!(
            crate::brief::met_line(&listed[0]),
            format!(
                "- {} (met, closed by yardd) ticket closed before ticket:{id}:parked: x\n",
                listed[0].name()
            )
        );
    }

    #[test]
    fn finishing_a_ticket_fires_closed_on_its_event_and_the_rest_by_the_close_rule() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let parked_one = store
            .add_commitment("surveyor", &format!("ticket:{id}:parked"), "p", CAP)
            .unwrap();
        let merged = store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), "m", CAP)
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
            .finish_ticket(held, None, |_| {
                Ok(("after_merge.done".to_string(), json!({"unblocked": []})))
            })
            .unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 2);
        assert_eq!(state(&store, parked_one.id), CommitmentState::Met);
        assert!(below(&posts[0]).starts_with(&merged.name()));
        assert!(below(&posts[0]).ends_with("ticket closed before ticket:t-1:merged"));
        assert!(below(&posts[1]).starts_with(&closed.name()));
        assert!(below(&posts[1]).ends_with("event: after_merge.done"));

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
            .finish_ticket(held, None, |_| Ok(("other.done".to_string(), json!({}))))
            .unwrap();
        let posts = due(&store, "flywheel");
        assert_eq!(posts.len(), 1);
        assert!(below(&posts[0]).ends_with(&format!("ticket closed before ticket:{two}:closed")));
    }

    /// t-1188: a question withdrawn with its ticket's close fires the asking
    /// role's `topic:<id>:closed` commitment (its `due` post is written) but
    /// starts no activation for the role; another resolution of a thread
    /// with such a commitment does.
    #[test]
    fn a_withdrawn_question_fires_its_topic_commitment_and_starts_no_activation() {
        use crate::store::{Activating, NewPost};

        let (store, _) = store();
        let mut routing = crate::store::testing::team();
        routing.activating.insert(
            "surveyor".to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 4,
                max_minutes: 60,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        let store = store.with_routing(routing);
        let id = ticket(&store, "one", &[]).id;
        let ask = || {
            let body = json!({"topic": "yard", "title": "Check it", "context": [],
                "options": [{"key": "A", "label": "Fine", "recommended": false,
                "for": [], "against": []}], "recommendation": "R"});
            store
                .new_post(&NewPost {
                    sender: "surveyor".to_string(),
                    addressee: Some("owner".to_string()),
                    kind: PostKind::Question,
                    ticket: Some(id),
                    reply_to: None,
                    body: body.to_string(),
                })
                .unwrap()
                .id
        };
        let woken = || -> i64 {
            store
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM activations WHERE role = 'surveyor'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let waits = |question: i64| {
            let trigger = format!("topic:{question}:closed");
            store
                .add_commitment("surveyor", &trigger, "hear it", CAP)
                .unwrap()
        };

        let withdrawn = ask();
        waits(withdrawn);
        store
            .withdraw_questions(id, "Withdrawn: t-1 closed")
            .unwrap();
        assert!(!store.topic(withdrawn).unwrap().open);
        assert_eq!(due(&store, "surveyor").len(), 1, "the commitment fired");
        assert_eq!(woken(), 0, "a withdrawal starts no activation");

        let own = ask();
        waits(own);
        store.withdraw_question(own, "surveyor", "Moot").unwrap();
        assert_eq!(due(&store, "surveyor").len(), 2);
        assert_eq!(woken(), 0, "the role's own withdrawal starts none either");

        let dismissed = ask();
        waits(dismissed);
        store.dismiss_waiting(&[dismissed]).unwrap();
        assert!(!store.topic(dismissed).unwrap().open);
        assert_eq!(due(&store, "surveyor").len(), 3, "the commitment fired");
        assert_eq!(woken(), 0, "the owner's dismiss starts none either");

        // The same commitment on a thread yardd resolves otherwise wakes it.
        let resolved = ask();
        waits(resolved);
        store.resolve_topic(resolved, "yardd", None).unwrap();
        assert_eq!(woken(), 1);
    }

    /// t-1188: a close withdraws only questions that are thread roots on its
    /// ticket. A question stored as a reply inside another ticket's thread
    /// (an older shape) leaves that thread alone, and an answered root is not
    /// withdrawn because another question in its thread waits.
    #[test]
    fn a_withdrawal_settles_only_a_root_question_of_its_ticket() {
        use crate::store::{NewPost, Post};

        let (store, _) = store();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        let ask = |on: TicketId| {
            store
                .new_post(&NewPost {
                    sender: "surveyor".to_string(),
                    addressee: Some("owner".to_string()),
                    kind: PostKind::Question,
                    ticket: Some(on),
                    reply_to: None,
                    body: "Keep it?".to_string(),
                })
                .unwrap()
        };
        // An older stored shape: a question to the owner posted as a reply.
        let reply_question = |root: &Post, on: TicketId| {
            store
                .insert_post(Post {
                    id: 0,
                    at: store.now(),
                    sender: "surveyor".to_string(),
                    addressee: "owner".to_string(),
                    kind: PostKind::Question,
                    ticket: Some(on),
                    reply_to: Some(root.id),
                    body: "And this?".to_string(),
                    topic: Some(root.id),
                    tags: Vec::new(),
                    fyi: Vec::new(),
                    decision: None,
                    detail: None,
                    card: None,
                    card_text: None,
                    card_answer: None,
                    turn: false,
                    revision: 1,
                    edited: false,
                })
                .unwrap()
        };
        let other = ask(two);
        reply_question(&other, one);
        let own = ask(one);

        let withdrawn = store
            .withdraw_questions(one, "Withdrawn: t-1 closed")
            .unwrap();

        assert_eq!(withdrawn, vec![own.id]);
        assert!(
            store.topic(other.id).unwrap().open,
            "t-2's thread was settled"
        );

        // An answered root with a second question waiting inside it stays.
        let answered = ask(one);
        store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Answer,
                ticket: Some(one),
                reply_to: Some(answered.id),
                body: "Yes".to_string(),
            })
            .unwrap();
        reply_question(&answered, one);
        assert!(
            store
                .withdraw_questions(one, "Withdrawn: t-1 closed")
                .unwrap()
                .is_empty()
        );
        let events = store.topic(answered.id).unwrap().replies;
        assert!(events.iter().all(|post| post.kind != PostKind::Event));

        // A waiting root on t-1 whose thread also holds a waiting question
        // on t-2, or on no ticket, is left whole: one event would settle both.
        let shared = ask(one);
        let inner = reply_question(&shared, two);
        let bare = ask(one);
        let untied = reply_question(&bare, one);
        store
            .conn
            .execute("UPDATE posts SET ticket = NULL WHERE id = ?1", [untied.id])
            .unwrap();
        assert!(
            store
                .withdraw_questions(one, "Withdrawn: t-1 closed")
                .unwrap()
                .is_empty()
        );
        for (root, question) in [(&shared, &inner), (&bare, &untied)] {
            let topic = store.topic(root.id).unwrap();
            assert!(topic.open, "the thread was settled");
            assert!(!topic.resolved);
            assert!(!topic.is_answered(question));
            assert!(topic.needs("owner").is_some(), "it left Needs you");
        }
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
            ("post:post", Trigger::Post(PostKind::Post, None)),
            ("post:question:t-4", Trigger::Post(PostKind::Question, t4)),
            ("post:alert:4", Trigger::Post(PostKind::Alert, t4)),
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

    /// `done` on a time trigger waits for its fire; `drop` and `done` on a
    /// ticket trigger do not (t-1070).
    #[test]
    fn done_on_an_unfired_time_trigger_is_refused_until_it_fires() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let at = store
            .add_commitment("surveyor", "at:1970-01-01T00:10Z", "remind", CAP)
            .unwrap();
        let refused = store
            .close_commitment(at.id, CommitmentState::Done, None)
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            format!(
                "C-{} is due at {} and has not fired; finish it after it \
                 fires, or drop it with --why",
                at.id,
                crate::store::shown_at(Timestamp(600_000))
            )
        );
        assert_eq!(
            store.commitment(at.id).unwrap().state,
            CommitmentState::Open
        );

        let every = store
            .add_repeating_commitment("surveyor", "every:1h", "sweep", CAP, BUDGET)
            .unwrap();
        let refused = store
            .close_commitment(every.id, CommitmentState::Done, None)
            .unwrap_err();
        assert!(
            refused.to_string().contains(&format!(
                "C-{} is due at {} and has not fired; finish it after it \
                 fires, or drop it with --why",
                every.id,
                crate::store::shown_at(Timestamp(3_600_000))
            )),
            "{refused}"
        );

        clock.advance(Duration::from_secs(600));
        assert_eq!(store.fire_due().unwrap().len(), 1);
        let done = store
            .close_commitment(at.id, CommitmentState::Done, Some("reminded"))
            .unwrap();
        assert_eq!(done.state, CommitmentState::Done);

        let later = store
            .add_commitment("surveyor", "in:10m", "remind again", CAP)
            .unwrap();
        let dropped = store
            .close_commitment(later.id, CommitmentState::Dropped, Some("moot"))
            .unwrap();
        assert_eq!(dropped.state, CommitmentState::Dropped);

        let on_ticket = store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), "rebase", CAP)
            .unwrap();
        let early = store
            .close_commitment(on_ticket.id, CommitmentState::Done, None)
            .unwrap();
        assert_eq!(early.state, CommitmentState::Done);
    }

    fn note(store: &Store, from: &str, to: &str, ticket: Option<TicketId>) -> Post {
        store
            .new_post(&crate::store::NewPost {
                sender: from.into(),
                addressee: Some(to.into()),
                kind: PostKind::Post,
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
            .add_commitment("surveyor", "post:post", "a", CAP)
            .unwrap();
        let on = store
            .add_commitment("surveyor", &format!("post:post:{id}"), "b", CAP)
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
            below(&posts[0]),
            format!("C-{}: a\ntrigger: post:post\npost: {}", any.id, first.id)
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
            .add_commitment("surveyor", &format!("post:post:{id}"), "x", CAP)
            .unwrap();
        store.close_ticket(id).unwrap();
        assert!(due(&store, "surveyor").is_empty());
        let met = store.unlisted_met("surveyor").unwrap();
        assert_eq!(
            met[0].trigger,
            format!("post:post:{id}"),
            "a post trigger about a closed ticket is met"
        );
        assert!(matches!(
            store.add_commitment("surveyor", &format!("post:post:{id}"), "x", CAP),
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
                kind: PostKind::Post,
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
        store.resolve_topic(other.id, "yardd", None).unwrap();
        assert!(due(&store, "surveyor").is_empty());

        let closed = store
            .resolve_topic(reply.id, "yardd", Some("done"))
            .unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 1);
        assert_eq!(
            below(&posts[0]),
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
                    kind: PostKind::Post,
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
        // A question inside a thread, as one written before t-695 stands.
        let question = store
            .insert_old_post(&crate::store::NewPost {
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
        store.resolve_topic(root.id, "yardd", None).unwrap();
        let refusals = [
            store.add_commitment("surveyor", &format!("topic:{}:closed", root.id), "x", CAP),
            store.add_commitment("surveyor", &format!("topic:{}:closed", alert.id), "x", CAP),
            store.add_commitment("surveyor", "topic:99:closed", "x", CAP),
        ];
        assert!(matches!(&refusals[0], Err(StoreError::Settled(id)) if *id == root.id));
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
            below(&fired[0]),
            format!(
                "C-{}: a\ntrigger: at:{due}\ntime: {due}",
                sooner.id,
                due = crate::store::shown_at(Timestamp(360_000))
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
            let shown = crate::store::shown_trigger(past);
            assert!(
                matches!(&error, StoreError::PastTime(t) if *t == shown),
                "{past}"
            );
            assert!(error.to_string().contains(&shown));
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
            .add_commitment("surveyor", "post:post", "x", CAP)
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
    fn post_due_is_refused_and_a_due_post_fires_no_commitment() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        for refused in [
            store.add_commitment("surveyor", "post:due", "a", CAP),
            store.add_commitment("surveyor", &format!("post:due:{id}"), "a", CAP),
            store.add_repeating_commitment("surveyor", "post:due", "a", CAP, BUDGET),
        ] {
            let error = refused.unwrap_err();
            assert!(error.to_string().contains("post:due is refused"), "{error}");
        }
        // One written before the refusal stays open through a fire.
        store
            .conn
            .execute(
                "INSERT INTO commitments (role, trigger, text, state, created_at, created_by)
                 VALUES ('surveyor', 'post:due', 'old', 'open', 0, 'surveyor')",
                [],
            )
            .unwrap();
        let merged = store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), "m", CAP)
            .unwrap();
        store
            .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();
        let [post] = due(&store, "surveyor").try_into().unwrap();
        assert!(below(&post).starts_with(&merged.name()));
        // A due promise is a turn message, in no console read (D-1512-1).
        assert!(post.turn);
        let old = store.commitments(Some("surveyor"), &[CommitmentState::Open]);
        assert_eq!(old.unwrap().len(), 1);
    }

    const BUDGET: Option<u64> = Some(1_000_000);

    fn repeat(store: &Store, role: &str, trigger: &str) -> Result<Commitment, StoreError> {
        store.add_repeating_commitment(role, trigger, "look", CAP, BUDGET)
    }

    #[test]
    fn a_repeating_trigger_is_a_star_ticket_a_post_kind_or_every_hour_or_more() {
        let (store, _) = store();
        for trigger in [
            "ticket:*:new",
            "ticket:*:closed",
            "ticket:*:merged",
            "ticket:*:parked",
            "ticket:*:parked:questions",
            "post:post",
            "every:1h",
            "every:2d",
        ] {
            let added = repeat(&store, "surveyor", trigger).unwrap();
            assert!(added.repeat, "{trigger}");
            assert_eq!((added.ticket, added.fires), (None, 0), "{trigger}");
        }
        let id = ticket(&store, "one", &[]).id;
        for (trigger, says) in [
            (format!("ticket:{id}:merged"), REPEAT_FORMS),
            (format!("post:post:{id}"), REPEAT_FORMS),
            ("topic:1:closed".to_string(), REPEAT_FORMS),
            ("at:2099-01-01T00:00Z".to_string(), REPEAT_FORMS),
            ("in:2h".to_string(), REPEAT_FORMS),
            ("every:".to_string(), REPEAT_FORMS),
            ("every:h".to_string(), REPEAT_FORMS),
            ("every:1s".to_string(), REPEAT_FORMS),
            ("every:59m".to_string(), "at least 1 hour"),
            ("every:120m".to_string(), "at least 1 hour"),
            ("every:0h".to_string(), "at least 1 hour"),
            ("every:0d".to_string(), "at least 1 hour"),
        ] {
            let error = repeat(&store, "flywheel", &trigger).unwrap_err();
            assert!(error.to_string().contains(says), "{trigger}: {error}");
        }
        // Without --repeat a repeating form is refused, and says so.
        for trigger in ["every:1h", "ticket:*:new", "ticket:*:parked"] {
            let error = store
                .add_commitment("flywheel", trigger, "x", CAP)
                .unwrap_err();
            assert!(error.to_string().contains("--repeat"), "{trigger}: {error}");
        }
        assert_eq!(count(&store), 8);
    }

    #[test]
    fn a_role_with_no_budget_is_refused_naming_the_limit() {
        let (store, _) = store();
        let error = store
            .add_repeating_commitment("surveyor", "every:1h", "x", CAP, None)
            .unwrap_err();
        assert!(
            error.to_string().contains("no max_tokens_per_day"),
            "{error}"
        );
        assert_eq!(count(&store), 0);
    }

    #[test]
    fn the_eleventh_repeating_commitment_is_refused_naming_the_ten() {
        let (store, _) = store();
        for _ in 0..REPEAT_MAX {
            repeat(&store, "surveyor", "post:post").unwrap();
        }
        // One-shot ones and another role's do not count toward the ten.
        store
            .add_commitment("surveyor", "post:alert", "x", CAP)
            .unwrap();
        repeat(&store, "flywheel", "post:post").unwrap();
        let error = repeat(&store, "surveyor", "post:post").unwrap_err();
        let text = error.to_string();
        assert!(text.contains("the most a role may hold (10)"), "{text}");
        assert!(
            text.contains("C-1, C-2") && text.contains("C-10;"),
            "{text}"
        );
        assert!(!text.contains("C-11"), "{text}");
        // Dropping one makes room.
        store
            .close_commitment(3, CommitmentState::Dropped, Some("noise"))
            .unwrap();
        repeat(&store, "surveyor", "post:post").unwrap();
    }

    #[test]
    fn a_repeating_commitment_fires_on_every_match_and_stays_open_until_dropped() {
        let (store, _) = store();
        let parks = repeat(&store, "surveyor", "ticket:*:parked:ci_failed").unwrap();
        let news = repeat(&store, "surveyor", "ticket:*:new").unwrap();
        let notes = repeat(&store, "surveyor", "post:post").unwrap();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        store
            .append_event(one, "parked", &parked("ci_failed"))
            .unwrap();
        store
            .append_event(two, "parked", &parked("job_failed"))
            .unwrap();
        store
            .append_event(two, "parked", &parked("ci_failed"))
            .unwrap();
        note(&store, "owner", "surveyor", Some(one));
        note(&store, "owner", "all", None);
        // Its own post to all matches too.
        note(&store, "surveyor", "all", None);

        let posts = due(&store, "surveyor");
        let bodies: Vec<&str> = posts.iter().map(|post| post.body.as_str()).collect();
        assert_eq!(posts.len(), 7, "{bodies:#?}");
        assert_eq!(
            below(&posts[0]),
            format!(
                "C-{}: look\ntrigger: ticket:*:new\nnew ticket: {one}",
                news.id
            )
        );
        assert_eq!(posts[2].ticket, Some(one));
        assert!(posts[2].body.ends_with(&format!("event: parked on {one}")));
        assert_eq!(posts[3].ticket, Some(two));
        for (c, fires) in [(&parks, 2), (&news, 2), (&notes, 3)] {
            let now = store.commitment(c.id).unwrap();
            assert_eq!((now.state, now.fires), (CommitmentState::Open, fires));
        }
        assert_eq!(
            store.commitment(notes.id).unwrap().fired_post,
            Some(posts[6].id)
        );

        // Done is refused and says to drop it; drop ends it.
        let error = store
            .close_commitment(parks.id, CommitmentState::Done, None)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("yard commitment drop C-{} --why", parks.id)),
            "{error}"
        );
        store
            .close_commitment(parks.id, CommitmentState::Dropped, Some("enough"))
            .unwrap();
        store
            .append_event(one, "parked", &parked("ci_failed"))
            .unwrap();
        assert_eq!(due(&store, "surveyor").len(), 7);
    }

    #[test]
    fn every_fires_on_each_period_from_add_time_and_once_after_a_gap() {
        let (store, clock) = store();
        let hourly = repeat(&store, "surveyor", "every:1h").unwrap();
        assert_eq!(hourly.fire_at, Some(Timestamp(1_000 + 3_600_000)));
        for hour in 1..=3 {
            clock.advance(Duration::from_secs(3_599));
            assert!(store.fire_due().unwrap().is_empty(), "hour {hour}");
            clock.advance(Duration::from_secs(1));
            assert_eq!(store.fire_due().unwrap().len(), 1, "hour {hour}");
            assert!(store.fire_due().unwrap().is_empty(), "hour {hour}");
        }
        // Five periods pass unseen: one fire, and the next on the grid.
        clock.advance(Duration::from_secs(5 * 3_600 + 60));
        assert_eq!(store.fire_due().unwrap().len(), 1);
        assert!(store.fire_due().unwrap().is_empty());
        let now = store.commitment(hourly.id).unwrap();
        assert_eq!(now.fires, 4);
        assert_eq!(now.state, CommitmentState::Open);
        assert_eq!(now.fire_at, Some(Timestamp(1_000 + 9 * 3_600_000)));
    }

    #[test]
    fn commitment_tokens_sum_the_activations_its_fires_started() {
        let (store, _) = store();
        let added = repeat(&store, "surveyor", "post:post").unwrap();
        let insert = |role: &str, subject: &str, usage: [Option<i64>; 4]| {
            store
                .conn
                .execute(
                    "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                         queued_at, tokens_in, cache_read, cache_write, tokens_out)
                     VALUES (?1, 'due', ?2, 'ended', 'settled', 0, ?3, ?4, ?5, ?6)",
                    rusqlite::params![role, subject, usage[0], usage[1], usage[2], usage[3]],
                )
                .unwrap();
        };
        let id = added.id.to_string();
        insert("surveyor", &id, [Some(1), Some(10), Some(100), Some(1000)]);
        insert("surveyor", &id, [Some(2), None, None, None]);
        insert("surveyor", "P-1", [Some(5), None, None, None]);
        insert("flywheel", &id, [Some(7), None, None, None]);
        assert_eq!(store.commitment_tokens(&added).unwrap(), 1113);
    }

    /// A store where `surveyor` takes a stopped park, and it and `flywheel`
    /// are both woken by any park.
    fn stops() -> Store {
        use crate::store::Activating;

        let mut routing = crate::store::testing::team();
        routing
            .parks
            .insert("stopped".to_string(), "surveyor".to_string());
        for role in ["surveyor", "flywheel"] {
            routing.roles.push(role.to_string());
            routing.activating.insert(
                role.to_string(),
                Activating {
                    wake_on: vec!["ticket:*:parked".to_string()],
                    max_parallel: 4,
                    max_minutes: 60,
                    max_tokens_per_day: None,
                    improve_every_hours: 0,
                    always_max_bytes: 8000,
                },
            );
        }
        store().0.with_routing(routing)
    }

    /// Park `id` as stopped, by `by`'s stop of its job when given.
    fn stop(store: &Store, id: TicketId, by: Option<&str>) {
        if let Some(by) = by {
            store
                .append_event(id, "job.stopped", &json!({"job": 1, "by": by}))
                .unwrap();
        }
        crate::dispatcher::park_here(store, id, ParkReason::Stopped, "stopped".to_string())
            .unwrap();
    }

    /// The kinds of run `role` has queued on `id`, sorted.
    fn runs(store: &Store, role: &str, id: TicketId) -> Vec<String> {
        let mut kinds: Vec<String> = store
            .activations(Some(role), None)
            .unwrap()
            .into_iter()
            .filter(|run| run.ticket == Some(id))
            .map(|run| run.subject.split(':').next().unwrap().to_string())
            .collect();
        kinds.sort();
        kinds
    }

    #[test]
    fn a_roles_own_stop_starts_no_run_of_it_and_another_stop_does() {
        for by in [Some("surveyor"), Some("flywheel"), Some("owner"), None] {
            let store = stops();
            let id = ticket(&store, "one", &[]).id;
            stop(&store, id, by);
            // Recorded and addressed to its taker, whoever stopped it.
            let event = store.events(id).unwrap().pop().unwrap();
            assert_eq!(event.name, "parked");
            assert_eq!(event.payload["for"], "surveyor");
            assert_eq!(event.payload["stopped_by"].as_str(), by);
            for role in ["surveyor", "flywheel"] {
                let expected: &[&str] = match role {
                    _ if by == Some(role) => &[],
                    "surveyor" => &["due", "park"],
                    _ => &["due"],
                };
                assert_eq!(
                    runs(&store, role, id),
                    expected,
                    "{role}, stopped by {by:?}"
                );
            }
        }
    }

    /// The conductor parks the interrupted job again after the park was moved
    /// back to the role that stopped it: that repeat is not its own stop.
    #[test]
    fn a_park_repeated_after_a_move_is_not_the_stoppers_own_stop() {
        let store = stops();
        let id = ticket(&store, "one", &[]).id;
        stop(&store, id, Some("surveyor"));
        // A repeat before any move still is.
        stop(&store, id, None);
        assert!(runs(&store, "surveyor", id).is_empty());
        for to in ["flywheel", "surveyor"] {
            store
                .move_park(id, to, "flywheel", Some("yours"), || Ok(()))
                .unwrap();
        }
        let trigger = format!("ticket:{id}:parked:stopped");
        let own = store
            .add_commitment("surveyor", &trigger, "look", CAP)
            .unwrap()
            .id;

        stop(&store, id, None);

        let event = store.events(id).unwrap().pop().unwrap();
        assert_eq!(event.payload["for"], "surveyor");
        assert!(event.payload["stopped_by"].is_null());
        assert!(runs(&store, "surveyor", id).contains(&"due".to_string()));
        let fired = store
            .commitments(Some("surveyor"), &[CommitmentState::Fired])
            .unwrap();
        assert_eq!(fired.iter().map(|c| c.id).collect::<Vec<_>>(), [own]);
    }

    #[test]
    fn a_roles_own_stop_meets_its_commitments_and_fires_another_roles() {
        let store = stops();
        let id = ticket(&store, "one", &[]).id;
        let one_shot = |role: &str, trigger: &str| {
            store.add_commitment(role, trigger, "look", CAP).unwrap().id
        };
        let own = [
            one_shot("surveyor", &format!("ticket:{id}:parked:stopped")),
            one_shot("surveyor", "post:park"),
        ];
        let repeating = ["ticket:*:parked", "post:park"].map(|trigger| {
            store
                .add_repeating_commitment("surveyor", trigger, "look", CAP, Some(1000))
                .unwrap()
                .id
        });
        let other = one_shot("flywheel", &format!("ticket:{id}:parked"));

        stop(&store, id, Some("surveyor"));

        let held = |role: &str, id: i64| {
            store
                .commitments(
                    Some(role),
                    &[
                        CommitmentState::Open,
                        CommitmentState::Done,
                        CommitmentState::Fired,
                    ],
                )
                .unwrap()
                .into_iter()
                .find(|commitment| commitment.id == id)
                .unwrap()
        };
        for id in own {
            let met = held("surveyor", id);
            assert_eq!(met.state, CommitmentState::Done, "{}", met.trigger);
            assert_eq!(met.closed_text.as_deref(), Some("met by your own stop"));
            assert_eq!(met.fired_post, None);
        }
        for id in repeating {
            let kept = held("surveyor", id);
            assert_eq!(kept.state, CommitmentState::Open, "{}", kept.trigger);
            assert_eq!(kept.fires, 0, "{}", kept.trigger);
        }
        assert!(due(&store, "surveyor").is_empty());
        assert!(runs(&store, "surveyor", id).is_empty());
        assert_eq!(held("flywheel", other).state, CommitmentState::Fired);
        assert_eq!(due(&store, "flywheel").len(), 1);
    }
}
