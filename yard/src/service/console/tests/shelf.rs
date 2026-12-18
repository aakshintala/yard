//! The shelf reads (console-api.md, The channel's shelf, Contract):
//! `GET /api/works/{slug}/shelf`, `GET /api/general/shelf`, `shelf[]` on a
//! thread and `shelves[]` on a ticket, over rows `yardd` writes on its own.

use super::passkey::enrolled_with;
use super::refs::filed_by;
use super::threads::thread;
use super::tickets::{at, json_of, ticket, to_ci};
use super::*;
use crate::store::{FileLimits, NewPost, NewWork, PostKind, ShelfKind};

fn open_work(world: &World, slug: &str, name: &str) {
    world
        .store
        .open_work(&NewWork {
            slug: slug.to_string(),
            name: name.to_string(),
            scope: format!("All of {slug}."),
            keeper: None,
            by: "owner".to_string(),
        })
        .unwrap();
}

/// A thread in the channel `work`.
fn thread_in(world: &World, work: &str, body: &str) -> i64 {
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some("all".to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    };
    world
        .store
        .new_post_placed(&new, &[], Some(work), None)
        .unwrap()
        .id
}

/// The owner's reply in thread `topic` carrying a new file `name`; the
/// file's id.
fn reply_with_file(world: &World, topic: i64, name: &str) -> i64 {
    let limits = FileLimits {
        floor_bytes: 0,
        ..world.config.file_limits()
    };
    let file = world
        .store
        .add_file(name, b"# notes", "owner", &limits)
        .unwrap();
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(topic),
        body: "Here.".to_string(),
    };
    world
        .store
        .new_post_files(&new, &[], &[file.id], "owner", None)
        .unwrap();
    file.id
}

fn refs(section: &Value) -> Vec<&str> {
    section
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {section}"))
        .iter()
        .map(|item| item["ref"].as_str().unwrap())
        .collect()
}

