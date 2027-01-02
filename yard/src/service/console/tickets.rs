//! The ticket reads of the console API: `GET /api/tickets` and
//! `GET /api/tickets/{id}` (`docs/design/console-api.md`). Everything comes
//! from the store and `position()` over the events; GitHub is not read, so
//! the position is the one a pass would derive before it reads the PR.
//! Ticket detail lives in `tickets/detail.rs`, body parsing in `tickets/body.rs`,
//! list and System counts in `tickets/list.rs`, and step and event wording in
//! `tickets/words.rs`. Edit this module for the remaining ticket reads.

mod body;
pub(super) mod changes;
mod detail;
mod list;
mod words;

pub(crate) use detail::one;
pub(super) use detail::threads;
pub(crate) use list::{Filter, list, open_figures, waiting};

pub(super) use words::park_reason;
use words::{derived, doing, park_words, position};
pub(crate) use words::{doing_of, step_of, step_text};

pub(crate) use body::{done_when, heading, intro, section};

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::conductor::{Event, Facts, Position, Shape, Step, place};
use crate::dispatcher::STOPS;
use crate::ports::job_runner::JobKind;
use crate::store::{
    DecisionKind, Effective, EventRow, ExternalHold, Hold, OWNER, Store, StoreError, Ticket,
    TicketEdit, TicketKind, TicketState,
};
use crate::types::{TicketId, Timestamp};

/// Owner's session write of ticket text. The caller holds the write transaction.
pub(super) fn edit(
    store: &Store,
    id: &str,
    body: &[u8],
) -> Result<(Value, Option<i64>), super::writes::Refusal> {
    use super::writes::{self, Refusal};
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Edit {
        at: i64,
        title: Option<String>,
        body: Option<String>,
        #[serde(default)]
        running: bool,
    }
    let edit: Edit = writes::parse(body)?;
    let id = writes::ticket_id(id)?;
    let before = store.ticket(id)?;
    if before.state == TicketState::Closed {
        return Err(Refusal::coded(409, "closed", "The ticket is closed"));
    }
    if edit.at != before.revision {
        let mut refusal = Refusal::new(409, "stale");
        refusal.fields.extend([
            ("revision".into(), json!(before.revision)),
            ("title".into(), json!(before.title)),
            ("body".into(), json!(before.body)),
        ]);
        return Err(refusal);
    }
    if let Some(title) = &edit.title {
        let length = title.chars().count();
        let max = crate::config::DEFAULT_TITLE_MAX;
        if length > max {
            return Err(Refusal::coded(
                400,
                "title",
                &format!("the title is {length} characters, over the limit of {max}"),
            ));
        }
    }
    if edit.title.as_deref().unwrap_or(&before.title) == before.title
        && edit.body.as_deref().unwrap_or(&before.body) == before.body
    {
        return Ok((
            json!({"ok": true, "revision": before.revision, "text": "No changes"}),
            None,
        ));
    }
    if !edit.running
        && !store.unfinished_jobs(id)?.is_empty()
        && !store.questions_only_unfinished(id)?
    {
        return Err(Refusal::confirm(vec![
            "The running job keeps the old text".to_string(),
        ]));
    }
    let (ticket, row) = store.edit_ticket(
        id,
        &TicketEdit {
            at: Some(edit.at),
            title: edit.title.as_deref(),
            body: edit.body.as_deref(),
            by: OWNER,
            running: edit.running,
        },
    )?;
    Ok((
        json!({"ok": true, "revision": ticket.revision, "text": if row.payload["questions_rerun"] == true { "Ticket edited; the questions step will read the new text" } else { "Ticket edited" }}),
        None,
    ))
}

/// The events that close a ticket: a merge's after-merge step, or a close
/// asked for with no merge.
const CLOSES: [&str; 2] = ["after_merge.done", "close.requested"];

/// Midnight, in the owner's time zone (that of the store's clock), of the day
/// the store's `now` is in: "today" starts here.
pub(crate) fn start_of_day(store: &Store) -> Timestamp {
    store.today().start
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Flight,
    Parked,
    Ready,
    Done,
}

impl Group {
    fn word(self) -> &'static str {
        match self {
            Group::Flight => "flight",
            Group::Parked => "parked",
            Group::Ready => "ready",
            Group::Done => "done",
        }
    }
}

