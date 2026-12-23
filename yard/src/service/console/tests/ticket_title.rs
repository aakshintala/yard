//! The `ticket_title` beside `ticket` in the thread reads (console-api.md,
//! `GET /api/needs-you`): the ticket's current title, or null.

use super::tickets::{json_of, ticket};
use super::*;
use crate::store::{NewPost, PostKind, TicketEdit};

/// The entry for thread `id` in `list`.
fn entry(list: &Value, id: i64) -> Value {
    let found = list.as_array().unwrap().iter().find(|t| t["id"] == id);
    found.unwrap_or_else(|| panic!("{id} in {list}")).clone()
}

#[test]
fn a_thread_read_names_its_tickets_current_title_or_null() {
    let world = world("ticket-title", Duration::from_secs(2));
    let filed = ticket(&world, "o/yard", "Renamed panes", "Body.", None);
    let post = |addressee: &str, kind, ticket| {
        let new = NewPost {
            sender: "flywheel".to_string(),
            addressee: Some(addressee.to_string()),
            kind,
            ticket,
            reply_to: None,
            body: "A screenshot.".to_string(),
        };
        world.store.new_post(&new).unwrap().id
    };
    // Each pair is a root about the ticket and one about none. A question
    // waits on the owner, so it is in Needs you; a post is only unread; a
    // post to `all` is in General, read with `all=1` as the owner is not in it.
    let pair = |to, kind| (post(to, kind, Some(filed)), post(to, kind, None));
    let owed = pair("owner", PostKind::Question);
    let unread = pair("owner", PostKind::Post);
    let general = pair("all", PostKind::Post);

    let titles = |title: &str| {
        let inbox = json_of(&world, "/api/inbox");
        let needs = json_of(&world, "/api/needs-you");
        let topics = json_of(&world, "/api/topics?general=1&all=1");
        let direct = json_of(&world, "/api/direct/flywheel");
        // Every list must hold its pair: `entry` fails when one is missing.
        for (list, (about, plain)) in [
            (&needs["topics"], owed),
            (&inbox["needs"], owed),
            (&inbox["unread"], unread),
            (&topics["topics"], general),
            (&direct["topics"], unread),
        ] {
            assert_eq!(entry(list, about)["ticket_title"], title, "{list}");
            let none = entry(list, plain);
            assert_eq!(none.get("ticket_title"), Some(&Value::Null), "{list}");
        }
        for (about, plain) in [owed, unread, general] {
            for (id, want) in [(about, json!(title)), (plain, Value::Null)] {
                let read = json_of(&world, &format!("/api/topics/{id}"));
                assert_eq!(read.get("ticket_title"), Some(&want), "{read}");
            }
        }
    };
    titles("Renamed panes");

    let edit = TicketEdit {
        at: Some(1),
        title: Some("Panes keep their names"),
        body: None,
        by: "owner",
        running: false,
    };
    world.store.edit_ticket(filed, &edit).unwrap();
    titles("Panes keep their names");
}
