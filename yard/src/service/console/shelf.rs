//! The channel's shelf as the console reads it (`docs/design/console-api.md`,
//! The channel's shelf, Contract): `GET /api/works/{slug}/shelf` and
//! `GET /api/general/shelf`, `shelf[]` on a topic and `shelves[]` on a
//! ticket. The rows themselves are `crate::store::shelf`'s.
//!
//! Edit it for: the shape of a shelf read.

use std::cmp::Reverse;

use serde_json::{Value, json};

use crate::store::{ShelfItem, ShelfKind, Store, StoreError};
use crate::types::TicketId;

/// `GET /api/works/{slug}/shelf`, or with no `work` `GET /api/general/shelf`;
/// `None` for a slug no piece of work or stream has. Sections: `pinned`,
/// oldest pin first; `tickets`, the unpinned ticket items, open first and
/// then newest first; `items`, the unpinned files and links, newest first.
pub fn channel(store: &Store, work: Option<&str>) -> Result<Option<Value>, StoreError> {
    if let Some(slug) = work {
        match store.work(slug) {
            Ok(_) => {}
            Err(StoreError::Board(_)) => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    let mut pinned = Vec::new();
    let mut tickets = Vec::new();
    let mut items = Vec::new();
    for item in store.shelf(work)? {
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
    let mut cards = Vec::new();
    for item in tickets {
        let card = item_json(store, &item)?;
        let open = card["state"].as_str().is_some_and(|state| state != "done");
        cards.push((Reverse(open), Reverse((item.at, item.id)), card));
    }
    cards.sort_by_key(|(open, newest, _)| (*open, *newest));
    Ok(Some(json!({
        "pinned": all_json(store, &pinned)?,
        "tickets": cards.into_iter().map(|(_, _, card)| card).collect::<Vec<_>>(),
        "items": all_json(store, &items)?,
    })))
}

/// `shelf[]` on `GET /api/topics/{id}`: the items whose `topic` is the
/// thread of root `root`, on whichever shelf, oldest first.
pub fn of_topic(store: &Store, root: i64) -> Result<Vec<Value>, StoreError> {
    all_json(store, &store.shelf_of_topic(root)?)
}

/// `shelves[]` on `GET /api/tickets/{id}`: each shelf the ticket is on, as
/// `{work, title}`: the slug and name of its piece of work or stream, or
/// null and "General".
pub fn of_ticket(store: &Store, ticket: TicketId) -> Result<Vec<Value>, StoreError> {
    let mut shelves = Vec::new();
    for work in store.shelves_of_ticket(ticket)? {
        let title = match &work {
            Some(slug) => store.work(slug)?.name,
            None => "General".to_string(),
        };
        shelves.push(json!({ "work": work, "title": title }));
    }
    Ok(shelves)
}

fn all_json(store: &Store, items: &[ShelfItem]) -> Result<Vec<Value>, StoreError> {
    items.iter().map(|item| item_json(store, item)).collect()
}

/// One item, `{id, kind, ref, title, by, at, topic, pinned_by, pinned_at}`;
/// a ticket item's title is the ticket's current one, and it adds `state`, as `GET /api/tickets` gives it, and `lane`,
/// the host of its newest run while it runs, else null. A ticket the store
/// no longer has reads both as null.
fn item_json(store: &Store, item: &ShelfItem) -> Result<Value, StoreError> {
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
    if item.kind == ShelfKind::Ticket {
        let (state, lane) = match item.reference.parse::<TicketId>() {
            Ok(id) => match store.ticket(id) {
                Ok(ticket) => {
                    let id = ticket.id;
                    value["title"] = json!(ticket.title);
                    let state = super::tickets::state_of(store, ticket)?;
                    let lane = match state {
                        "running" => store.runs(id)?.pop().map(|run| run.host),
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