/// One ticket read from the store: what both endpoints need.
struct Read {
    ticket: Ticket,
    /// Its shape on its repo's pipeline.
    shape: Shape,
    facts: Facts,
    /// When its last event was written, if it has one.
    last_at: Option<Timestamp>,
    /// Its last event that is not an annotation.
    record: Option<EventRow>,
    /// For a closed ticket: the PR it merged by.
    merged_pr: Option<i64>,
    /// `None` for an open ticket that is blocked or held and unclaimed: it
    /// belongs to no segment of the frozen page.
    group: Option<Group>,
    /// The open tickets blocking it; empty for a closed ticket.
    blockers: Vec<TicketId>,
    /// When it closed, for a done ticket: its last `after_merge.done` or
    /// `close.requested`.
    closed_at: Option<Timestamp>,
    /// For a ticket in flight: the host whose `host:<name>:harness` wait it
    /// holds (D-164-1).
    harness_wait: Option<String>,
    /// For an open ticket on a pipeline with a `group` node: its started
    /// jobs, which name the members that run.
    running: Vec<(JobKind, Option<String>)>,
}

fn read(store: &Store, ticket: Ticket, ready: &[TicketId]) -> Result<Read, StoreError> {
    let crate::store::ticket_state::Lenient {
        last_at,
        record,
        facts,
    } = store.lenient(ticket.id)?;
    // The history keeps a close a reopen undid: only a closed ticket has one.
    let closing = match ticket.state {
        TicketState::Closed => {
            store.events_named(ticket.id, &[CLOSES[0], CLOSES[1], "merge.done"])?
        }
        _ => Vec::new(),
    };
    let closed_at = closing
        .iter()
        .rev()
        .find(|row| CLOSES.contains(&row.name.as_str()))
        .map(|row| row.at);
    let merged_pr = closing
        .iter()
        .rev()
        .find_map(|row| match Event::lenient(row) {
            Event::Merged { pr, .. } => Some(pr.0),
            _ => None,
        });
    let blockers = if ticket.state == TicketState::Closed {
        Vec::new()
    } else {
        store.open_blockers(ticket.id)?
    };
    let group = if ticket.state == TicketState::Closed {
        Some(Group::Done)
    } else if store.is_claimed(ticket.id)? {
        match &record {
            Some(last) if STOPS.contains(&last.name.as_str()) => Some(Group::Parked),
            _ => Some(Group::Flight),
        }
    } else if blockers.is_empty() && ready.contains(&ticket.id) {
        Some(Group::Ready)
    } else if facts.close_reason.is_some() {
        // A close request drops the claim, and the closing pass is in flight.
        Some(Group::Flight)
    } else {
        // Blocked or held, and unclaimed.
        None
    };
    let harness_wait = match group {
        Some(Group::Flight) => store
            .conditions_held(ticket.id)?
            .iter()
            .find_map(|name| crate::store::harness_host(name).map(String::from)),
        _ => None,
    };
    let shape = store.shape(&ticket);
    let running = match shape.pipeline.has_group() && ticket.state != TicketState::Closed {
        true => store.started_jobs(ticket.id)?,
        false => Vec::new(),
    };
    Ok(Read {
        shape,
        running,
        ticket,
        facts,
        last_at,
        record,
        merged_pr,
        group,
        blockers,
        closed_at,
        harness_wait,
    })
}

/// A list row's `state`: its group's, and for an open ticket in none, blocked
/// while an open ticket blocks it, else held while a hold has not ended, else
/// ready (D-713-1).
fn state(read: &Read, held: bool) -> &'static str {
    match read.group {
        Some(Group::Done) => "done",
        Some(Group::Flight) => "running",
        Some(Group::Parked) => "parked",
        Some(Group::Ready) => "ready",
        None if !read.blockers.is_empty() => "blocked",
        None if held => "held",
        None => "ready",
    }
}

/// The external holds a ticket waits on: a closed one waits on nothing.
fn external(store: &Store, ticket: &Ticket) -> Result<Vec<ExternalHold>, StoreError> {
    match ticket.state {
        TicketState::Closed => Ok(Vec::new()),
        _ => store.external_holds(ticket.id),
    }
}

/// A request-local, lazily read ready list shared by ticket cards.
#[derive(Default)]
pub(super) struct ReadyList(Option<Vec<TicketId>>);

impl ReadyList {
    fn get(&mut self, store: &Store) -> Result<&[TicketId], StoreError> {
        if self.0.is_none() {
            self.0 = Some(
                store
                    .ready_list()?
                    .into_iter()
                    .map(|ticket| ticket.id)
                    .collect(),
            );
        }
        Ok(self.0.get_or_insert_default())
    }
}

