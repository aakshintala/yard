//! The channel's shelf as the console reads it (`docs/design/console-api.md`,
//! The channel's shelf, Contract): `GET /api/works/{slug}/shelf` and
//! `GET /api/general/shelf`, a role's `GET /api/direct/{role}/shelf`,
//! `shelf[]` on a topic and `shelves[]` on a ticket. And its writes, each a
//! session write by the owner: `POST /api/works/{slug}/shelf`,
//! `/api/general/shelf` and `/api/direct/{role}/shelf`,
//! `POST /api/shelf/{id}/pin` and `DELETE /api/shelf/{id}`. The rows
//! themselves are `crate::store::shelf`'s.
//!
//! Edit it for: the shape of a shelf read or write.

use std::cmp::Reverse;

use serde::Deserialize;
use serde_json::{Value, json};

use super::writes::{Refusal, parse};
use crate::store::{OWNER, ShelfItem, ShelfKind, ShelfPlace, ShelfPut, Store, StoreError};
use crate::types::TicketId;

/// The body of a put: `{"ticket": "t-<n>"}` or `{"url": "...", "title": "..."}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Put {
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// `POST /api/works/{slug}/shelf`, `/api/general/shelf` or
/// `/api/direct/{role}/shelf`, as `place` names; the route refuses a role
/// that is not configured first ([`configured`]):
/// 400 `body` for a body with neither `ticket` nor `url`, both, or a
/// `title` beside `ticket`; 400 `title` for a link with no title or a blank
/// one; then the store's refusals (`ref`, 404 `work`, 409 `duplicate`).
pub(super) fn put(
    store: &Store,
    place: ShelfPlace<'_>,
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    let Put { ticket, url, title } = parse(body)?;
    let put = match (ticket, url, title) {
        (Some(ticket), None, None) => ShelfPut::Ticket(ticket),
        (None, Some(_), None) => {
            return Err(Refusal::coded(400, "title", "a link needs a title"));
        }
        (None, Some(url), Some(title)) => ShelfPut::Link { url, title },
        _ => {
            return Err(Refusal::coded(
                400,
                "body",
                "send {\"ticket\": \"t-<n>\"} or {\"url\": \"...\", \"title\": \"...\"}",
            ));
        }
    };
    let item = store.put_on_shelf(place, &put, OWNER)?;
    let reply = json!({ "ok": true, "text": "Put on the shelf", "item": item_json(store, &item)? });
    Ok((reply, None))
}

/// `POST /api/shelf/{id}/pin` with `{"pinned": true}` or `false`. Both are
/// idempotent; 404 `missing` for an id no shelf holds.
pub(super) fn pin(store: &Store, id: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let Pin { pinned } = parse(body)?;
    let item = store.pin_shelf_item(item_id(id)?, pinned, OWNER)?;
    let text = match pinned {
        true => "Pinned",
        false => "Unpinned",
    };
    let reply = json!({ "ok": true, "text": text, "item": item_json(store, &item)? });
    Ok((reply, None))
}

/// `DELETE /api/shelf/{id}`, with no body or `{}`. 404 `missing` for an id
/// no shelf holds.
pub(super) fn remove(
    store: &Store,
    id: &str,
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    if !body.is_empty() {
        let Nothing {} = parse(body)?;
    }
    let item = store.remove_shelf_item(item_id(id)?)?;
    Ok((
        json!({ "ok": true, "text": "Removed from the shelf", "id": item.id }),
        None,
    ))
}

fn item_id(id: &str) -> Result<i64, Refusal> {
    id.parse()
        .map_err(|_| Refusal::coded(404, "missing", &format!("no shelf holds item {id}")))
}

