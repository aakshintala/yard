//! The ticket reads of the console API: `GET /api/tickets` and
//! `GET /api/tickets/{id}` (`docs/design/console-api.md`). Everything comes
//! from the store and `position()` over the events; GitHub is not read, so
//! the position is the one a pass would derive before it reads the PR.
//! Ticket body parsing lives in `tickets/body.rs` and step and event wording
//! in `tickets/words.rs`; edit this module for the remaining ticket reads.

mod body;
mod words;

pub(super) use words::park_reason;
use words::{capitalised, current, derived, doing, park_words, position, stop};
pub(crate) use words::{doing_of, step_of, step_text};

use body::other_sections;
pub(crate) use body::{done_when, heading, intro, section};

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::phases::{Tail, phases};
use crate::conductor::{Event, Facts, ParkReport, Position, Shape, Step, place};
use crate::config::Models;
use crate::dispatcher::STOPS;
use crate::ports::job_runner::JobKind;
use crate::store::{
    Cause, DecisionKind, Effective, EventRow, ExternalHold, FindingState, Hold, OWNER, PostFilter,
    PostKind, Spent, Store, StoreError, Ticket, TicketEdit, TicketKind, TicketState, UNKNOWN_FILER,
};
use crate::types::{FindingId, TicketId, Timestamp};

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
    if !edit.running && !store.unfinished_jobs(id)?.is_empty() {
        return Err(Refusal::confirm(vec![
            "The running job keeps the old text".to_string(),
        ]));
    }
    let (ticket, _) = store.edit_ticket(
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
        json!({"ok": true, "revision": ticket.revision, "text": "Ticket edited"}),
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
    rows: Vec<EventRow>,
    events: Vec<Event>,
    facts: Facts,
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
    let rows = store.events(ticket.id)?;
    let events: Vec<Event> = rows
        .iter()
        .map(|row| {
            Event::from_row(row).unwrap_or_else(|_| Event::Other {
                name: row.name.clone(),
                payload: row.payload.clone(),
            })
        })
        .collect();
    let facts = Facts::fold(&events);
    // The history keeps a close a reopen undid: only a closed ticket has one.
    let closed_at = rows
        .iter()
        .rev()
        .find(|row| CLOSES.contains(&row.name.as_str()))
        .map(|row| row.at)
        .filter(|_| ticket.state == TicketState::Closed);
    let blockers = if ticket.state == TicketState::Closed {
        Vec::new()
    } else {
        store.open_blockers(ticket.id)?
    };
    let group = if ticket.state == TicketState::Closed {
        Some(Group::Done)
    } else if store.is_claimed(ticket.id)? {
        match crate::store::last_record(&rows) {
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
        rows,
        events,
        facts,
        group,
        blockers,
        closed_at,
        harness_wait,
    })
}

/// The closed tickets one `GET /api/tickets?state=closed` page holds.
pub(crate) const CLOSED_PAGE: usize = 50;

/// What `GET /api/tickets` lists: the open tickets, or one page of the
/// closed ones newest closed first, from after `before` (D-1189-1), of
/// every repository or of `repo` (`owner/name`) alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Filter {
    Open,
    Closed {
        before: Option<TicketId>,
        repo: Option<String>,
    },
}

impl Filter {
    /// The filter of a query string: none, `state=open`, or `state=closed`
    /// with an optional `before=t-<n>` and `repo=<owner/name>`. `None` for
    /// any other key or value.
    pub(crate) fn parse(query: &str) -> Option<Filter> {
        let (mut state, mut before, mut repo) = (None, None, None);
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            match pair.split_once('=')? {
                ("state", "open") if state.is_none() => state = Some(false),
                ("state", "closed") if state.is_none() => state = Some(true),
                ("before", id) if before.is_none() => before = Some(id.parse().ok()?),
                ("repo", name) if repo.is_none() && !name.is_empty() => {
                    repo = Some(name.to_string());
                }
                _ => return None,
            }
        }
        match (state, before, repo) {
            (Some(true), before, repo) => Some(Filter::Closed { before, repo }),
            (_, None, None) => Some(Filter::Open),
            _ => None,
        }
    }
}

/// The reads for every open ticket, newest first within each group: flight,
/// parked, ready, then those blocked or held.
fn read_open(store: &Store) -> Result<Vec<Read>, StoreError> {
    let ready: Vec<TicketId> = store.ready_list()?.iter().map(|t| t.id).collect();
    let mut reads = Vec::new();
    for ticket in store.open_tickets()? {
        reads.push(read(store, ticket, &ready)?);
    }
    reads.sort_by_key(|read| {
        // Blocked and held tickets come after ready.
        let segment = read.group.map_or(3, |group| group as u8);
        (segment, Reverse(read.ticket.id.0))
    });
    Ok(reads)
}

