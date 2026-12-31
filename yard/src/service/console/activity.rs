//! `GET /api/activity` (`docs/design/console-api.md`): today's record,
//! newest first. yardd's own rows come from the ticket events below, from the
//! record of main turning red or green, and from the owner's own posts; the
//! roles' rows are their decision, alert and report posts.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use serde_json::{Value, json};

use super::tickets::{park_reason, repo_name, start_of_day};
use crate::conductor::Event;
use crate::dispatcher::{SPEND_STOPPED, UNPARKED};
use crate::store::{OWNER, Post, PostKind, Store, StoreError, Ticket};
use crate::types::{TicketId, Timestamp};

/// The event names, their row kinds, and whether they need `all=1`.
/// This single list supplies both the SQL filter and row classification.
const ACTIVITY_EVENTS: &[(&str, &str, bool)] = &[
    ("merge.done", "merge", false),
    (SAVE_UNUSED, "merge", false),
    ("parked", "park", false),
    (UNPARKED, "park", false),
    (SPEND_STOPPED, "park", false),
    (HOLD_PASSED, "main", false),
    ("push.done", "ci", true),
    ("wait_ci.done", "ci", true),
    ("wait_ci.rerun", "ci", true),
    ("ci_fix.sent", "ci", true),
];

/// `GET /api/activity`. Pushes and CI results are left out unless `all`.
pub(crate) fn list(store: &Store, all: bool) -> Result<Value, StoreError> {
    let today = start_of_day(store);
    let mut tickets = BTreeMap::new();
    let mut items: Vec<(Timestamp, Value)> = Vec::new();
    let names: Vec<_> = ACTIVITY_EVENTS
        .iter()
        .filter(|(_, _, only_all)| all || !only_all)
        .collect();
    let query_names: Vec<_> = names.iter().map(|(name, _, _)| *name).collect();
    for row in store.events_named_since(today, &query_names)? {
        let Some((_, kind, _)) = names.iter().find(|(name, _, _)| *name == row.name) else {
            continue;
        };
        let ticket = ticket(store, &mut tickets, row.ticket)?;
        let event = Event::from_row(&row).unwrap_or(Event::Unknown);
        let mut text = event_text(&row.name, &event, ticket);
        if row.name == UNPARKED {
            text += &unpark_detail(&row.payload);
        }
        if row.name == HOLD_PASSED {
            text = hold_passed_text(row.ticket, &row.payload);
        }
        items.push((row.at, yardd(row.at, kind, Some(row.ticket), &text)));
    }
    for row in store.owner_ticket_changes_since(today)? {
        let action = match row.name.as_str() {
            "ticket.owner_change" => row.payload["action"].as_str().unwrap_or("changed"),
            "ticket.priority" => "priority changed",
            "ticket.merge_hold" => "merge hold changed",
            _ => "close requested",
        };
        let text = format!("{} {action} by owner", row.ticket);
        items.push((row.at, yardd(row.at, "ticket", Some(row.ticket), &text)));
    }
    for row in store.owner_ticket_edits_since(today)? {
        let text = format!("{} edited by owner", row.ticket);
        items.push((row.at, yardd(row.at, "ticket", Some(row.ticket), &text)));
    }
    for change in store.main_changes_since(today)? {
        let repo = repo_name(&change.repo);
        let text = match change.red {
            true => format!("Main on {repo} red; merges held"),
            false => format!("Main on {repo} green again"),
        };
        items.push((change.at, yardd(change.at, "main", None, &text)));
    }
    for post in store.posts_since(today)? {
        if store.is_press(&post)? {
            let text = action_text(&post);
            items.push((post.at, yardd(post.at, "button", post.ticket, &text)));
        } else if post.sender == OWNER {
            if let Some(text) = owner_text(&post) {
                items.push((post.at, yardd(post.at, "button", post.ticket, &text)));
            }
        } else if matches!(post.kind, PostKind::Decision | PostKind::Alert) {
            items.push((post.at, role_row(store, &post)?));
        }
    }
    // Stable, so rows at the same time keep the order above.
    items.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let items: Vec<Value> = items.into_iter().map(|(_, item)| item).collect();
    Ok(json!({ "items": items }))
}