/// One ticket's `state`, as `GET /api/tickets` gives it.
pub(super) fn state_with_ready(
    store: &Store,
    ticket: Ticket,
    ready: &mut ReadyList,
) -> Result<&'static str, StoreError> {
    let ready = ready.get(store)?;
    let held = ticket.state != TicketState::Closed
        && (!store.holds(ticket.id)?.is_empty() || !external(store, &ticket)?.is_empty());
    Ok(state(&read(store, ticket, ready)?, held))
}

#[cfg(test)]
fn state_of(store: &Store, ticket: Ticket) -> Result<&'static str, StoreError> {
    state_with_ready(store, ticket, &mut ReadyList::default())
}

/// A ticket's group is its title prefix before a number, or its repo.
pub(crate) fn group(_store: &Store, ticket: &Ticket) -> Result<String, StoreError> {
    Ok(title_group(&ticket.title)
        .unwrap_or_else(|| repo_name(&ticket.repo))
        .to_string())
}

/// The words before the number of a title that reads `<words> <n>: <rest>`.
/// The number is digits, which a series' capital letters may lead (`R20`);
/// the words are what comes before it, at least one.
fn title_group(title: &str) -> Option<&str> {
    let (head, _) = title.split_once(": ")?;
    let (words, number) = head.trim_end().rsplit_once(' ')?;
    let digits = number.trim_start_matches(|c: char| c.is_ascii_uppercase());
    let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    let words = words.trim();
    (is_number && !words.is_empty()).then_some(words)
}

/// One `running[]` entry on `GET /api/system`: a ticket on `host` with a job
/// running or a lane held and not parked. `step` is where it is in words;
/// `since` is when its newest job still running started, else its newest
/// run, else its last record.
pub(crate) fn running(
    store: &Store,
    ticket: TicketId,
    host: &str,
    stuck_before: Timestamp,
) -> Result<Value, StoreError> {
    let read = read(store, store.ticket(ticket)?, &[])?;
    let jobs = store.unfinished_jobs(ticket)?;
    // A job started before `stuck_before` is one `stuck` counts: the page
    // names its ticket.
    let stuck = jobs.iter().any(|job| job.started_at < stuck_before);
    let since = match jobs.last() {
        Some(job) => job.started_at,
        None => match store.runs(ticket)?.last() {
            Some(run) => run.started_at,
            None => read.last_at.unwrap_or(read.ticket.created_at),
        },
    };
    Ok(json!({
        "ticket": ticket.to_string(),
        "title": read.ticket.title,
        "group": group(store, &read.ticket)?,
        "step": doing(&read),
        "host": crate::config::shown_host(host),
        "since": since.0,
        "stuck": stuck,
    }))
}

fn summary(read: &Read, effective: &BTreeMap<TicketId, Effective>) -> Value {
    let (position, tone) = position(read);
    let ticket = &read.ticket;
    // A closed ticket has only its own level (order.md, section 3).
    let found = effective.get(&ticket.id);
    let level = found.map_or(ticket.priority, |found| found.level);
    // The ticket whose level is in effect, when it is neither the ticket's
    // own nor its `fixes_main` mark's: an inherited time on a ticket that is
    // urgent itself names no other ticket.
    let from = found
        .filter(|found| found.fixes_main_at.is_none() && found.level != ticket.priority)
        .and_then(|found| found.from);
    json!({
        "id": read.ticket.id.to_string(),
        "repo": repo_name(&read.ticket.repo),
        "title": read.ticket.title,
        // The owner-facing line under the title (descriptions.md, section
        // 3), or null for a ticket not given one yet: then no line shows.
        "summary": read.ticket.summary,
        "visible": read.ticket.visible,
        "group": read.group.map(Group::word),
        "position": position,
        "tone": tone,
        // A ticket a self-improvement run filed carries `improve`.
        "labels": read.ticket.labels,
        "milestone": read.ticket.milestone,
        // Its priority (order.md, sections 2 to 4; console-api.md,
        // Amendment 23's "urgent" chip).
        "priority": ticket.priority,
        "priority_effective": level,
        "priority_by": ticket.priority_by,
        "priority_why": ticket.priority_why,
        "priority_from": from.map(|from| from.to_string()),
        "fixes_main": ticket.fixes_main,
        "fixes_main_by": ticket.fixes_main_by,
        "fixes_main_why": ticket.fixes_main_why,
    })
}

/// `owner/name` → `name`.
pub(crate) fn repo_name(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

#[cfg(test)]
mod tests;