/// `GET /api/tickets`: the open tickets, or one page of the closed ones,
/// with the fields the Tickets place draws, filters and sorts by (D-713-1,
/// D-1189-1). A closed page carries `next_before`, the cursor of the page
/// after it, null on the last. `None` when `before` names no closed ticket.
pub(crate) fn list(store: &Store, filter: Filter) -> Result<Option<Value>, StoreError> {
    let (reads, next_before) = match filter {
        Filter::Open => (read_open(store)?, None),
        Filter::Closed { before, ref repo } => {
            let Some(page) = store.closed_page(before, repo.as_deref(), CLOSED_PAGE)? else {
                return Ok(None);
            };
            let next = (page.len() == CLOSED_PAGE)
                .then(|| page.last().map(|ticket| ticket.id.to_string()))
                .flatten();
            let mut reads = Vec::new();
            for ticket in page {
                reads.push(read(store, ticket, &[])?);
            }
            (reads, next)
        }
    };
    let effective = store.effective_priorities()?;
    let ranks: BTreeMap<(String, String), i64> = store
        .milestone_ranks()?
        .into_iter()
        .map(|(repo, name, rank)| ((repo, name), rank))
        .collect();
    // Each parked ticket's open park, for the row's taker, cause and age.
    let mut parks: BTreeMap<TicketId, crate::store::Park> = BTreeMap::new();
    for park in store.parks()? {
        parks.entry(park.ticket).or_insert(park);
    }
    let mut tickets = Vec::new();
    for read in reads {
        let mut row = summary(&read, &effective);
        let ticket = &read.ticket;
        let open = ticket.state != TicketState::Closed;
        let holds = if open {
            store.holds(ticket.id)?
        } else {
            Vec::new()
        };
        let held = !holds.is_empty() || !external(store, ticket)?.is_empty();
        let hold_until = holds.iter().find_map(|hold| match hold {
            Hold::Date { until } => Some(until.0),
            _ => None,
        });
        let rank = ticket
            .milestone
            .as_ref()
            .and_then(|name| ranks.get(&(ticket.repo.clone(), name.clone())));
        // A running ticket's host: the host of its newest run.
        let host = match read.group {
            Some(Group::Flight) => store.runs(ticket.id)?.pop().map(|run| run.host),
            _ => None,
        };
        let park = parks
            .get(&ticket.id)
            .filter(|_| read.group == Some(Group::Parked));
        let fields = json!({
            "state": state(&read, held),
            "created_at": ticket.created_at.0,
            "host": host,
            "park": park.map(|park| json!({
                "taker": park.taker,
                "reason": park_words(&park.reason),
                "cause": park.cause,
                "since": park.since.0,
            })),
            // A sweep is a task to the list: it filters by task or bug.
            "kind": if ticket.kind == TicketKind::Bug { "bug" } else { "task" },
            "pr": read.facts.pr.filter(|_| open).map(|pr| pr.0),
            "hold_until": hold_until,
            "external": external(store, ticket)?,
            "blocked_by": read.blockers.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "updated_at": read.rows.last().map_or(ticket.created_at.0, |row| row.at.0),
            "milestone_rank": rank,
            "repo_full": ticket.repo,
        });
        if let (Value::Object(row), Value::Object(fields)) = (&mut row, fields) {
            row.extend(fields);
        }
        tickets.push(row);
    }
    Ok(Some(match filter {
        Filter::Open => json!({ "tickets": tickets }),
        Filter::Closed { .. } => json!({ "tickets": tickets, "next_before": next_before }),
    }))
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

/// `merging` on `GET /api/system`: the tickets in flight at the merge step
/// (`now`), and those at the CI wait that would go to it once CI passes on
/// their head (`waiting`): every review approves, as after a merge of main.
pub(crate) fn merging(store: &Store) -> Result<Value, StoreError> {
    let (mut now, mut waiting) = (0, 0);
    // Open tickets only: a closed one is never in flight, and reading every
    // closed ticket's history was most of `GET /api/system` (t-1189).
    for read in read_open(store)?
        .iter()
        .filter(|read| read.group == Some(Group::Flight))
    {
        match running_step(derived(read)) {
            Some(Step::Merge) => now += 1,
            Some(Step::WaitCi) => {
                let mut facts = read.facts.clone();
                facts.ci_passed = facts.head.clone();
                let passed = place(read.shape, &facts, None).position;
                if running_step(passed) == Some(Step::Merge) {
                    waiting += 1;
                }
            }
            _ => {}
        }
    }
    Ok(json!({ "now": now, "waiting": waiting }))
}

/// The step a position runs or waits at; `None` for a park or the end.
fn running_step(position: Position) -> Option<Step> {
    match position {
        Position::Run(step) | Position::Wait { step, .. } => Some(step),
        Position::Park(_) | Position::Finished => None,
    }
}

/// One `waiting[]` row before it is written: rank, since, ticket, kind, `on`
/// and `park`.
type Row<'a> = (
    u8,
    Timestamp,
    TicketId,
    &'a str,
    Option<String>,
    Option<Value>,
);