fn ticket<'a>(
    store: &Store,
    tickets: &'a mut BTreeMap<TicketId, Ticket>,
    id: TicketId,
) -> Result<&'a Ticket, StoreError> {
    Ok(match tickets.entry(id) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(store.ticket(id)?),
    })
}

fn yardd(at: Timestamp, kind: &str, ticket: Option<TicketId>, text: &str) -> Value {
    json!({
        "at": at.0,
        "source": "yardd",
        "kind": kind,
        "ticket": ticket.map(|id| id.to_string()),
        "text": text,
        "post": null,
        "role_machines": [],
    })
}

/// A marked fix that went through a red main's or release run's hold, with
/// who marked it and why (order.md section 4): Activity is its report.
fn hold_passed_text(id: TicketId, payload: &Value) -> String {
    let event = match payload["step"].as_str() {
        Some("merge") => "merged",
        _ => "started",
    };
    let hold = match payload["cause"].as_str() {
        Some(crate::store::HOLD_RELEASE) => "the release run is red",
        _ => "main is red",
    };
    let by = payload["by"].as_str().unwrap_or("unknown");
    let why = payload["why"].as_str().unwrap_or("");
    format!("{id} {event} while {hold}, as its fix (marked by {by}: {why})")
}

/// A save on the ticket's branch no job laid over, found as the branch is
/// deleted (parks.md section 3): Activity is its report, never a post.
const SAVE_UNUSED: &str = "after_merge.save_unused";

/// A commit's first seven characters (console-api.md, the evidence).
fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// The record of a marked fix passing a hold.
const HOLD_PASSED: &str = "main.hold_passed";

/// What an unpark records beyond who did it (console-api.md, "A stop's
/// notice"): the sha of a held workflow commit pushed by hand
/// (identities.md section 5), and `yard unpark --why`.
fn unpark_detail(payload: &Value) -> String {
    let mut text = String::new();
    if let Some(sha) = payload["pushed"].as_str() {
        text += &format!(", {} pushed by hand", short(sha));
    }
    // A plain reason is `ruling`, or `why` when a decision is also named.
    let plain = payload["ruling"]
        .as_str()
        .filter(|ruling| !crate::conductor::names_decision(ruling));
    if let Some(why) = plain.or(payload["why"].as_str()) {
        text += &format!(": {why}");
    }
    text
}

/// One line for a ticket event the activity shows.
fn event_text(name: &str, event: &Event, ticket: &Ticket) -> String {
    let (id, repo) = (ticket.id, repo_name(&ticket.repo));
    match (name, event) {
        (_, Event::SaveUnused { commit }) => {
            format!("{id} saved work {} was not used ({repo})", short(&commit.0))
        }
        (_, Event::Merged { pr, .. }) => format!("{id} merged, PR #{} ({repo})", pr.0),
        (_, Event::Parked(report)) => {
            format!("{id} parked: {} ({repo})", park_reason(report.reason))
        }
        (_, Event::Unparked { by, .. }) if !by.is_empty() => format!("{id} unparked by {by}"),
        (_, Event::Pushed { .. }) => format!("{id} pushed; CI starts ({repo})"),
        (_, Event::CiPassed { .. }) => format!("{id} CI green ({repo})"),
        (_, Event::RerunRequested { .. }) => format!("{id} CI failed: rerun asked ({repo})"),
        (_, Event::CiFixSent { .. }) => format!("{id} CI failed again: fix round sent ({repo})"),
        (SPEND_STOPPED, _) => format!("{id} stopped by the spend brake ({repo})"),
        (UNPARKED, _) => format!("{id} unparked"),
        (name, _) => format!("{id} {name} ({repo})"),
    }
}