/// `GET /api/works/{slug}/shelf`, or with no `work` `GET /api/general/shelf`;
/// `None` for a slug no channel or piece of work has. [`sections`]' shape.
pub(crate) fn channel(store: &Store, work: Option<&str>) -> Result<Option<Value>, StoreError> {
    if let Some(slug) = work {
        match store.work(slug) {
            Ok(_) => {}
            Err(StoreError::Board(_)) => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    sections(store, work.into()).map(Some)
}

/// `GET /api/direct/{role}/shelf`, `roles` being the configured ones: read
/// for one of them, and for any other name that had a Direct conversation
/// or a shelf row (a retired role, D-1508-1 point 4); else `None`.
pub(crate) fn direct(
    store: &Store,
    roles: &[&str],
    role: &str,
) -> Result<Option<Value>, StoreError> {
    let place = ShelfPlace::Direct(role);
    if !roles.contains(&role) && !store.had_conversation(role)? && store.shelf(place)?.is_empty() {
        return Ok(None);
    }
    sections(store, place).map(Some)
}

/// Refuses a put on the Direct shelf of a name that is not one of `roles`,
/// the configured ones: a retired role's shelf is read only.
pub(crate) fn configured(roles: &[&str], role: &str) -> Result<(), StoreError> {
    if roles.contains(&role) {
        return Ok(());
    }
    Err(StoreError::Shelf {
        code: "role",
        reason: format!("no configured role is named {role}"),
    })
}

/// A shelf's read. Sections: `pinned`, oldest pin first; `tickets`, the
/// unpinned ticket items, open first and then newest first; `items`, the
/// unpinned files and links, newest first.
fn sections(store: &Store, place: ShelfPlace<'_>) -> Result<Value, StoreError> {
    let mut pinned = Vec::new();
    let mut tickets = Vec::new();
    let mut items = Vec::new();
    for item in store.shelf(place)? {
        if item.pinned_at.is_some() {
            pinned.push(item);
        } else if item.kind == ShelfKind::Ticket {
            tickets.push(item);
        } else {
            items.push(item);
        }
    }
    pinned.sort_by_key(|item| (item.pinned_at, item.id));
    items.sort_by_key(|item| Reverse((item.at, item.id)));
    let mut ready = super::tickets::ReadyList::default();
    let mut cards = Vec::new();
    for item in tickets {
        let card = item_with_ready(store, &item, &mut ready)?;
        let open = card["state"].as_str().is_some_and(|state| state != "done");
        cards.push((Reverse(open), Reverse((item.at, item.id)), card));
    }
    cards.sort_by_key(|(open, newest, _)| (*open, *newest));
    Ok(json!({
        "pinned": all_json(store, &pinned, &mut ready)?,
        "tickets": cards.into_iter().map(|(_, _, card)| card).collect::<Vec<_>>(),
        "items": all_json(store, &items, &mut ready)?,
    }))
}

/// `shelf[]` on `GET /api/topics/{id}`: the items whose `topic` is the
/// thread of root `root`, on whichever shelf, oldest first.
pub(super) fn of_topic(
    store: &Store,
    root: i64,
    ready: &mut super::tickets::ReadyList,
) -> Result<Vec<Value>, StoreError> {
    all_json(store, &store.shelf_of_topic(root)?, ready)
}

/// `shelves[]` on `GET /api/tickets/{id}`: each shelf the ticket is on, as
/// `{work, direct, title}`: the slug of its piece of work or stream and its
/// name; or the role of its Direct shelf and "Direct · <role>"; or two nulls
/// and "General".
pub(crate) fn of_ticket(store: &Store, ticket: TicketId) -> Result<Vec<Value>, StoreError> {
    let mut shelves = Vec::new();
    for (work, direct) in store.shelves_of_ticket(ticket)? {
        let title = match (&work, &direct) {
            (Some(slug), _) => store.work(slug)?.name,
            (None, Some(role)) => format!("Direct · {role}"),
            (None, None) => "General".to_string(),
        };
        shelves.push(json!({ "work": work, "direct": direct, "title": title }));
    }
    Ok(shelves)
}

fn all_json(
    store: &Store,
    items: &[ShelfItem],
    ready: &mut super::tickets::ReadyList,
) -> Result<Vec<Value>, StoreError> {
    items
        .iter()
        .map(|item| item_with_ready(store, item, ready))
        .collect()
}

/// One item, `{id, kind, ref, title, by, at, topic, pinned_by, pinned_at}`;
/// a ticket item's title is the ticket's current one, and it adds `state`, as `GET /api/tickets` gives it, and `lane`,
/// the host of its newest run while it runs, else null. A ticket the store
/// no longer has reads both as null.
pub(crate) fn item_json(store: &Store, item: &ShelfItem) -> Result<Value, StoreError> {
    item_with_ready(store, item, &mut super::tickets::ReadyList::default())
}

fn item_with_ready(
    store: &Store,
    item: &ShelfItem,
    ready: &mut super::tickets::ReadyList,
) -> Result<Value, StoreError> {
    let mut value = json!({
        "id": item.id,
        "kind": item.kind.word(),
        "ref": item.reference,
        "title": item.title,
        "by": item.by,
        "at": item.at.0,
        "topic": item.topic,
        "pinned_by": item.pinned_by,
        "pinned_at": item.pinned_at.map(|at| at.0),
    });
    if item.kind == ShelfKind::File
        && let Ok(id) = item.reference.parse::<i64>()
        && let Some(file) = store.file(id)?
    {
        let mut file = json!(file);
        if let Some(fields) = file.as_object_mut() {
            fields.remove("id");
        }
        value["file"] = file;
    }
    if item.kind == ShelfKind::Ticket {
        let (state, lane) = match item.reference.parse::<TicketId>() {
            Ok(id) => match store.ticket(id) {
                Ok(ticket) => {
                    let id = ticket.id;
                    value["title"] = json!(ticket.title);
                    let state = super::tickets::state_with_ready(store, ticket, ready)?;
                    let lane = match state {
                        "running" => store
                            .runs(id)?
                            .pop()
                            .map(|run| crate::config::shown_host(&run.host)),
                        _ => None,
                    };
                    (Some(state), lane)
                }
                Err(StoreError::NoTicket(_)) => (None, None),
                Err(error) => return Err(error),
            },
            Err(_) => (None, None),
        };
        value["state"] = json!(state);
        value["lane"] = json!(lane);
    }
    Ok(value)
}