/// `waiting` on `GET /api/system`: each parked ticket with its taker, then
/// each open ticket that is not parked and has an open blocker, then each
/// ready ticket with no lane (kind `ready`, `on` the host its wait names);
/// the owner's first, then a role's, then the blocked, then the ready,
/// oldest first in each. Each carries `why`, its open row of `ticket_waits`
/// as the ticket read's `waiting` gives it, null with none (console-api.md
/// Amendment 23, D-489-1). A parked row also carries `park`, `{reason,
/// cause}`: the reason in words and the park alert's Cause (D-304-3); the
/// others carry null.
pub(crate) fn waiting(store: &Store) -> Result<Vec<Value>, StoreError> {
    let mut rows: Vec<Row<'_>> = Vec::new();
    let mut parked = std::collections::BTreeSet::new();
    // The kind of a wait on the owner is the decision kind's word, not the
    // owner's name: the console compares it with its own constant for it.
    let owner_kind = serde_json::to_value(DecisionKind::Owner)?;
    let owner_kind = owner_kind.as_str().unwrap_or_default();
    for park in store.parks()? {
        if !parked.insert(park.ticket) {
            continue;
        }
        let (rank, kind) = match park.taker.as_str() {
            OWNER => (0, owner_kind),
            _ => (1, "role"),
        };
        let words = park_words(&park.reason);
        rows.push((
            rank,
            park.since,
            park.ticket,
            kind,
            Some(park.taker),
            Some(json!({ "reason": words, "cause": park.cause })),
        ));
    }
    for ticket in store.open_tickets()? {
        if ticket.state != TicketState::Open || parked.contains(&ticket.id) {
            continue;
        }
        let blockers = store.open_blockers(ticket.id)?;
        if !blockers.is_empty() {
            let on: Vec<String> = blockers.iter().map(ToString::to_string).collect();
            rows.push((
                2,
                ticket.created_at,
                ticket.id,
                "blocker",
                Some(on.join(", ")),
                None,
            ));
        }
    }
    let waits: std::collections::BTreeMap<TicketId, crate::store::OpenWait> = store
        .shown_waits()?
        .into_iter()
        .map(|wait| (wait.ticket, wait))
        .collect();
    for ticket in store.ready_list()? {
        if parked.contains(&ticket.id) || !store.open_blockers(ticket.id)?.is_empty() {
            continue;
        }
        let wait = waits.get(&ticket.id);
        let since = wait.map_or(ticket.created_at, |wait| wait.since);
        let on = wait.and_then(|wait| wait.host.clone());
        rows.push((3, since, ticket.id, "ready", on, None));
    }
    rows.sort_by_key(|(rank, since, ticket, ..)| (*rank, *since, *ticket));
    rows.into_iter()
        .map(|(_, since, ticket, kind, on, park)| {
            Ok(json!({
                "ticket": ticket.to_string(),
                "title": store.ticket(ticket)?.title,
                "kind": kind,
                "on": on,
                "since": since.0,
                "why": waits.get(&ticket).map_or(Value::Null, |wait| wait.json()),
                "park": park,
            }))
        })
        .collect()
}

/// A ticket's group as System reads it (console-api.md, Amendment 13, "A
/// group"): the name of its piece of work when it has one; else the words of
/// its title before its number, when the title reads `<words> <n>: <rest>`;
/// else its repo's name.
pub(crate) fn group(store: &Store, ticket: &Ticket) -> Result<String, StoreError> {
    if let Some(work) = store.ticket_work(ticket.id)? {
        return Ok(work.name);
    }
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
            None => read
                .rows
                .last()
                .map_or(read.ticket.created_at, |row| row.at),
        },
    };
    Ok(json!({
        "ticket": ticket.to_string(),
        "title": read.ticket.title,
        "group": group(store, &read.ticket)?,
        "step": doing(&read),
        "host": host,
        "since": since.0,
        "stuck": stuck,
    }))
}

