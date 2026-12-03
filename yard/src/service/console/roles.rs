//! The role reads of the console API: `GET /api/roles` and
//! `GET /api/roles/{name}` (`docs/design/console-api.md`). A role's open
//! topics with the owner are `GET /api/topics?state=open&role=<name>`, so
//! the sheet does not repeat them.

use serde_json::{Value, json};

use super::tickets::start_of_day;
use crate::store::{Post, PostKind, ROLES, RoleStatus, Store, StoreError};
use crate::types::TicketId;

/// The kinds a role sheet lists.
const SHEET_KINDS: [PostKind; 3] = [PostKind::Decision, PostKind::Alert, PostKind::Report];

fn head(name: &str, status: Option<&RoleStatus>) -> Value {
    json!({
        "name": name,
        "doing": status.map(|status| &status.doing),
        "since": status.map(|status| status.since.0),
    })
}

/// `GET /api/roles`.
pub fn list(store: &Store) -> Result<Value, StoreError> {
    let roles = ROLES
        .iter()
        .map(|name| Ok(head(name, store.role_status(name)?.as_ref())))
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(json!({ "roles": roles }))
}

/// `GET /api/roles/{name}`; `None` for a name that is not a role.
pub fn one(store: &Store, name: &str) -> Result<Option<Value>, StoreError> {
    if !ROLES.contains(&name) {
        return Ok(None);
    }
    let status = store.role_status(name)?;
    let today = start_of_day(store.now());
    let posts = store
        .posts_from(name, today, &SHEET_KINDS)?
        .iter()
        .map(|post| sheet_post(store, post))
        .collect::<Result<Vec<_>, _>>()?;
    let mut value = head(name, status.as_ref());
    if let Value::Object(map) = &mut value {
        let waiting = status.map(|status| status.waiting).unwrap_or_default();
        map.insert("waiting".to_string(), json!(waiting));
        map.insert("posts".to_string(), json!(posts));
    }
    Ok(Some(value))
}

/// A post as a role sheet and activity show it.
fn sheet_post(store: &Store, post: &Post) -> Result<Value, StoreError> {
    let decision = match post.kind {
        PostKind::Decision => Some(decision(store, &post.body)?),
        _ => None,
    };
    Ok(json!({
        "id": post.id,
        "at": post.at.0,
        "sender": post.sender,
        "kind": post.kind.word(),
        "ticket": post.ticket.map(|ticket| ticket.to_string()),
        "lines": post.body.lines().collect::<Vec<_>>(),
        "decision": decision,
    }))
}

/// The ticket decision a decision post names as `D-<ticket>-<n>` in its
/// body, the first one the store has. A post that names none has no id:
/// a decision with no ticket has none in the store.
fn decision(store: &Store, body: &str) -> Result<Value, StoreError> {
    for word in body.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let Some((ticket, n)) = word
            .strip_prefix("D-")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(ticket, n)| Some((ticket.parse().ok()?, n.parse::<i64>().ok()?)))
        else {
            continue;
        };
        let decisions = store.decisions(TicketId(ticket))?;
        if let Some(found) = decisions.iter().find(|decision| decision.n == n) {
            // debt: ratified_at is null until decisions store a ratification
            // time (console API slice 6).
            return Ok(json!({
                "id": found.name(),
                "ratified_by": found.ratified_by,
                "ratified_at": null,
            }));
        }
    }
    Ok(json!({ "id": null, "ratified_by": null, "ratified_at": null }))
}