/// The line for one of the owner's own writes, or `None` for a kind the
/// owner's buttons do not write. A reply goes to the thread's
/// subscribers, so it names no one.
fn owner_text(post: &Post) -> Option<String> {
    let to = &post.addressee;
    Some(match post.kind {
        PostKind::Post if post.topic.is_some() => "You replied in a thread".to_string(),
        PostKind::Post => format!("You left a note for {to}"),
        PostKind::Answer => format!("You answered {to}'s question"),
        _ => return None,
    })
}

/// The line for an `action` post: its body, which says what the press did
/// ("Paused launching: ..."), under the name of who pressed it: "You
/// paused ..." for the owner, "Flywheel paused ..." for an actor.
fn action_text(post: &Post) -> String {
    let who = match post.sender.as_str() {
        OWNER => "You".to_string(),
        name => {
            let mut chars = name.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    };
    let mut chars = post.body.chars();
    let first: String = chars
        .next()
        .map_or(String::new(), |c| c.to_lowercase().collect());
    format!("{who} {first}{}", chars.as_str())
}

/// A role's post, as `roles/{name}.posts` shows it.
fn role_row(store: &Store, post: &Post) -> Result<Value, StoreError> {
    let decision = match post.kind {
        PostKind::Decision => decision(store, &post.body)?,
        _ => Value::Null,
    };
    // Route state belongs to the post's thread, not a role's current default
    // treated as execution. This head lookup does not load its post history.
    let topic = store.topic_head(post.topic.unwrap_or(post.id))?;
    let roles: Vec<&str> = topic
        .subscribers
        .iter()
        .map(String::as_str)
        .filter(|role| !matches!(*role, OWNER | "yardd"))
        .collect();
    let machines = store.thread_machines(&roles, topic.root.id)?;
    let lines: Vec<&str> = post.body.lines().collect();
    let ticket = post.ticket.map(|id| id.to_string());
    Ok(json!({
        "at": post.at.0,
        "source": post.sender,
        "kind": post.kind.word(),
        "ticket": ticket,
        "text": null,
        "role_machines": machines,
        "post": {
            "id": post.id,
            "at": post.at.0,
            "sender": post.sender,
            "kind": post.kind.word(),
            "ticket": ticket,
            "lines": lines,
            "decision": decision,
        },
    }))
}

/// The decision a decision post names: the first `D-<ticket>-<n>` in its
/// body that the store has. With none, every field is null.
fn decision(store: &Store, body: &str) -> Result<Value, StoreError> {
    for (ticket, n) in decision_names(body) {
        if let Some(decision) = store.decisions(ticket)?.into_iter().find(|d| d.n == n) {
            return Ok(json!({
                "id": decision.name(),
                "ratified_by": decision.ratified_by,
                "ratified_at": decision.ratified_at.map(|at| at.0),
            }));
        }
    }
    Ok(json!({ "id": null, "ratified_by": null, "ratified_at": null }))
}

/// Every `D-<ticket>-<n>` in `text`, in order.
fn decision_names(text: &str) -> Vec<(TicketId, i64)> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter_map(|word| {
            let (ticket, n) = word.strip_prefix("D-")?.split_once('-')?;
            Some((TicketId(ticket.parse().ok()?), n.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_names_are_read_from_a_post_body() {
        assert_eq!(
            decision_names("Hold t-56 (D-56-2), not D-x-1 or D-3.\nSee D-7-10."),
            [(TicketId(56), 2), (TicketId(7), 10)]
        );
        assert!(decision_names("no decision here").is_empty());
    }

    #[test]
    fn a_hand_push_shows_seven_characters_of_its_sha() {
        let detail = unpark_detail(
            &serde_json::json!({"pushed": "0123456789abcdef0123456789abcdef01234567", "why": "by hand"}),
        );
        assert_eq!(detail, ", 0123456 pushed by hand: by hand");
    }
}