/// `GET /api/tickets/{id}`; `None` for a ticket the store does not have. Any
/// ticket it has is shown, listed or not.
pub(crate) fn one(
    store: &Store,
    models: &Models,
    id: TicketId,
) -> Result<Option<Value>, StoreError> {
    let ticket = match store.ticket(id) {
        Ok(ticket) => ticket,
        Err(StoreError::NoTicket(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let ready: Vec<TicketId> = store.ready_list()?.iter().map(|t| t.id).collect();
    detail(store, models, &read(store, ticket, &ready)?, &ready).map(Some)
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

fn detail(
    store: &Store,
    models: &Models,
    read: &Read,
    ready: &[TicketId],
) -> Result<Value, StoreError> {
    let ticket = &read.ticket;
    let mut value = summary(read, &store.effective_priorities()?);
    let host = store.runs(ticket.id)?.pop().map(|run| run.host);
    let pr = read.facts.pr.map(|pr| pr.0);
    let issue = ticket.github_issue.map(|issue| issue.0);
    let link = |kind: &str, n: Option<i64>| {
        n.map(|n| format!("https://github.com/{}/{kind}/{n}", ticket.repo))
    };
    let question = store
        .read_posts(&PostFilter {
            addressee: OWNER,
            after: 0,
            kind: Some(PostKind::Question),
            open_questions: true,
        })?
        .into_iter()
        .find(|post| post.ticket == Some(ticket.id))
        .map(|post| post.id);
    // Nothing records that one decision replaces another yet: `replaced_by`
    // is null until it does.
    let asked = store.asked_texts(ticket.id)?;
    let decisions: Vec<Value> = store
        .decisions(ticket.id)?
        .iter()
        .map(|decision| {
            json!({
                "id": decision.name(),
                "text": decision.text,
                "kind": decision.kind,
                "decided_by": decision.decided_by,
                "ratified_by": decision.ratified_by,
                "at": decision.at.0,
                "replaced_by": null,
                "asked": asked.get(&decision.n),
            })
        })
        .collect();
    let (findings, round_causes) = rounds(store, read)?;
    let without_session = store.jobs_without_session(ticket.id)?;
    let holds = store.holds(ticket.id)?;
    let fields = json!({
        "host": host,
        "pr": pr,
        "pr_url": link("pull", pr),
        "issue": issue,
        "issue_url": link("issues", issue),
        "problem": section(&ticket.body, "problem"),
        "after": section(&ticket.body, "after this"),
        "intro": intro(&ticket.body),
        "sections": other_sections(&ticket.body),
        "filed_by": (ticket.filed_by != UNKNOWN_FILER).then_some(&ticket.filed_by),
        "body": ticket.body,
        "hold": holds.first(),
        "holds": holds,
        "repo_milestones": store.milestone_names(&ticket.repo)?,
        "repo_labels": store.repo_ticket_labels(&ticket.repo)?,
        "revision": ticket.revision,
        "review": review(store, models, read)?,
        "rounds": read.facts.fixes,
        "findings": findings,
        "round_causes": round_causes,
        "note": null,
        "done_when": done_when(&ticket.body),
        // Whether the heading is there: with no list under it, `done_when` is
        // empty as it is with no heading.
        "has_done_when": section(&ticket.body, "done when").is_some(),
        "phases": phases(store, ticket.id, ticket.created_at, &read.rows, &read.events, tail(store, read)?)?,
        // When it closed: its last `after_merge.done` or `close.requested`.
        "closed_at": read.closed_at.map(|at| at.0),
        "park": park(store, read)?,
        "blocked_by": edges(store, &store.blocked_by(ticket.id)?, ready)?,
        "blocks": edges(store, &store.blocks(ticket.id)?, ready)?,
        "question": question,
        "decisions": decisions,
        "threads": threads(store, ticket.id)?,
        "comments": comments(store, ticket)?,
        // The shelves it is on (console-api.md, The channel's shelf).
        "shelves": super::shelf::of_ticket(store, ticket.id)?,
        "spend": Spent::of(&store.jobs(ticket.id)?),
        "jobs_without_session": without_session.len(),
        "checks_without_session": without_session
            .iter()
            .filter(|job| job.kind == JobKind::Check)
            .count(),
        "external": external(store, ticket)?,
        // Its merge hold (move.md, section 3), or null.
        "merge_hold": store.merge_hold(ticket.id)?,
        // Why it waits now (worker.md section 6b), or null.
        "waiting": store
            .shown_wait(ticket.id)?
            .map_or(Value::Null, |waiting| waiting.json()),
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    // Roles work it by hand, no lane (parks.md, "Tickets no lane works");
    // absent when unmarked.
    if ticket.run_mark {
        value["run"] = json!(true);
    }
    Ok(value)
}

/// The ticket's comment thread: its root once a comment opened it, the role
/// the next comment goes to, and how many posts it holds.
fn comments(store: &Store, ticket: &Ticket) -> Result<Value, StoreError> {
    let topic = store.comment_thread(ticket.id)?;
    let count = match topic {
        Some(root) => store.comment_count(root)?,
        None => 0,
    };
    Ok(json!({
        "topic": topic,
        "to": store.comment_role(&ticket.repo),
        "count": count,
    }))
}

/// The threads with a post naming the ticket (console-api.md, Amendment
/// 22, "Channels are not tied to tickets"), with its comment thread, oldest first: each one's root,
/// title and place, which is `#<slug>` for a channel, the role's name for a
/// Direct thread, else `General` (the topic endpoints' rule, `Thread::place`).
pub(super) fn threads(store: &Store, ticket: TicketId) -> Result<Vec<Value>, StoreError> {
    let mut threads = Vec::new();
    let mut roots = store.topics_naming(ticket)?;
    // The comment thread is the ticket's whether or not a post in it names it.
    if let Some(root) = store.comment_thread(ticket)?
        && let Err(at) = roots.binary_search(&root)
    {
        roots.insert(at, root);
    }
    for root in roots {
        let (title, place) = super::topics::title_and_place(store, root)?;
        threads.push(json!({ "topic": root, "title": title, "place": place }));
    }
    Ok(threads)
}

/// `owner/name` → `name`.
pub(crate) fn repo_name(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

/// The review, once one is recorded: its tier, its reviewers by display
/// name, the newest round and the findings open and closed.
fn review(store: &Store, models: &Models, read: &Read) -> Result<Value, StoreError> {
    // `facts.reviewed` clears when a new head is adopted, until its review
    // runs; the record of a review stays.
    if !store
        .events(read.ticket.id)?
        .iter()
        .any(|row| row.name == "review.done")
    {
        return Ok(Value::Null);
    }
    let mut reviewers: Vec<String> = Vec::new();
    for job in store.jobs(read.ticket.id)? {
        if !matches!(job.kind, JobKind::Review | JobKind::Behaviour) {
            continue;
        }
        let name = match (&job.model, job.family) {
            // The entry the job ran from names it; no other entry does.
            (Some(model), _) => job
                .tier
                .and_then(|tier| models.display(job.kind, tier, model))
                .unwrap_or(model)
                .to_string(),
            (None, Some(family)) => family,
            (None, None) => continue,
        };
        if !reviewers.contains(&name) {
            reviewers.push(name);
        }
    }
    let (tier, words) = match read.facts.tier(read.ticket.tier) {
        crate::types::Tier::Small => ("small", "quick"),
        crate::types::Tier::Normal => ("standard", "standard"),
        crate::types::Tier::Deep => ("deep", "thorough"),
    };
    let (open, closed) = store.finding_counts(read.ticket.id)?;
    Ok(json!({
        "tier": tier,
        "tier_words": words,
        "reviewers": reviewers,
        // The first review is round 1; each fix round opens the next.
        "round": read.facts.fixes + 1,
        "findings_open": open,
        "findings_closed": closed,
    }))
}

/// Each finding with its cause and the rounds it was raised and closed in,
/// and each fix round's causes (`docs/design/review-rounds.md`, section 1e).
/// Round `n` is the `n`th `fix.done`: a finding raised by the first review
/// is raised in round 0, one a verify adds in the round of the fix it
/// verified. A finding closes in the round of the verify that was sent it
/// and left it out of `open`, or of the settle that names it; `closed` is
/// null while the store shows it open. A round sent `n` findings gives
/// 1/`n` of itself to each one's cause as the store reads now; a round sent
/// none (a CI fix) has no causes.
fn rounds(store: &Store, read: &Read) -> Result<(Value, Value), StoreError> {
    let stored = store.findings(read.ticket.id)?;
    let mut raised: BTreeMap<FindingId, u32> = BTreeMap::new();
    let mut closed: BTreeMap<FindingId, u32> = BTreeMap::new();
    let mut sent_by_round: Vec<Vec<FindingId>> = Vec::new();
    for event in &read.events {
        let round = sent_by_round.len() as u32;
        match event {
            Event::Reviewed { findings, .. } => {
                for id in findings {
                    raised.entry(*id).or_insert(round);
                }
            }
            Event::Fixed { findings, .. } => sent_by_round.push(findings.clone()),
            Event::VerifyFindingsKept { findings, .. } => {
                for id in findings {
                    raised.entry(*id).or_insert(round);
                }
            }
            Event::Verified { open, .. } => {
                // A verify is sent every finding open when it starts: those
                // raised and not closed yet, and not the ones it adds.
                let sent: Vec<FindingId> = raised
                    .keys()
                    .filter(|id| !closed.contains_key(id))
                    .copied()
                    .collect();
                for id in sent.iter().filter(|id| !open.contains(id)) {
                    closed.entry(*id).or_insert(round);
                }
                for id in open {
                    raised.entry(*id).or_insert(round);
                }
            }
            Event::FindingsSettled { findings, .. } => {
                for id in findings {
                    closed.entry(*id).or_insert(round);
                }
            }
            Event::FindingDeferred { finding, .. } => {
                closed.entry(*finding).or_insert(round);
            }
            _ => {}
        }
    }
    let findings: Vec<Value> = stored
        .iter()
        .map(|finding| {
            let open = finding.state == FindingState::Open;
            json!({
                "id": finding.id.0,
                "cause": finding.cause,
                "state": finding.state,
                "text": finding.body.lines().next().unwrap_or(""),
                "raised": raised.get(&finding.id).copied().unwrap_or(0),
                "closed": if open { None } else { closed.get(&finding.id).copied() },
            })
        })
        .collect();
    let cause_of = |id: &FindingId| {
        stored
            .iter()
            .find(|finding| finding.id == *id)
            .map_or(Cause::Implementation, |finding| finding.cause)
    };
    let round_causes: Vec<Value> = sent_by_round
        .iter()
        .enumerate()
        .map(|(n, sent)| {
            let mut causes: Vec<(Cause, f64)> = Vec::new();
            for id in sent {
                let cause = cause_of(id);
                let share = 1.0 / sent.len() as f64;
                match causes.iter_mut().find(|(seen, _)| *seen == cause) {
                    Some((_, total)) => *total += share,
                    None => causes.push((cause, share)),
                }
            }
            let causes: Vec<Value> = causes
                .iter()
                .map(|(cause, share)| json!({ "cause": cause, "share": share }))
                .collect();
            json!({ "round": n + 1, "causes": causes })
        })
        .collect();
    Ok((Value::Array(findings), Value::Array(round_causes)))
}

/// Where the ticket is now, for its last phase: what it is doing in
/// flight, why it parked, or what an open ticket that is not claimed waits
/// on.
fn tail(store: &Store, read: &Read) -> Result<Tail, StoreError> {
    let (position, _) = position(read);
    let (state, outcome) = match read.group {
        Some(Group::Done) => ("done", None),
        Some(Group::Parked) => ("parked", Some(capitalised(&position))),
        // Not ready and blocked by no open ticket: held (order.md).
        None if read.blockers.is_empty() => {
            let holds: Vec<String> = store
                .holds(read.ticket.id)?
                .iter()
                .map(|hold| held(store, hold))
                .collect();
            let waits = match holds.is_empty() {
                true => capitalised(&position),
                false => format!("Held {}", holds.join(" and ")),
            };
            ("now", Some(waits))
        }
        _ => ("now", Some(capitalised(&position))),
    };
    let names: Vec<String> = external(store, &read.ticket)?
        .into_iter()
        .map(|hold| hold.name)
        .collect();
    let outcome = match (names.is_empty(), outcome) {
        (true, outcome) => outcome,
        (false, outcome) => {
            let waits = format!("waiting on {}", names.join(", "));
            // "Held" alone says no more than what it waits on.
            Some(match outcome.filter(|said| said != "Held") {
                Some(said) => format!("{said}; {waits}"),
                None => capitalised(&waits),
            })
        }
    };
    let running =
        (read.group == Some(Group::Flight)).then(|| (current(read), capitalised(&doing(read))));
    Ok(Tail {
        state,
        outcome,
        running,
    })
}

/// A hold in a few words, after "Held".
fn held(store: &Store, hold: &Hold) -> String {
    match hold {
        Hold::Date { until } => format!("until {}", store.hold_end(*until)),
        Hold::Sighting => "until the next sighting on its issue".to_string(),
        Hold::Issue { issue } => format!("until issue #{issue} closes"),
    }
}

/// What a `spend.stopped` payload says, by the measure the brake used. A stop
/// recorded before `measure` counted tokens.
fn spend_seen(payload: &Value) -> String {
    let cost = |field: &str| payload[field].as_f64().unwrap_or_default();
    // What yardd was about to do when the brake stopped it.
    let note = match payload["note"].as_str() {
        Some(note) => format!(" {note}"),
        None => String::new(),
    };
    let seen = match payload["measure"].as_str() {
        Some("cost") => format!(
            "${:.2} spent, {:.0}% of it estimated; the median of merged tickets is ${:.2}",
            cost("cost_usd"),
            cost("estimated_share") * 100.0,
            cost("median_cost_usd"),
        ),
        _ => format!(
            "{} tokens spent; the median of merged tickets is {}",
            payload["tokens"], payload["median_tokens"]
        ),
    };
    seen + &note
}

fn park(store: &Store, read: &Read) -> Result<Value, StoreError> {
    // Its taker is the addressee of the park's open topic, so a moved park
    // names the role it moved to.
    let who = || -> Result<Value, StoreError> {
        Ok(store
            .open_park(read.ticket.id)?
            .map_or(Value::Null, |topic| json!(topic.addressee)))
    };
    let mut park = match stop(read) {
        Some(Event::Parked(ParkReport {
            step, reason, seen, ..
        })) => json!({
            "step": step.to_string(),
            "reason": capitalised(park_reason(*reason)),
            "seen": seen,
            "who": who()?,
        }),
        Some(Event::Other { payload, .. }) => json!({
            "step": current(read).to_string(),
            "reason": "Stopped by the spend brake",
            "seen": spend_seen(payload),
            "who": who()?,
        }),
        _ => Value::Null,
    };
    // Null but on a park a `yard job stop --until` holds.
    if park.is_object() {
        park["sweep_wait"] = json!(store.stop_sweep_wait(read.ticket.id)?);
        let until = store.pending_until(read.ticket.id)?;
        park["unparks"] = json!(until.map(|trigger| format!("unparks when {trigger}")));
    }
    Ok(park)
}

/// `blocked_by[]` or `blocks[]`: each ticket as `{ticket, title, state}`,
/// `state` being its `group` as the list gives it.
fn edges(store: &Store, ids: &[TicketId], ready: &[TicketId]) -> Result<Vec<Value>, StoreError> {
    ids.iter()
        .map(|id| {
            let other = read(store, store.ticket(*id)?, ready)?;
            Ok(json!({
                "ticket": id.to_string(),
                "title": other.ticket.title,
                "state": other.group.map(Group::word),
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// t-506: a finding not filed for not being on main shows in the verify's
    /// step, so a reader of the ticket can see and check it.
    #[test]
    fn a_verify_step_shows_what_was_not_filed_for_not_being_on_main() {
        let verified = |warning: Option<&str>| Event::Verified {
            job: crate::types::JobId(5),
            commit: crate::types::CommitSha("c1".to_string()),
            open: Vec::new(),
            surveyor: Vec::new(),
            causes: Default::default(),
            reading: None,
            unquoted: Vec::new(),
            node: None,
            warning: warning.map(str::to_string),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: Vec::new(),
        };
        assert_eq!(step_text(&verified(None)).unwrap(), "Verified");
        assert_eq!(
            step_text(&verified(Some(
                "finding 3 not found on main as cited; no ticket filed\n\
                 elsewhere:0 not found on main as cited; no ticket filed: src/gone.rs:3: leaks"
            )))
            .unwrap(),
            "Verified. finding 3 not found on main as cited; no ticket filed; \
             elsewhere:0 not found on main as cited; no ticket filed: src/gone.rs:3: leaks"
        );
    }

    /// t-697: the ticket's Activity shows an unpark's reason and a hand
    /// push's sha, a saved commit not used, and a placement move.
    #[test]
    fn the_ticket_activity_shows_unpark_detail_unused_saves_and_moves() {
        let row = |name: &str, payload: Value| {
            let row = crate::store::EventRow {
                seq: 1,
                ticket: crate::types::TicketId(1),
                name: name.to_string(),
                payload,
                at: crate::types::Timestamp(0),
            };
            Event::from_row(&row).unwrap()
        };
        let unparked = row(
            "unparked",
            json!({"by": "flywheel", "why": "CI was down", "pushed": "0123456789abcdef"}),
        );
        assert_eq!(
            step_text(&unparked).unwrap(),
            "Unparked by flywheel, 0123456 pushed by hand: CI was down"
        );
        let notice = row(
            "notice.sent",
            json!({"to": "coordinator", "post": 3, "headline": "t-1 has had 3 conflicts",
                   "body": "t-1 has had 3 conflicts\n\n1. main abc: a.rs, b.rs"}),
        );
        assert_eq!(
            step_text(&notice).unwrap(),
            "Notice to coordinator: t-1 has had 3 conflicts\n\n1. main abc: a.rs, b.rs"
        );
        let unused = row(
            "after_merge.save_unused",
            json!({"commit": "fedcba9876543210"}),
        );
        assert_eq!(
            step_text(&unused).unwrap(),
            "Saved work fedcba9 was not used"
        );
        let moved = row(
            "placement.moved",
            json!({"from": "a", "to": "b", "by": "yardd"}),
        );
        assert_eq!(step_text(&moved).unwrap(), "Moved from a to b");
    }

    /// t-639: a rewritten adoption names the new head and the commit it
    /// abandoned; one that descends reads as before.
    #[test]
    fn a_rewritten_adoption_names_the_abandoned_commit() {
        let sha = |s: &str| crate::types::CommitSha(s.to_string());
        let adopted = |rewritten: bool| Event::HeadAdopted {
            from: sha("0123456789abcdef"),
            commit: sha("fedcba9876543210"),
            by: "flywheel".to_string(),
            note: "rebased on main".to_string(),
            rewritten,
            abandoned: rewritten.then(|| sha("0123456789abcdef")),
        };
        assert_eq!(
            step_text(&adopted(true)).unwrap(),
            "Adopted a rewritten branch at fedcba9; 0123456 abandoned"
        );
        assert_eq!(
            step_text(&adopted(false)).unwrap(),
            "Head pushed by hand adopted by flywheel"
        );
    }

    #[test]
    fn a_title_s_group_is_its_words_before_the_number() {
        assert_eq!(
            title_group("Console 45: System: what is running"),
            Some("Console")
        );
        assert_eq!(
            title_group("Roles R20: the stand-up and the ledger"),
            Some("Roles")
        );
        assert_eq!(title_group("Two words 3: rest"), Some("Two words"));
        for title in [
            "Fix the flaky upload test",
            "Console: no number",
            "45: no words",
            "Console 45 without a colon",
            "Console v2x: not a number",
        ] {
            assert_eq!(title_group(title), None, "{title}");
        }
    }

    #[test]
    fn blocked_started_ticket_is_not_ready_or_duplicated_in_waiting() {
        let (store, _) = crate::store::testing::store();
        let id = crate::store::testing::ticket(&store, "started", &[]).id;
        let blocker = crate::store::testing::ticket(&store, "blocker", &[]).id;
        store
            .append_event(id, "push.done", &json!({"head": "abc"}))
            .unwrap();
        store.block(id, blocker).unwrap();
        assert!(store.ready_list().unwrap().iter().any(|t| t.id == id));
        assert_eq!(
            state_of(&store, store.ticket(id).unwrap()).unwrap(),
            "blocked"
        );
        let rows = waiting(&store).unwrap();
        let rows: Vec<_> = rows
            .iter()
            .filter(|row| row["ticket"] == id.to_string())
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["kind"], "blocker");
    }

    #[test]
    fn a_wait_on_the_owner_has_the_owner_decision_kind_as_its_kind() {
        let (store, _) = crate::store::testing::store();
        let id = crate::store::testing::ticket(&store, "Fix the socket path", &[]).id;
        let payload = json!({"step": "build", "reason": "ci_failed", "seen": "", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        store
            .move_park(
                id,
                OWNER,
                "flywheel",
                Some("only you can merge past it"),
                || Ok(()),
            )
            .unwrap();
        let waits = waiting(&store).unwrap();
        assert_eq!(waits.len(), 1, "{waits:?}");
        assert_eq!(waits[0]["kind"], json!(DecisionKind::Owner));
        assert_eq!(waits[0]["on"], OWNER);
    }

    #[test]
    fn done_when_reads_the_list_under_its_heading() {
        let body = "Intro.\n\n## Done when\n\n- [ ] First thing\n- [x] Second\n* Third\n\n## Notes\n- not this\n";
        assert_eq!(done_when(body), ["First thing", "Second", "Third"]);
        assert!(done_when("Done when:\n- [ ] not a heading\n").is_empty());
        assert!(done_when("").is_empty());
    }

    #[test]
    fn done_when_stops_at_the_end_of_its_list() {
        let body = "## Done when\n\n- [ ] a\n  wrapped\n\n- [ ] b\n\nAlso:\n\n- not this\n";
        assert_eq!(done_when(body), ["a", "b"]);
        assert!(done_when("## Done when\n## Notes\n- not this\n").is_empty());
        assert_eq!(done_when("## Done when\nAll of:\n- a\n"), ["a"]);
    }

    #[test]
    fn a_section_is_the_text_under_its_heading() {
        let body = "Intro.\n\n## Problem\n\nIt breaks.\nOften.\n\n### Detail\nmore\n\n## After this\nFixed.\n";
        assert_eq!(
            section(body, "problem").as_deref(),
            Some("It breaks.\nOften.\n\n### Detail\nmore")
        );
        assert_eq!(section(body, "after this").as_deref(), Some("Fixed."));
        assert_eq!(section(body, "done when"), None);
        assert_eq!(section("## Problem\n", "problem").as_deref(), Some(""));
        assert_eq!(
            intro("Why.\n\n## Done when\n- a\n").as_deref(),
            Some("Why.")
        );
        assert_eq!(intro("## Done when\n- a\n"), None);
        assert_eq!(intro("Only prose.\n").as_deref(), Some("Only prose."));
    }
}
