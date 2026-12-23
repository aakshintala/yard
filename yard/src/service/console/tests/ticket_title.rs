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
    let post = |kind, ticket| {
        let new = NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("owner".to_string()),
            kind,
            ticket,
            reply_to: None,
            body: "A screenshot.".to_string(),
        };
        world.store.new_post(&new).unwrap().id
    };
    let about = post(PostKind::Post, Some(filed));
    let plain = post(PostKind::Post, None);

    let titles = |title: &str| {
        let inbox = json_of(&world, "/api/inbox");
        let needs = json_of(&world, "/api/needs-you");
        let general = json_of(&world, "/api/topics?general=1");
        let direct = json_of(&world, "/api/direct/flywheel");
        // The Direct page reads its titles apart from the other lists.
        let page = direct["topics"].as_array().unwrap();
        assert!(page.iter().any(|t| t["id"] == about), "{direct}");
        let lists = [
            &inbox["unread"],
            &needs["topics"],
            &general["topics"],
            &direct["topics"],
        ];
        for list in lists {
            if list.as_array().unwrap().iter().any(|t| t["id"] == about) {
                assert_eq!(entry(list, about)["ticket_title"], title, "{list}");
                assert_eq!(entry(list, plain)["ticket_title"], Value::Null);
            }
        }
        for (id, want) in [(about, json!(title)), (plain, Value::Null)] {
            let read = json_of(&world, &format!("/api/topics/{id}"));
            assert_eq!(read["ticket_title"], want, "{read}");
        }
        lists.map(|list| list.as_array().map_or(0, Vec::len))
    };
    let held = titles("Renamed panes");
    assert!(held.iter().sum::<usize>() >= 4, "{held:?}");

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
