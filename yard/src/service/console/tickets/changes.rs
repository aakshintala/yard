//! Owner ticket field changes, holds and close requests through the console.
//! Each runs in the admission transaction, including a one-use challenge.

use serde::Deserialize;
use serde_json::{Value, json};

use super::super::writes::{self, Refusal};
use crate::conductor::Event;
use crate::store::{Hold, NewPost, OWNER, PostKind, Store, Ticket, TicketState};
use crate::types::{Priority, TicketId};

type Reply = Result<(Value, Option<i64>), Refusal>;

fn open(store: &Store, id: &str) -> Result<Ticket, Refusal> {
    let ticket = store.ticket(writes::ticket_id(id)?)?;
    if ticket.state == TicketState::Closed {
        return Err(Refusal::coded(409, "closed", "The ticket is closed"));
    }
    Ok(ticket)
}

fn reply(store: &Store, id: TicketId, text: &str) -> Reply {
    Ok((
        json!({"ok": true, "revision": store.ticket(id)?.revision, "text": text}),
        None,
    ))
}

fn event(store: &Store, id: TicketId, action: &str) -> Result<(), Refusal> {
    store.append_event(
        id,
        "ticket.owner_change",
        &json!({"by": OWNER, "action": action}),
    )?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriorityBody {
    level: Priority,
    why: Option<String>,
}

pub(in crate::service::console) fn priority(store: &Store, id: &str, body: &[u8]) -> Reply {
    let input: PriorityBody = writes::parse(body)?;
    let ticket = open(store, id)?;
    let why = input
        .why
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // Validation still runs for a repeated request; invalid reasons are not no-ops.
    if input.level == ticket.priority
        && ticket.priority_by.as_deref() == Some(OWNER)
        && why == ticket.priority_why.as_deref()
        && input
            .why
            .as_deref()
            .is_none_or(|s| !s.contains(['\n', '\r']) && s.len() <= 200)
    {
        return reply(store, ticket.id, "No changes");
    }
    store.set_priority(ticket.id, input.level, OWNER, input.why.as_deref())?;
    reply(store, ticket.id, "Priority changed")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MilestoneBody {
    milestone: Option<String>,
}

pub(in crate::service::console) fn milestone(store: &Store, id: &str, body: &[u8]) -> Reply {
    let input: MilestoneBody = writes::parse(body)?;
    let ticket = open(store, id)?;
    if let Some(name) = &input.milestone
        && !store.milestone_names(&ticket.repo)?.contains(name)
    {
        return Err(Refusal::new(400, "Unknown milestone"));
    }
    if ticket.milestone == input.milestone {
        return reply(store, ticket.id, "No changes");
    }
    store.set_milestone(ticket.id, input.milestone.as_deref())?;
    event(store, ticket.id, "milestone changed")?;
    reply(store, ticket.id, "Milestone changed")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelsBody {
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}

pub(in crate::service::console) fn labels(store: &Store, id: &str, body: &[u8]) -> Reply {
    let input: LabelsBody = writes::parse(body)?;
    let ticket = open(store, id)?;
    if input
        .add
        .iter()
        .chain(&input.remove)
        .any(|label| label.trim().is_empty())
    {
        return Err(Refusal::new(400, "A label cannot be blank"));
    }
    let mut labels = ticket.labels.clone();
    for label in &input.remove {
        labels.retain(|old| old != label);
    }
    for label in &input.add {
        if !labels.contains(label) {
            labels.push(label.clone());
        }
    }
    labels.sort();
    let mut old = ticket.labels.clone();
    old.sort();
    if labels == old {
        return reply(store, ticket.id, "No changes");
    }
    for label in old.iter().filter(|label| !labels.contains(label)) {
        store.label(ticket.id, label, true)?;
    }
    for label in labels.iter().filter(|label| !old.contains(label)) {
        store.label(ticket.id, label, false)?;
    }
    event(store, ticket.id, "labels changed")?;
    reply(store, ticket.id, "Labels changed")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoldBody {
    until: Option<String>,
    #[serde(default)]
    merge_only: bool,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    confirm: bool,
    why: Option<String>,
}

pub(in crate::service::console) fn hold(store: &Store, id: &str, body: &[u8]) -> Reply {
    let input: HoldBody = writes::parse(body)?;
    let ticket = open(store, id)?;
    crate::store::Store::check_why(ticket.id, input.why.as_deref())?;
    if input.clear {
        if input.until.is_some() || input.why.is_some() {
            return Err(Refusal::new(400, "A clear takes no date or reason"));
        }
        let starts = if input.merge_only {
            Vec::new()
        } else {
            store.holds(ticket.id)?
        };
        let external = if input.merge_only {
            Vec::new()
        } else {
            store.external_hold_reasons(ticket.id)?
        };
        let merge = if input.merge_only {
            store.merge_hold(ticket.id)?
        } else {
            None
        };
        if starts.is_empty() && external.is_empty() && merge.is_none() {
            return reply(store, ticket.id, "No changes");
        }
        if !input.confirm {
            let mut reasons: Vec<String> = if input.merge_only {
                Vec::new()
            } else {
                store
                    .hold_reasons(ticket.id)?
                    .into_iter()
                    .map(|why| why.unwrap_or_else(|| "No reason was recorded".into()))
                    .collect()
            };
            for (name, why) in &external {
                reasons.push(format!(
                    "{name}: {}",
                    why.as_deref().unwrap_or("No reason was recorded")
                ));
            }
            if let Some(held) = &merge {
                reasons.push(held.why.clone());
            }
            return Err(Refusal::confirm(reasons));
        }
        let mut recipients = std::collections::BTreeSet::new();
        if !starts.is_empty() || !external.is_empty() {
            let role = store
                .comment_role(&ticket.repo)
                .ok_or_else(|| Refusal::new(409, "The repo has no role to notify"))?;
            recipients.insert(role.to_string());
            store.clear_hold(ticket.id, None)?;
        }
        if let Some(held) = &merge {
            store.set_merge_hold(ticket.id, false, OWNER, None)?;
            if held.by != OWNER {
                recipients.insert(held.by.clone());
            }
        } else {
            event(store, ticket.id, "hold cleared")?;
        }
        for role in recipients {
            notice(store, ticket.id, &role)?;
        }
        return reply(store, ticket.id, "Hold cleared");
    }
    if input.merge_only {
        if input.until.is_some() {
            return Err(Refusal::new(400, "A merge hold takes no date"));
        }
        if let Some(held) = store.merge_hold(ticket.id)?
            && held.by == OWNER
            && input.why.as_deref().map(str::trim) == Some(held.why.as_str())
        {
            return reply(store, ticket.id, "No changes");
        }
        store.set_merge_hold(ticket.id, true, OWNER, input.why.as_deref())?;
    } else {
        let date = input
            .until
            .as_deref()
            .ok_or_else(|| Refusal::new(400, "A date is required"))?;
        let until = store
            .day_named(date)
            .ok_or_else(|| Refusal::new(400, "Invalid date"))?
            .start;
        let hold = Hold::Date { until };
        if store.holds(ticket.id)?.contains(&hold)
            && store
                .hold_reasons(ticket.id)?
                .first()
                .is_some_and(|reason| {
                    reason.as_deref()
                        == input
                            .why
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                })
        {
            return reply(store, ticket.id, "No changes");
        }
        store.hold_why(ticket.id, &hold, input.why.as_deref())?;
        event(store, ticket.id, "hold set")?;
    }
    reply(store, ticket.id, "Hold set")
}

fn notice(store: &Store, id: TicketId, role: &str) -> Result<(), Refusal> {
    store.new_post(&NewPost {
        sender: OWNER.into(),
        addressee: Some(role.into()),
        kind: PostKind::Alert,
        ticket: Some(id),
        reply_to: None,
        body: format!("The owner cleared a hold on {id}."),
    })?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseBody {
    reason: String,
    text: Option<String>,
    into: Option<String>,
    #[serde(default)]
    confirm: bool,
}

pub(in crate::service::console) fn close(store: &Store, id: &str, body: &[u8]) -> Reply {
    let input: CloseBody = writes::parse(body)?;
    let ticket = open(store, id)?;
    if !["wont-do", "duplicate", "split", "abandoned"].contains(&input.reason.as_str()) {
        return Err(Refusal::new(400, "Invalid close reason"));
    }
    let into = input.into.as_deref().map(writes::ticket_id).transpose()?;
    if input.reason == "duplicate" && into.is_none() {
        return Err(Refusal::new(400, "A duplicate needs into"));
    }
    let rows = store.events(ticket.id)?;
    let events = rows
        .iter()
        .map(Event::from_row)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| Refusal::new(500, e.to_string()))?;
    let facts = crate::conductor::Facts::fold(&events);
    if facts.close_reason.is_some() {
        return reply(store, ticket.id, "No changes");
    }
    let mut reasons = Vec::new();
    if !store.unfinished_jobs(ticket.id)?.is_empty() {
        reasons.push("The running job will stop".into());
    }
    if facts.pr.is_some() && !facts.pr_closed {
        reasons.push("The open PR will close".into());
    }
    if !input.confirm && !reasons.is_empty() {
        return Err(Refusal::confirm(reasons));
    }
    let reason = match input.text.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(text) => format!("{}: {}", input.reason, text.trim()),
        None => input.reason,
    };
    let (name, payload) = Event::CloseRequested {
        reason,
        by: OWNER.into(),
    }
    .to_row()
    .map_err(|e| Refusal::new(500, e.to_string()))?;
    store.close_or_request(ticket.id, into, &name, &payload, || Ok(()))?;
    reply(store, ticket.id, "Close requested")
}
