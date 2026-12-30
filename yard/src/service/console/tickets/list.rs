//! The ticket list and the System merge counts, reading one ticket history
//! at a time. Edit for their filtering, order, fields or memory use.

use super::*;
use std::cmp::Reverse;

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

/// Read one open ticket at a time. Keeping every decoded history until the
/// last ticket is read makes a large open queue multiply the console's peak.
fn read_open(
    store: &Store,
) -> Result<impl Iterator<Item = Result<Read, StoreError>> + '_, StoreError> {
    let ready: Vec<TicketId> = store.ready_list()?.iter().map(|t| t.id).collect();
    Ok(store
        .open_tickets()?
        .into_iter()
        .map(move |ticket| read(store, ticket, &ready)))
}

/// `GET /api/tickets`: the open tickets, or one page of the closed ones,
/// with the fields the Tickets place draws, filters and sorts by (D-713-1,
/// D-1189-1). A closed page carries `next_before`, the cursor of the page
/// after it, null on the last. `None` when `before` names no closed ticket.
pub(crate) fn list(store: &Store, filter: Filter) -> Result<Option<Value>, StoreError> {
    type Reads<'a> = Box<dyn Iterator<Item = Result<Read, StoreError>> + 'a>;
    let (reads, next_before): (Reads<'_>, _) = match filter {
        Filter::Open => (Box::new(read_open(store)?), None),
        Filter::Closed { before, ref repo } => {
            let Some(page) = store.closed_page(before, repo.as_deref(), CLOSED_PAGE)? else {
                return Ok(None);
            };
            let next = (page.len() == CLOSED_PAGE)
                .then(|| page.last().map(|ticket| ticket.id.to_string()))
                .flatten();
            (
                Box::new(page.into_iter().map(|ticket| read(store, ticket, &[]))),
                next,
            )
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
        let read = read?;
        // Keep only the small rendered row and sort key, not its history.
        let order = (
            read.group.map_or(3, |group| group as u8),
            Reverse(read.ticket.id.0),
        );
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
            "host": host.as_deref().map(crate::config::shown_host),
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
        tickets.push((order, row));
    }
    if filter == Filter::Open {
        tickets.sort_by_key(|(order, _)| *order);
    }
    let tickets: Vec<Value> = tickets.into_iter().map(|(_, row)| row).collect();
    Ok(Some(match filter {
        Filter::Open => json!({ "tickets": tickets }),
        Filter::Closed { .. } => json!({ "tickets": tickets, "next_before": next_before }),
    }))
}

/// `merging` on `GET /api/system`: the tickets in flight at the merge step
/// (`now`), and those at the CI wait that would go to it once CI passes on
/// their head (`waiting`): every review approves, as after a merge of main.
pub(crate) fn merging(store: &Store) -> Result<Value, StoreError> {
    let (mut now, mut waiting) = (0, 0);
    // Open tickets only: a closed one is never in flight, and reading every
    // closed ticket's history was most of `GET /api/system` (t-1189).
    for read in read_open(store)? {
        let read = read?;
        if read.group != Some(Group::Flight) {
            continue;
        }
        match running_step(derived(&read)) {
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
        let on = wait.and_then(|wait| wait.host.as_deref().map(crate::config::shown_host));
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
                "why": waits.get(&ticket).map_or(Value::Null, |wait| wait.shown_json()),
                "park": park,
            }))
        })
        .collect()
}
