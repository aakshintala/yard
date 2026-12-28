//! The ticket reads of the console API: `GET /api/tickets` and
//! `GET /api/tickets/{id}` (`docs/design/console-api.md`). Everything comes
//! from the store and `position()` over the events; GitHub is not read, so
//! the position is the one a pass would derive before it reads the PR.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::phases::{Tail, phases};
use crate::conductor::{
    Event, Facts, ParkReason, ParkReport, Position, Shape, Step, members_at, place,
};
use crate::config::Models;
use crate::dispatcher::{SPEND_STOPPED, STOPS};
use crate::ports::job_runner::JobKind;
use crate::store::{
    Cause, DecisionKind, Effective, EventRow, ExternalHold, FindingState, Hold, OWNER, PostFilter,
    PostKind, Spent, Store, StoreError, Ticket, TicketKind, TicketState, UNKNOWN_FILER,
};
use crate::types::{FindingId, TicketId, Timestamp};

/// The events that close a ticket: a merge's after-merge step, or a close
/// asked for with no merge.
const CLOSES: [&str; 2] = ["after_merge.done", "close.requested"];

/// Midnight, in the owner's time zone (that of the store's clock), of the day
/// the store's `now` is in: "today" starts here.
pub fn start_of_day(store: &Store) -> Timestamp {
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
pub const CLOSED_PAGE: usize = 50;

/// What `GET /api/tickets` lists: the open tickets, or one page of the
/// closed ones newest closed first, from after `before` (D-1189-1), of
/// every repository or of `repo` (`owner/name`) alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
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
    pub fn parse(query: &str) -> Option<Filter> {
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
pub fn list(store: &Store, filter: Filter) -> Result<Option<Value>, StoreError> {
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
pub fn merging(store: &Store) -> Result<Value, StoreError> {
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

/// A park's reason in words, as the ticket read's `park.reason` gives it.
fn park_words(reason: &str) -> String {
    if reason == SPEND_STOPPED {
        return "Stopped by the spend brake".to_string();
    }
    match serde_json::from_value::<ParkReason>(json!(reason)) {
        Ok(reason) => capitalised(park_reason(reason)),
        Err(_) => capitalised(reason),
    }
}

/// `waiting` on `GET /api/system`: each parked ticket with its taker, then
/// each open ticket that is not parked and has an open blocker, then each
/// ready ticket with no lane (kind `ready`, `on` the host its wait names);
/// the owner's first, then a role's, then the blocked, then the ready,
/// oldest first in each. Each carries `why`, its open row of `ticket_waits`
/// as the ticket read's `waiting` gives it, null with none (console-api.md
/// Amendment 23, D-489-1). A parked row also carries `park`, `{reason,
/// cause}`: the reason in words and the park alert's Cause (D-304-3); the
/// others carry null.
pub fn waiting(store: &Store) -> Result<Vec<Value>, StoreError> {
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
pub fn group(store: &Store, ticket: &Ticket) -> Result<String, StoreError> {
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
pub fn running(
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
pub fn one(store: &Store, models: &Models, id: TicketId) -> Result<Option<Value>, StoreError> {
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
pub fn repo_name(repo: &str) -> &str {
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

/// The body's text before its `## Done when` heading, all of it without
/// one; `None` when that is blank. The page shows it when the body has
/// no Problem, After this or Done when heading.
pub fn intro(body: &str) -> Option<String> {
    let text: Vec<&str> = body
        .lines()
        .take_while(|line| {
            !line
                .trim()
                .strip_prefix("## ")
                .is_some_and(|title| title.trim().eq_ignore_ascii_case("done when"))
        })
        .collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The text under the body's `## <name>` heading, up to the next heading of
/// its level or above; `None` when the body has no such heading.
pub fn section(body: &str, name: &str) -> Option<String> {
    let mut lines = body.lines();
    lines.by_ref().find(|line| {
        line.trim()
            .strip_prefix("## ")
            .is_some_and(|title| title.trim().eq_ignore_ascii_case(name))
    })?;
    let text: Vec<&str> = lines.take_while(|line| heading(line).is_none()).collect();
    Some(text.join("\n").trim().to_string())
}

/// The line from its `#` on when it is a first or second level heading, which
/// Markdown lets stand behind up to three spaces.
pub fn heading(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ');
    let opens = text.starts_with("# ") || text.starts_with("## ");
    (opens && line.len() - text.len() <= 3).then_some(text)
}

/// An open code fence: its character, how many of them opened it, and how
/// far the line was indented.
struct Fence {
    mark: char,
    length: usize,
    indent: usize,
}

impl Fence {
    /// The fence `line` opens: three or more backticks or tildes. After
    /// backticks, another backtick makes the line inline code, not a fence.
    fn opened_by(line: &str) -> Option<Self> {
        let text = line.trim_start();
        let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let info = text.trim_start_matches(mark);
        let length = text.len() - info.len();
        (length >= 3 && !(mark == '`' && info.contains('`'))).then_some(Self {
            mark,
            length,
            indent: line.len() - text.len(),
        })
    }

    /// Whether `line` closes it: the same character, at least as many of
    /// them, nothing after, and not indented four or more past the opening.
    fn closed_by(&self, line: &str) -> bool {
        let text = line.trim_start();
        let rest = text.trim_start_matches(self.mark);
        text.len() - rest.len() >= self.length
            && rest.trim().is_empty()
            && line.len() - text.len() < self.indent + 4
    }
}

/// The body's `## ` sections the read gives no field of its own, in the
/// body's order, as `{title, text}`: all but Problem, After this and Done
/// when. A line inside a code fence is text, whatever it starts with.
fn other_sections(body: &str) -> Vec<Value> {
    let mut sections: Vec<(&str, Vec<&str>)> = Vec::new();
    // Whether the lines read now belong to the last section.
    let mut open = false;
    let mut fence: Option<Fence> = None;
    for line in body.lines() {
        match (&fence, Fence::opened_by(line)) {
            (Some(within), _) => {
                if within.closed_by(line) {
                    fence = None;
                }
            }
            (None, Some(opened)) => fence = Some(opened),
            (None, None) if heading(line).is_some_and(|text| text.starts_with("## ")) => {
                let title = line.trim_start()[3..].trim();
                open = !["problem", "after this", "done when"]
                    .iter()
                    .any(|own| title.eq_ignore_ascii_case(own));
                if open {
                    sections.push((title, Vec::new()));
                }
                continue;
            }
            (None, None) if heading(line).is_some() => open = false,
            _ => {}
        }
        if let (true, Some((_, text))) = (open, sections.last_mut()) {
            text.push(line);
        }
    }
    sections
        .into_iter()
        .map(|(title, text)| json!({ "title": title, "text": text.join("\n").trim() }))
        .collect()
}

/// The items of the body's `## Done when` list, checkboxes dropped. The list
/// ends at the first line that is neither a bullet, a blank line between
/// bullets nor an indented continuation, so a later list is not read.
pub fn done_when(body: &str) -> Vec<String> {
    let mut lines = body.lines();
    if !lines.by_ref().any(|line| {
        line.trim()
            .strip_prefix("## ")
            .is_some_and(|title| title.trim().eq_ignore_ascii_case("done when"))
    }) {
        return Vec::new();
    }
    let mut items = Vec::new();
    for raw in lines {
        let line = raw.trim();
        let bullet = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .map(str::trim_start);
        match bullet {
            Some(item) => {
                let item = ["[ ] ", "[x] ", "[X] "]
                    .iter()
                    .find_map(|box_| item.strip_prefix(box_))
                    .unwrap_or(item)
                    .trim();
                if !item.is_empty() {
                    items.push(item.to_string());
                }
            }
            None if line.is_empty() => {}
            None if line.starts_with('#') => break,
            // The list has not started: an intro line. Once it has, an
            // unindented line is a paragraph and the list is over.
            None if items.is_empty() || raw.starts_with([' ', '\t']) => {}
            None => break,
        }
    }
    items
}

/// The last park or spend stop, when it is the last record.
fn stop(read: &Read) -> Option<&Event> {
    match read.group {
        Some(Group::Parked) => read
            .rows
            .iter()
            .rposition(|row| !crate::store::is_annotation(&row.name))
            .and_then(|at| read.events.get(at)),
        _ => None,
    }
}

pub(super) fn park_reason(reason: ParkReason) -> &'static str {
    match reason {
        ParkReason::JobFailed => "a job failed",
        ParkReason::MergeConflict => "merge conflict with main",
        ParkReason::CiFailed => "CI failed",
        ParkReason::CiMissing => "CI never started",
        ParkReason::PrClosed => "PR closed without merging",
        ParkReason::RoundLimit => "round limit reached",
        ParkReason::Questions => "waiting on answers to its questions",
        ParkReason::Surveyor => "waiting on surveyor",
        ParkReason::HeadMoved => "someone else pushed to the branch",
        ParkReason::PassFailed => "passes kept failing",
        ParkReason::NoProgress => "no progress",
        ParkReason::NothingBuilt => "the build job built nothing",
        ParkReason::BranchMissing => "the ticket's branch is gone from the remote",
        ParkReason::MergeRefused => "GitHub kept refusing the merge",
        ParkReason::FindingStuck => "a finding two verifies left open",
        ParkReason::Stopped => "its job was stopped by hand",
        ParkReason::Imported => "imported: a role says what it waits on",
        ParkReason::Environment => "the machine or a tool failed",
        ParkReason::Denied => "a guard refused a command",
        ParkReason::HostLost => "its host was forgotten",
        ParkReason::ReadyFailed => "GitHub would not mark its draft pull request ready",
        ParkReason::NoIssue => "its PR title or commit format needs an issue it lacks",
        ParkReason::HostFit => "its host can run no model entry of its step",
        ParkReason::WorkflowEdit => "the change edits a workflow file",
        ParkReason::MergeWorkflow => "merge this PR by hand: it changes a workflow file",
        ParkReason::SpecGap => "waiting on a ruling the ticket does not settle",
        ParkReason::CauseNotFound => "the diagnosis found no cause",
        ParkReason::NoCiJob => "no CI job proves the fix where the bug shows",
        ParkReason::Question => "waiting on the answer to a job's question",
        ParkReason::PipelineChanged => "its pipeline changed: a role places it at a node",
        ParkReason::Evicted => "its lane went to the fix of a red main",
        ParkReason::TooBig => "its change is too big: split it or rule it whole",
        ParkReason::PlanReview => "its plan waits on the role's review",
    }
}

/// An edge wait: the ticket waits on a role or the owner, not on a repair.
fn edge(reason: ParkReason) -> bool {
    matches!(
        reason,
        ParkReason::Questions
            | ParkReason::Surveyor
            | ParkReason::WorkflowEdit
            | ParkReason::SpecGap
            | ParkReason::CauseNotFound
            | ParkReason::NoCiJob
            | ParkReason::Question
            | ParkReason::PipelineChanged
            | ParkReason::PlanReview
    )
}

fn position(read: &Read) -> (String, &'static str) {
    match read.group {
        None if read.blockers.is_empty() => ("held".to_string(), "normal"),
        None => {
            let by: Vec<String> = read.blockers.iter().map(ToString::to_string).collect();
            (format!("blocked by {}", by.join(", ")), "normal")
        }
        Some(Group::Done) => {
            let text = match (&read.facts.close_reason, merged_pr(&read.events)) {
                (_, Some(pr)) => format!("merged, PR #{pr}"),
                (Some(reason), None) => format!("closed: {reason}"),
                (None, None) => "closed".to_string(),
            };
            (text, "good")
        }
        Some(Group::Ready) => ("ready".to_string(), "normal"),
        Some(Group::Parked) => match stop(read) {
            Some(Event::Parked(report)) => {
                let tone = if edge(report.reason) { "warn" } else { "bad" };
                (format!("parked: {}", park_reason(report.reason)), tone)
            }
            _ => ("parked: spend brake".to_string(), "bad"),
        },
        Some(Group::Flight) => match &read.harness_wait {
            Some(host) => (format!("waits for a harness on {host}"), "warn"),
            None => (doing(read), "normal"),
        },
    }
}

fn merged_pr(events: &[Event]) -> Option<i64> {
    events.iter().rev().find_map(|event| match event {
        Event::Merged { pr, .. } => Some(pr.0),
        _ => None,
    })
}

/// Where a ticket in flight is, from `position()` with no PR read.
fn derived(read: &Read) -> Position {
    place(read.shape, &read.facts, None).position
}

/// The step a ticket in flight is at.
fn current(read: &Read) -> Step {
    step_in(&derived(read))
}

fn step_in(position: &Position) -> Step {
    match position {
        Position::Run(step) | Position::Wait { step, .. } => *step,
        Position::Park(report) => report.step,
        Position::Finished => Step::AfterMerge,
    }
}

/// The step a record puts its ticket at, for the status note's facts pack.
pub(crate) fn step_of(shape: Shape, facts: &Facts) -> Step {
    step_in(&place(shape, facts, None).position)
}

/// The words for where a record puts its ticket in flight.
pub(crate) fn doing_of(
    shape: Shape,
    facts: &Facts,
    running: &[(JobKind, Option<String>)],
) -> String {
    let position = place(shape, facts, None).position;
    if let Position::Park(report) = &position {
        return format!("parking: {}", park_reason(report.reason));
    }
    let step = step_in(&position);
    if let Position::Run(_) = position
        && let Some(members) = members_at(shape, facts, step, running)
    {
        if members.is_empty() {
            return "waiting to start".to_string();
        }
        return members;
    }
    match step {
        Step::Claim => "claiming".to_string(),
        Step::Questions => "question pass".to_string(),
        Step::Diagnose => "diagnosing".to_string(),
        Step::Build => "building".to_string(),
        Step::Check => "checking locally".to_string(),
        Step::Command => "running a command".to_string(),
        Step::Park => "parked by a pipeline node".to_string(),
        Step::Push => "pushing".to_string(),
        Step::OpenPr => "opening the PR".to_string(),
        Step::WaitCi => "waiting on CI".to_string(),
        Step::RerunCi => "rerunning failed CI jobs".to_string(),
        Step::MergeMain => "merging main into the branch".to_string(),
        Step::Review => "in review".to_string(),
        Step::Fix => format!(
            "fixing {}",
            plural(facts.open_findings.len(), "review finding")
        ),
        Step::Verify => format!("review round {}", facts.fixes),
        Step::Merge => "merging".to_string(),
        Step::AfterMerge => "closing".to_string(),
        Step::Plan => "planning".to_string(),
        Step::PlanVerify => "verifying the plan".to_string(),
    }
}

fn doing(read: &Read) -> String {
    doing_of(read.shape, &read.facts, &read.running)
}

fn plural(n: usize, noun: &str) -> String {
    match n {
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A commit as a reader sees it: its first seven characters.
fn short(commit: &crate::types::CommitSha) -> &str {
    commit.0.get(..7).unwrap_or(&commit.0)
}

/// One line for an event, or `None` for one the phases leave out.
pub(crate) fn step_text(event: &Event) -> Option<String> {
    Some(match event {
        Event::Claimed { holder, .. } => {
            let host = holder.strip_prefix("run@").unwrap_or(holder);
            format!("Claimed on {host}")
        }
        Event::QuestionsAsked { questions, .. } => match questions.len() {
            0 => "Questions: none".to_string(),
            n => format!("Questions: {n} found"),
        },
        Event::QuestionsAnswered { by } => format!("Questions settled by {by}"),
        Event::QuestionAnswered { by, then: None } => format!("Question answered by {by}"),
        Event::QuestionAnswered {
            by,
            then: Some(node),
        } => format!("Question answered by {by}: back to {node}"),
        Event::Diagnosed { .. } => "Diagnosed".to_string(),
        Event::DiagnoseAgain { by } => format!("Diagnosis run again on the deep list by {by}"),
        Event::CaptureFiled { capture, by } => {
            format!("Capture {capture} filed by {by}; waits for the next sighting")
        }
        Event::TicketReopened { .. } => "Reopened by a sighting after a quiet close".to_string(),
        Event::IssueReopened { issue } => format!("Issue #{issue} reopened"),
        Event::Built { .. } => "Built".to_string(),
        Event::Planned { .. } => "Planned".to_string(),
        Event::PlanVerified { findings, .. } if findings.is_empty() => "Plan verified".to_string(),
        Event::PlanVerified { findings, .. } => {
            format!("Plan sent back with {} finding(s)", findings.len())
        }
        Event::Checked {
            receipt: Some(job), ..
        } => format!("Checked locally: passed before on the same files (check job {job})"),
        Event::Checked { .. } => "Checked locally".to_string(),
        Event::CheckFileSizeOnly { .. } => {
            "Local check failed on file size alone: yard raises the ceilings".to_string()
        }
        Event::CeilingsRaised { commit, .. } => format!(
            "Local check failed on file size alone; yard raised the ceilings in {}, checking again",
            &commit.0[..commit.0.len().min(7)]
        ),
        Event::CheckFailed { tests, .. } => match tests.len() {
            0 => "Local check failed".to_string(),
            n => format!("Local check failed: {}", plural(n, "test")),
        },
        Event::CheckLost {
            token_lost: true, ..
        } => "Local check lost its lane token in a restart: running it again".to_string(),
        Event::CheckLost { .. } => "Local check lost: running it again".to_string(),
        Event::CommandPassed {
            node,
            receipt: Some(job),
            ..
        } => format!("{node} passed before on the same files (job {job})"),
        Event::CommandPassed { node, .. } => format!("{node} passed"),
        Event::CommandFailed { node, files, .. } => match files.len() {
            0 => format!("{node} failed"),
            n => format!("{node} failed: it changed {}", plural(n, "file")),
        },
        Event::TicketPlaced { node, by, .. } => format!("Placed at {node} by {by}"),
        Event::CheckRepaired { .. } => "Check repaired".to_string(),
        Event::CheckFixed { .. } => "Fixed for the failed check, no round".to_string(),
        Event::CheckUnchanged { .. } => "Check repair changed nothing: checking again".to_string(),
        Event::CheckMainRed { .. } => {
            "Local check fails as main does: waiting for main".to_string()
        }
        Event::WorktreeMoved { .. } => "A commit by hand found in the worktree".to_string(),
        Event::WorktreeRerooted { .. } => {
            "Worktree made again on this host from the pushed branch".to_string()
        }
        Event::Pushed { .. } => "Pushed".to_string(),
        Event::PushRebuilt { .. } => {
            "A rewritten head rebuilt on the pushed one, same tree".to_string()
        }
        Event::HeadAdopted {
            commit,
            abandoned: Some(old),
            ..
        } => format!(
            "Adopted a rewritten branch at {}; {} abandoned",
            short(commit),
            short(old)
        ),
        Event::HeadAdopted { by, .. } => format!("Head pushed by hand adopted by {by}"),
        Event::PrOpened { pr } => format!("PR #{} opened", pr.0),
        Event::PrMarkedReady { pr } => format!("PR #{} marked ready", pr.0),
        Event::PrReadyRetry { pr, .. } => {
            format!("Marking PR #{} ready failed: trying once more", pr.0)
        }
        Event::CiPassed { .. } => "CI green".to_string(),
        Event::RerunRequested { .. } => "CI failed: rerun asked".to_string(),
        Event::CiFailed { checks, .. } => format!("CI failed: fix_ci on {}", checks.join(", ")),
        Event::FixCiBlocked { kind, .. } => format!("fix_ci job blocked: {kind}"),
        Event::FlakeRerunAsked { .. } => "fix_ci asks CI for a flake rerun".to_string(),
        Event::FlakeSuspected { .. } => "fix_ci suspects a flake: CI rerun".to_string(),
        Event::CiFixSent { tests, .. } if tests.is_empty() => {
            "CI failed again: fix round sent".to_string()
        }
        Event::CiFixSent { tests, .. } => {
            format!("CI failed again: fix round sent for {}", tests.join(", "))
        }
        Event::JobRetried { kind, .. } => format!("Job retried once: {kind}"),
        Event::JobStopped { by, .. } => format!("Job stopped by {by}"),
        Event::JobEnded { outcome, .. } => format!("Job ended: {outcome}"),
        Event::BuildMainRefreshed { .. } => "Preparing main for the build".to_string(),
        Event::MainMerged { .. } => "Merged main into the branch".to_string(),
        Event::MergeRepairStarted { files, .. } => {
            format!(
                "Merging main conflicts: {} sent back",
                plural(files.len(), "file")
            )
        }
        Event::MergeOverlapWait { behind, files } => format!(
            "Merging main conflicts with {behind}: waits for it ({})",
            plural(files.len(), "file")
        ),
        Event::MergeOverlapDone { reason } => format!("Overlap wait ended: {}", reason.name()),
        Event::MergeRepaired { .. } => "Merge of main repaired".to_string(),
        Event::MergeResolved { full: None, .. } => {
            "Merge of main resolved: its resolution is reviewed".to_string()
        }
        Event::MergeResolved { full: Some(_), .. } => {
            "Merge of main resolved: the code and behaviour reviews run again".to_string()
        }
        Event::MainMergedBeforeRerun { .. } => "Merged main before a rerun".to_string(),
        Event::FlakeSeen { test, .. } => format!("Flaky test: {test}"),
        Event::FlakeFiled { test, ticket } => format!("Filed {ticket} for flaky {test}"),
        Event::HostFiled { test, ticket } => format!("Filed {ticket} for host failure {test}"),
        Event::FindingFiled { ticket, .. } => format!("Filed {ticket} for an older finding"),
        Event::FindingDeferred { finding, ticket } => {
            format!("Deferred finding {} to {ticket}: main is red", finding.0)
        }
        Event::SightingFiled { ticket, .. } => {
            format!("Filed {ticket} for a defect outside the fix")
        }
        Event::Reviewed { findings, kind, .. } => {
            let what = match kind {
                crate::store::ReviewKind::Code => "Code review",
                crate::store::ReviewKind::Behaviour => "Behaviour review",
                crate::store::ReviewKind::Verify => "Verify",
                crate::store::ReviewKind::Merge => "Merge resolution review",
            };
            match findings.len() {
                0 => format!("{what}: approved"),
                n => format!("{what}: {}", plural(n, "finding")),
            }
        }
        Event::Fixed { round, .. } => format!("Fixed, round {round}"),
        Event::FindingEvidence { finding, .. } => format!("Evidence given for finding {finding}"),
        Event::FixEvidence { .. } => "Evidence given for the fix".to_string(),
        Event::PipelineSmell { finding, .. } => {
            format!("Fix answered finding {finding} without quoting the verify's reason")
        }
        Event::VerifyFindingsKept { findings, .. } => format!(
            "Verify waits for a build slot: {} kept",
            plural(findings.len(), "finding")
        ),
        Event::Verified { open, warning, .. } => {
            let said = match open.len() {
                0 => "Verified".to_string(),
                n => format!("Verified: {} open", plural(n, "finding")),
            };
            // What the verify's form gave that was ignored, or not filed as
            // a ticket for not being on main: a reader can check it here.
            match warning {
                Some(warning) => format!("{said}. {}", warning.replace('\n', "; ")),
                None => said,
            }
        }
        Event::FindingsSettled { by, ruling, .. } => match ruling {
            Some(ruling) => format!("Findings settled by {by}: {ruling}"),
            None => format!("Findings settled by {by}"),
        },
        Event::FindingsCauseSet { cause, by, .. } => {
            format!("Findings' cause set to {cause} by {by}")
        }
        Event::Merged { .. } => "Merged".to_string(),
        Event::MergeSent { .. } => "Merge sent".to_string(),
        Event::MergeAnswered { .. } => "The merge sent did not merge".to_string(),
        Event::MergeHeadMoving { .. } => {
            "Moving the branch past a merge with no answer".to_string()
        }
        Event::MergeHeadMoved { .. } => "Branch moved past a merge with no answer".to_string(),
        Event::MergeRefused { count, .. } => format!("GitHub refused the merge ({count})"),
        Event::MergeCheckFailed { .. } => "Merge check failed".to_string(),
        Event::MigrationRenumbered { from, to, .. } => {
            format!("Migration {from} renumbered to {to}")
        }
        Event::CloseRequested { reason, by } => format!("Close asked by {by}: {reason}"),
        Event::TicketSplit { parent, slices, .. } => {
            let slices: Vec<String> = slices.iter().map(ToString::to_string).collect();
            format!("{parent} split into {}", slices.join(", "))
        }
        Event::TicketWhole { by, ruling } => format!("Ruled whole by {by}: {ruling}"),
        Event::AfterMerge { .. } => "Closed".to_string(),
        Event::CloseSaved { reference, .. } => format!("Work saved to {reference}"),
        Event::CloseSavedDeleted { reference } => format!("Saved work {reference} deleted"),
        Event::TierRaised { to, .. } => format!("Review tier raised to {to}"),
        Event::SecondReviewDue { check, .. } if !check.is_empty() => {
            "Merge waits for an approval: the diff changes a required check".to_string()
        }
        Event::SecondReviewDue { .. } => "Merge waits for a second review".to_string(),
        Event::SecondReviewApproved { role, .. } => format!("Approved by {role}"),
        Event::SecondReviewCarried { role, from, to } => {
            format!("{role}'s approval of {from} carried to {to}: only main merged since")
        }
        Event::Parked(report) => format!("Parked: {}", park_reason(report.reason)),
        Event::RoundsAcknowledged { by } => format!("Rounds acknowledged by {by}"),
        Event::Unparked {
            by,
            ruling,
            why,
            pushed,
            ..
        } => {
            let mut text = match by.is_empty() {
                true => "Unparked".to_string(),
                false => format!("Unparked by {by}"),
            };
            if let Some(sha) = pushed {
                text += &format!(
                    ", {} pushed by hand",
                    short(&crate::types::CommitSha(sha.clone()))
                );
            }
            // The ruling names the decision that holds the reason; a bare
            // unpark's reason is its `why` (console-api.md, "A ruling").
            if let Some(reason) = ruling.as_ref().or(why.as_ref()) {
                text += &format!(": {reason}");
            }
            text
        }
        Event::SaveUnused { commit } => {
            format!("Saved work {} was not used", short(commit))
        }
        Event::Other { name, payload } => match name.as_str() {
            SPEND_STOPPED => "Stopped by the spend brake".to_string(),
            "notice.sent" => {
                // The whole notice, not its headline alone: the repairs and
                // files, or the outside comments, are the point of it.
                let body = payload["body"].as_str().unwrap_or("");
                let rest = body.split_once('\n').map_or("", |(_, rest)| rest.trim());
                let mut text = format!(
                    "Notice to {}: {}",
                    payload["to"].as_str().unwrap_or("?"),
                    payload["headline"].as_str().unwrap_or("")
                );
                if !rest.is_empty() {
                    text += &format!("\n\n{rest}");
                }
                text
            }
            "tier.set" => format!(
                "Review tier set to {}",
                payload["tier"].as_str().unwrap_or("?")
            ),
            // A record from before t-1036 holds the reason as `why`.
            crate::store::PARK_MOVED => {
                let mut text = format!(
                    "Park moved from {} to {} by {}",
                    payload["from"].as_str().unwrap_or("?"),
                    payload["to"].as_str().unwrap_or("?"),
                    payload["by"].as_str().unwrap_or("?")
                );
                if let Some(ruling) = payload["ruling"].as_str().or(payload["why"].as_str()) {
                    text += &format!(": {ruling}");
                }
                text
            }
            "placement.moved" => format!(
                "Moved from {} to {}",
                payload["from"].as_str().unwrap_or("?"),
                payload["to"].as_str().unwrap_or("?")
            ),
            _ => return None,
        },
        Event::PrClosed { .. }
        | Event::ResolutionNoted { .. }
        | Event::IssueClosed { .. }
        | Event::WorktreeRemoved { .. }
        | Event::CheckWorktreeMade { .. }
        | Event::CheckWorktreeRemoved { .. }
        | Event::HostCheckLost { .. }
        | Event::HostCheckCompleted { .. }
        | Event::BranchDeleted { .. }
        | Event::CheckCompared { .. }
        | Event::CheckMergeRepairGranted { .. }
        | Event::WorkflowCheckCarried { .. }
        | Event::JobModelPicked { .. }
        | Event::JobStarted { .. }
        | Event::CheckStarted { .. }
        | Event::MemberParked { .. }
        | Event::CheckSuperseded { .. }
        | Event::CiFailedSeen { .. }
        | Event::Unknown => return None,
    })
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