#[test]
fn a_channels_shelf_reads_pinned_then_tickets_open_first_then_newest_items() {
    let (world, _phone) = enrolled_with("shelf-channel", false);
    open_work(&world, "kiln", "The kiln");
    at(&world, 1_796_200_000_000);
    let topic = thread_in(&world, "kiln", "Firing plan.");
    let older = reply_with_file(&world, topic, "older.md");
    at(&world, 1_796_200_001_000);
    let newer = reply_with_file(&world, topic, "newer.md");
    let filed = filed_by(&world, &format!("topic:{topic}"), "Fire it");
    let running = ticket(&world, "example/yard", "Running one", "", None);
    to_ci(&world, running, 77);
    let closed = ticket(&world, "example/yard", "Closed one", "", None);
    world.store.close_ticket(closed).unwrap();
    at(&world, 1_796_200_002_000);
    let store = &world.store;
    for id in [closed, running] {
        let card = (ShelfKind::Ticket, id.to_string(), "A ticket");
        store
            .shelve_for_test(Some("kiln"), (card.0, &card.1, card.2), "owner", false)
            .unwrap();
    }
    let link = (ShelfKind::Link, "https://example.com/glaze", "Glazes");
    store
        .shelve_for_test(Some("kiln"), link, "owner", false)
        .unwrap();
    at(&world, 1_796_200_003_000);
    // Shelved cones, then slips; pinned slips first, then cones.
    let cones = (ShelfKind::Link, "https://example.com/cones", "Cones");
    let slips = (ShelfKind::Link, "https://example.com/slips", "Slips");
    for card in [cones, slips] {
        store
            .shelve_for_test(Some("kiln"), card, "design", false)
            .unwrap();
    }
    at(&world, 1_796_200_003_000);
    store
        .shelve_for_test(Some("kiln"), slips, "design", true)
        .unwrap();
    at(&world, 1_796_200_004_000);
    store
        .shelve_for_test(Some("kiln"), cones, "design", true)
        .unwrap();
    store
        .edit_ticket(
            filed,
            &crate::store::TicketEdit {
                at: Some(1),
                title: Some("Fire it twice"),
                body: None,
                by: "owner",
                running: false,
            },
        )
        .unwrap();

    let shelf = json_of(&world, "/api/works/kiln/shelf");
    assert_eq!(
        refs(&shelf["pinned"]),
        ["https://example.com/slips", "https://example.com/cones"]
    );
    assert_eq!(shelf["pinned"][0]["pinned_by"], "design");
    assert_eq!(shelf["pinned"][0]["pinned_at"], 1_796_200_003_000_i64);
    assert_eq!(shelf["pinned"][1]["pinned_at"], 1_796_200_004_000_i64);
    // Open tickets first, each newest first; a closed one last.
    let (filed, running, closed) = (filed.to_string(), running.to_string(), closed.to_string());
    assert_eq!(refs(&shelf["tickets"]), [&running, &filed, &closed]);
    let card = |id: &str| {
        shelf["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|card| card["ref"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        card(&filed),
        json!({
            "id": card(&filed)["id"], "kind": "ticket", "ref": filed, "title": "Fire it twice",
            "by": "flywheel", "at": 1_796_200_001_000_i64, "topic": topic,
            "pinned_by": null, "pinned_at": null, "state": "ready", "lane": null,
        })
    );
    assert_eq!(
        (
            card(&running)["state"].clone(),
            card(&running)["lane"].clone()
        ),
        (json!("running"), json!("box"))
    );
    assert_eq!(
        (
            card(&closed)["state"].clone(),
            card(&closed)["lane"].clone()
        ),
        (json!("done"), json!(null))
    );
    // Files and links, newest first; neither has a state.
    let (older, newer) = (older.to_string(), newer.to_string());
    assert_eq!(
        refs(&shelf["items"]),
        ["https://example.com/glaze", &newer, &older]
    );
    let file = &shelf["items"][2];
    assert_eq!(
        (&file["kind"], &file["title"], &file["by"], &file["topic"]),
        (
            &json!("file"),
            &json!("older.md"),
            &json!("owner"),
            &json!(topic)
        )
    );
    assert!(file.get("state").is_none(), "{file}");
}

#[test]
fn generals_shelf_holds_threads_in_no_channel_and_an_unknown_slug_is_404() {
    let (world, _phone) = enrolled_with("shelf-general", false);
    open_work(&world, "kiln", "The kiln");
    let general = thread(&world, "In General.");
    let file = reply_with_file(&world, general, "general.md");
    let kiln = thread_in(&world, "kiln", "In the kiln.");
    reply_with_file(&world, kiln, "kiln.md");

    let shelf = json_of(&world, "/api/general/shelf");
    assert_eq!(shelf["pinned"], json!([]));
    assert_eq!(shelf["tickets"], json!([]));
    assert_eq!(refs(&shelf["items"]), [file.to_string()]);
    assert_eq!(
        json_of(&world, "/api/works/kiln/shelf")["items"][0]["title"],
        "kiln.md"
    );
    for path in [
        "/api/works/nowhere/shelf",
        "/api/works//shelf",
        "/api/works/a/b/shelf",
    ] {
        assert_eq!(status(&get(world.addr, path)), "404", "{path}");
    }
}

#[test]
fn a_thread_lists_its_part_of_the_shelf_and_a_ticket_its_shelves() {
    let (world, _phone) = enrolled_with("shelf-topic", false);
    open_work(&world, "kiln", "The kiln");
    let topic = thread_in(&world, "kiln", "Firing plan.");
    let file = reply_with_file(&world, topic, "plan.md");
    let filed = filed_by(&world, &format!("topic:{topic}"), "Fire it");
    let other = thread_in(&world, "kiln", "Another.");
    reply_with_file(&world, other, "other.md");
    let card = (ShelfKind::Ticket, filed.to_string(), "Fire it");
    world
        .store
        .shelve_for_test(None, (card.0, &card.1, card.2), "owner", false)
        .unwrap();

    let read = json_of(&world, &format!("/api/topics/{topic}"));
    assert_eq!(refs(&read["shelf"]), [file.to_string(), filed.to_string()]);
    assert_eq!(read["shelf"][1]["state"], "ready");
    let read = json_of(&world, &format!("/api/tickets/{filed}"));
    assert_eq!(
        read["shelves"],
        json!([{"work": "kiln", "title": "The kiln"}, {"work": null, "title": "General"}])
    );
    let unshelved = ticket(&world, "example/yard", "Nowhere", "", None);
    assert_eq!(
        json_of(&world, &format!("/api/tickets/{unshelved}"))["shelves"],
        json!([])
    );
}

#[test]
fn a_database_error_reading_the_work_is_an_error_not_a_404() {
    let (world, _phone) = enrolled_with("shelf-error", false);
    open_work(&world, "kiln", "The kiln");
    assert!(
        crate::service::console::shelf::channel(&world.store, Some("kiln"))
            .unwrap()
            .is_some()
    );
    assert!(
        crate::service::console::shelf::channel(&world.store, Some("nowhere"))
            .unwrap()
            .is_none()
    );
    crate::store::testing::break_works(&world.store);
    let error = crate::service::console::shelf::channel(&world.store, Some("kiln")).unwrap_err();
    assert!(
        matches!(error, crate::store::StoreError::Sqlite(_)),
        "{error}"
    );
}
