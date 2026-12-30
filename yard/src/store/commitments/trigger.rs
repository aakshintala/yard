//! Commitment trigger types and parsing. Edit for trigger forms and matching.

use super::*;
use crate::store::activations::WakeOn;
use crate::values::step::ParkReason;
use serde::{Deserialize, Serialize};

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

/// Which releases a `release:` trigger counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    /// Neither pre-releases nor nightlies.
    Stable,
    /// Pre-releases too, not nightlies.
    Prerelease,
    /// Nightlies too, pre-releases or not; other pre-releases not.
    Nightly,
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
    /// A published release of the ticket's repo holds its merge commit
    /// (`shipped.rs`).
    Released { ticket: TicketId, counts: Counts },
    /// The dispatcher's tick that finds a lane or build slot free on the
    /// connected host with this name.
    HostFree(String),
    /// The start of a `yardd` run on another version than the last run's.
    DeployDone,
}

impl Trigger {
    /// Parse a trigger in its stored form: any form but `in:`. A ticket is
    /// `t-<n>` or `<n>`. Any other form is refused with the list of forms.
    pub(crate) fn parse(written: &str) -> Result<Trigger, StoreError> {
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
            (Some("release"), (counts, None, _)) => Trigger::Released {
                ticket: ticket(id)?,
                counts: match counts {
                    None => Counts::Stable,
                    Some("prerelease") => Counts::Prerelease,
                    Some("nightly") => Counts::Nightly,
                    Some(_) => return Err(bad()),
                },
            },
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
    pub(crate) fn ticket(&self) -> Option<TicketId> {
        match self {
            Trigger::Closed(ticket)
            | Trigger::Merged(ticket)
            | Trigger::Parked(ticket, _)
            | Trigger::Live(ticket)
            | Trigger::TicketJobEnded(ticket)
            | Trigger::CiEnded(ticket)
            | Trigger::Released { ticket, .. } => Some(*ticket),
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
    pub(in crate::store) fn matches(&self, event: &EventRow) -> bool {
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
    pub(in crate::store) fn matches_post(&self, role: &str, post: &Post) -> bool {
        match self {
            Trigger::Post(kind, ticket) => {
                post.kind == *kind
                    && (post.addressee == role || post.addressee == "all")
                    && ticket.is_none_or(|ticket| post.ticket == Some(ticket))
            }
            Trigger::TopicClosed(root) => {
                post.topic == Some(*root)
                    && (post.kind == PostKind::Answer || super::super::resolves(post))
            }
            _ => false,
        }
    }
}

/// What a repeating commitment waits for: a `wake_on` form with `*` for the
/// ticket or `post:<kind>`, or `every:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Repeating {
    Wake(WakeOn),
    /// Every this many ms from add time.
    Every(i64),
}

impl Repeating {
    /// Parse a repeating trigger. Refused, naming the limit: `post:due`,
    /// `every:` under one hour, and any form that could match only once.
    pub(super) fn parse(written: &str) -> Result<Repeating, StoreError> {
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
