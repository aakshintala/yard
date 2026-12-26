//! The shelf reads (console-api.md, The channel's shelf, Contract):
//! `GET /api/works/{slug}/shelf`, `GET /api/general/shelf`, `shelf[]` on a
//! thread and `shelves[]` on a ticket, over rows `yardd` writes on its own;
//! and the session writes: put, pin and remove.

use super::passkey::{Authenticator, enrolled_with, request};
use super::refs::filed_by;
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

/// A thread in General: the owner's, to everyone, so no Direct view shows it.
fn general_thread(world: &World, body: &str) -> i64 {
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some("all".to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    };
    world.store.new_post(&new).unwrap().id
}

/// The owner's reply in thread `topic` carrying a new file `name`; the
/// file's id.
fn reply_with_file(world: &World, topic: i64, name: &str) -> i64 {
    reply_with_bytes(world, topic, name, b"# notes")
}

fn reply_with_bytes(world: &World, topic: i64, name: &str, bytes: &[u8]) -> i64 {
    let limits = FileLimits {
        floor_bytes: 0,
        ..world.config.file_limits()
    };
    let file = world.store.add_file(name, bytes, "owner", &limits).unwrap();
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
fn file_metadata_is_identical_on_all_shelf_reads() {
    let (world, _phone) = enrolled_with("shelf-files", false);
    open_work(&world, "kiln", "The kiln");
    let topics = [
        (thread_in(&world, "kiln", "Firing"), "/api/works/kiln/shelf"),
        (general_thread(&world, "General"), "/api/general/shelf"),
    ];
    for (topic, path) in topics {
        let image = reply_with_bytes(
            &world,
            topic,
            "image.png",
            &crate::store::picture_samples::png(32, 24),
        );
        let text = reply_with_file(&world, topic, "notes.md");
        let removed = reply_with_file(&world, topic, "removed.md");
        let missing = reply_with_bytes(&world, topic, "missing.md", b"# missing bytes");
        world.store.remove_file(removed, "owner").unwrap();
        let hash = world.store.file(missing).unwrap().unwrap().hash;
        std::fs::remove_file(world.dir.join("files").join(hash)).unwrap();
        let channel = json_of(&world, path);
        let topic_read = json_of(&world, &format!("/api/topics/{topic}"));
        for (id, name, removed, missing) in [
            (image, "image.png", false, false),
            (text, "notes.md", false, false),
            (removed, "removed.md", true, false),
            (missing, "missing.md", false, true),
        ] {
            let reference = id.to_string();
            let find = |items: &Value| {
                items
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|v| v["ref"] == reference)
                    .unwrap()["file"]
                    .clone()
            };
            let actual = find(&channel["items"]);
            assert_eq!(actual, find(&topic_read["shelf"]));
            assert_eq!(actual["name"], name);
            assert_eq!(actual["removed"], removed);
            assert_eq!(actual["missing"], missing);
            assert!(actual["size"].as_u64().unwrap() > 0);
            assert!(actual["kind"].is_string());
            if id == image {
                assert_eq!(
                    (actual["width"].as_u64(), actual["height"].as_u64()),
                    (Some(32), Some(24))
                );
            }
        }
    }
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
    let general = general_thread(&world, "In General.");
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
        assert_eq!(status(&owner_get(&world, path)), "404", "{path}");
    }
}

#[test]
fn shelf_ticket_items_do_not_multiply_ready_list_work() {
    let (world, _phone) = enrolled_with("shelf-ready-work", false);
    for i in 0..400 {
        crate::store::testing::ticket(&world.store, &format!("Ready {i}"), &[]);
    }
    for i in 0..40 {
        let id = ticket(&world, "example/yard", &format!("Shelved {i}"), "", None);
        world
            .store
            .shelve_for_test(
                None,
                (ShelfKind::Ticket, &id.to_string(), "Ticket"),
                "owner",
                false,
            )
            .unwrap();
    }
    let start = std::time::Instant::now();
    for _ in 0..3 {
        world.store.ready_list().unwrap();
    }
    let one_ready = start.elapsed() / 3;
    world.store.count_ready_reads(true);
    let start = std::time::Instant::now();
    let read = json_of(&world, "/api/general/shelf");
    let elapsed = start.elapsed();
    assert_eq!(world.store.count_ready_reads(false), 1);
    eprintln!("40-ticket shelf read {elapsed:?}; one ready-list read {one_ready:?}");
    assert_eq!(read["tickets"].as_array().unwrap().len(), 40);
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

    world.store.count_ready_reads(true);
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    assert_eq!(world.store.count_ready_reads(false), 1);
    assert_eq!(refs(&read["shelf"]), [file.to_string(), filed.to_string()]);
    assert_eq!(read["shelf"][1]["state"], "ready");
    let read = json_of(&world, &format!("/api/tickets/{filed}"));
    assert_eq!(
        read["shelves"],
        json!([
            {"work": "kiln", "direct": null, "title": "The kiln"},
            {"work": null, "direct": null, "title": "General"},
        ])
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

/// `body` sent with `method` to `path` in `phone`'s session, unsigned: the
/// status and the JSON reply.
fn sent(
    world: &World,
    phone: &Authenticator,
    method: &str,
    path: &str,
    body: &Value,
) -> (String, Value) {
    let answer = request(
        world.addr,
        Some(&phone.session),
        method,
        path,
        &body.to_string(),
        None,
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

/// A refusal's status and `error`.
fn refused(
    world: &World,
    phone: &Authenticator,
    method: &str,
    path: &str,
    body: &Value,
) -> (String, Value) {
    let (code, reply) = sent(world, phone, method, path, body);
    assert_eq!(reply["ok"], false, "{method} {path} {body}: {reply}");
    (code, reply["error"].clone())
}

#[test]
fn the_owner_puts_a_ticket_or_a_link_on_a_shelf_in_the_session_tier() {
    // Signed writes on: the shelf writes still need no assertion.
    let (world, phone) = enrolled_with("shelf-put", true);
    open_work(&world, "kiln", "The kiln");
    let filed = ticket(&world, "example/yard", "Fire it", "", None).to_string();

    let (code, reply) = sent(
        &world,
        &phone,
        "POST",
        "/api/works/kiln/shelf",
        &json!({"ticket": filed}),
    );
    assert_eq!(code, "200", "{reply}");
    assert_eq!(reply["text"], "Put on the shelf");
    let item = &reply["item"];
    assert_eq!(
        (
            &item["kind"],
            &item["ref"],
            &item["title"],
            &item["by"],
            &item["state"]
        ),
        (
            &json!("ticket"),
            &json!(filed),
            &json!("Fire it"),
            &json!("owner"),
            &json!("ready")
        )
    );
    assert_eq!(item["topic"], Value::Null);
    let link = json!({"url": "https://example.com/cones", "title": "Cone chart"});
    let (code, reply) = sent(&world, &phone, "POST", "/api/general/shelf", &link);
    assert_eq!(code, "200", "{reply}");
    assert_eq!(
        (
            &reply["item"]["kind"],
            &reply["item"]["ref"],
            &reply["item"]["title"]
        ),
        (
            &json!("link"),
            &json!("https://example.com/cones"),
            &json!("Cone chart")
        )
    );
    assert!(reply["item"].get("state").is_none(), "{reply}");

    let kiln = json_of(&world, "/api/works/kiln/shelf");
    assert_eq!(refs(&kiln["tickets"]), [&filed]);
    assert_eq!(kiln["items"], json!([]));
    let general = json_of(&world, "/api/general/shelf");
    assert_eq!(refs(&general["items"]), ["https://example.com/cones"]);
    // The same ref twice on one shelf is 409; on another shelf it is new.
    for (path, body) in [
        ("/api/works/kiln/shelf", json!({"ticket": filed})),
        ("/api/general/shelf", link.clone()),
    ] {
        assert_eq!(
            refused(&world, &phone, "POST", path, &body),
            ("409".to_string(), json!("duplicate")),
            "{path}"
        );
    }
    let (code, _) = sent(
        &world,
        &phone,
        "POST",
        "/api/general/shelf",
        &json!({"ticket": filed}),
    );
    assert_eq!(code, "200");
    let (code, _) = sent(&world, &phone, "POST", "/api/works/kiln/shelf", &link);
    assert_eq!(code, "200");
}

#[test]
fn a_put_with_a_bad_body_ticket_url_title_or_slug_is_refused() {
    let (world, phone) = enrolled_with("shelf-put-refused", false);
    open_work(&world, "kiln", "The kiln");
    let filed = ticket(&world, "example/yard", "Fire it", "", None).to_string();
    let path = "/api/works/kiln/shelf";
    let cases = [
        (json!({}), "400", "body"),
        (
            json!({"ticket": filed, "url": "https://example.com/a", "title": "A"}),
            "400",
            "body",
        ),
        (json!({"ticket": filed, "title": "A"}), "400", "body"),
        (json!({"url": "https://example.com/a"}), "400", "title"),
        (
            json!({"url": "https://example.com/a", "title": ""}),
            "400",
            "title",
        ),
        (
            json!({"url": "https://example.com/a", "title": "  "}),
            "400",
            "title",
        ),
        (json!({"ticket": "t-999999"}), "400", "ref"),
        (json!({"ticket": "kiln"}), "400", "ref"),
        (
            json!({"url": "ftp://example.com/a", "title": "A"}),
            "400",
            "ref",
        ),
        (
            json!({"url": "javascript:alert(1)", "title": "A"}),
            "400",
            "ref",
        ),
        (json!({"url": "https://", "title": "A"}), "400", "ref"),
    ];
    for (body, status, error) in cases {
        assert_eq!(
            refused(&world, &phone, "POST", path, &body),
            (status.to_string(), json!(error)),
            "{body}"
        );
    }
    // An unknown field is the parser's 400.
    let body = json!({"ticket": filed, "pinned": true});
    assert_eq!(refused(&world, &phone, "POST", path, &body).0, "400");
    let (code, _) = sent(
        &world,
        &phone,
        "POST",
        "/api/works/nowhere/shelf",
        &json!({"ticket": filed}),
    );
    assert_eq!(code, "404");
    let shelf = json_of(&world, path);
    assert_eq!(
        (shelf["tickets"].clone(), shelf["items"].clone()),
        (json!([]), json!([]))
    );
    // Without a session nothing is written.
    let answer = request(
        world.addr,
        None,
        "POST",
        path,
        &json!({"ticket": filed}).to_string(),
        None,
    );
    assert_eq!(status(&answer), "401", "{answer}");
}

#[test]
fn pin_and_unpin_are_idempotent_and_a_removal_takes_the_item_off() {
    let (world, phone) = enrolled_with("shelf-pin", false);
    let link = json!({"url": "https://example.com/slips", "title": "Slips"});
    let (_, reply) = sent(&world, &phone, "POST", "/api/general/shelf", &link);
    let id = reply["item"]["id"].as_i64().unwrap();
    let pin = format!("/api/shelf/{id}/pin");

    let (code, first) = sent(&world, &phone, "POST", &pin, &json!({"pinned": true}));
    assert_eq!(code, "200", "{first}");
    assert_eq!(
        (&first["text"], &first["item"]["pinned_by"]),
        (&json!("Pinned"), &json!("owner"))
    );
    assert!(first["item"]["pinned_at"].is_i64(), "{first}");
    world.clock.advance(std::time::Duration::from_secs(60));
    let (code, again) = sent(&world, &phone, "POST", &pin, &json!({"pinned": true}));
    assert_eq!(code, "200");
    assert_eq!(again["item"]["pinned_at"], first["item"]["pinned_at"]);
    assert_eq!(
        refs(&json_of(&world, "/api/general/shelf")["pinned"]),
        ["https://example.com/slips"]
    );
    for _ in 0..2 {
        let (code, reply) = sent(&world, &phone, "POST", &pin, &json!({"pinned": false}));
        assert_eq!(code, "200", "{reply}");
        assert_eq!(reply["text"], "Unpinned");
        assert_eq!(
            (&reply["item"]["pinned_by"], &reply["item"]["pinned_at"]),
            (&Value::Null, &Value::Null)
        );
    }
    for body in [
        json!({}),
        json!({"pinned": "yes"}),
        json!({"pinned": true, "by": "x"}),
    ] {
        assert_eq!(
            refused(&world, &phone, "POST", &pin, &body).0,
            "400",
            "{body}"
        );
    }
    // A POST to the item itself is 405.
    let item = format!("/api/shelf/{id}");
    assert_eq!(sent(&world, &phone, "POST", &item, &json!({})).0, "405");

    // A DELETE with no body and no content type removes the item.
    let text = format!(
        "DELETE {item} HTTP/1.1\r\nOrigin: {}\r\nCookie: yard_session={}\r\nContent-Length: 0\r\n\r\n",
        super::passkey::origin(world.addr),
        phone.session
    );
    let answer = send(world.addr, text.as_bytes());
    assert_eq!(status(&answer), "200", "{answer}");
    let reply: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(
        reply,
        json!({"ok": true, "text": "Removed from the shelf", "id": id})
    );
    assert_eq!(json_of(&world, "/api/general/shelf")["items"], json!([]));
    for (method, path) in [("DELETE", item.as_str()), ("POST", pin.as_str())] {
        assert_eq!(
            refused(&world, &phone, method, path, &json!({"pinned": true})).0,
            if method == "DELETE" { "400" } else { "404" },
            "{method} {path}"
        );
    }
    assert_eq!(
        refused(&world, &phone, "DELETE", &item, &json!({})),
        ("404".to_string(), json!("missing"))
    );
    assert_eq!(
        refused(&world, &phone, "DELETE", "/api/shelf/nope", &json!({})),
        ("404".to_string(), json!("missing"))
    );
}

#[test]
fn a_direct_shelf_reads_and_writes_as_a_channels_does() {
    let (world, phone) = enrolled_with("shelf-direct", true);
    let filed = ticket(&world, "example/yard", "Fire it", "", None).to_string();
    let path = "/api/direct/flywheel/shelf";
    let empty = json!({"pinned": [], "tickets": [], "items": []});
    assert_eq!(json_of(&world, path), empty);

    let (code, reply) = sent(&world, &phone, "POST", path, &json!({"ticket": filed}));
    assert_eq!(code, "200", "{reply}");
    let id = reply["item"]["id"].as_i64().unwrap();
    let link = json!({"url": "https://example.com/mock", "title": "Mock"});
    let (code, reply) = sent(&world, &phone, "POST", path, &link);
    assert_eq!(code, "200", "{reply}");
    assert_eq!(
        refused(&world, &phone, "POST", path, &link),
        ("409".to_string(), json!("duplicate"))
    );
    let read = json_of(&world, path);
    assert_eq!(refs(&read["tickets"]), [filed.as_str()]);
    assert_eq!(refs(&read["items"]), ["https://example.com/mock"]);
    assert_eq!(json_of(&world, "/api/general/shelf"), empty);
    assert_eq!(
        json_of(&world, &format!("/api/tickets/{filed}"))["shelves"],
        json!([{"work": null, "direct": "flywheel", "title": "Direct · flywheel"}])
    );

    let pin = format!("/api/shelf/{id}/pin");
    let (code, reply) = sent(&world, &phone, "POST", &pin, &json!({"pinned": true}));
    assert_eq!(code, "200", "{reply}");
    assert_eq!(refs(&json_of(&world, path)["pinned"]), [filed.as_str()]);
    let (code, reply) = sent(&world, &phone, "POST", &pin, &json!({"pinned": false}));
    assert_eq!(code, "200", "{reply}");
    let read = json_of(&world, path);
    assert_eq!(read["pinned"], json!([]));
    assert_eq!(refs(&read["tickets"]), [filed.as_str()]);
    let item = format!("/api/shelf/{id}");
    let (code, reply) = sent(&world, &phone, "DELETE", &item, &json!({}));
    assert_eq!(code, "200", "{reply}");
    let read = json_of(&world, path);
    assert_eq!(read["pinned"], json!([]));
    assert_eq!(read["tickets"], json!([]));
}

#[test]
fn a_retired_roles_direct_shelf_is_read_only_and_an_unknown_names_is_404() {
    let (world, phone) = enrolled_with("shelf-direct-retired", false);
    let filed = ticket(&world, "example/yard", "Fire it", "", None).to_string();
    // Retired with a standing conversation, and retired with a row only.
    crate::store::legacy_standing_topic(&world.store, "glazer");
    world.store.move_direct_threads().unwrap();
    let row = (ShelfKind::Link, "https://example.com/old", "Old");
    let old = world
        .store
        .put_on_shelf(
            crate::store::ShelfPlace::Direct("packer"),
            &crate::store::ShelfPut::Link {
                url: row.1.to_string(),
                title: row.2.to_string(),
            },
            "owner",
        )
        .unwrap()
        .id;
    assert_eq!(
        json_of(&world, "/api/direct/glazer/shelf"),
        json!({"pinned": [], "tickets": [], "items": []})
    );
    let read = json_of(&world, "/api/direct/packer/shelf");
    assert_eq!(refs(&read["items"]), [row.1]);
    for role in ["glazer", "packer", "nobody"] {
        let path = format!("/api/direct/{role}/shelf");
        assert_eq!(
            refused(&world, &phone, "POST", &path, &json!({"ticket": filed})),
            ("404".to_string(), json!("role")),
            "{role}"
        );
    }
    for path in ["/api/direct/nobody/shelf", "/api/direct//shelf"] {
        assert_eq!(status(&owner_get(&world, path)), "404", "{path}");
    }
    // Pin, unpin and remove go by id, and still work.
    let pin = format!("/api/shelf/{old}/pin");
    let (code, reply) = sent(&world, &phone, "POST", &pin, &json!({"pinned": true}));
    assert_eq!(code, "200", "{reply}");
    let read = json_of(&world, "/api/direct/packer/shelf");
    assert_eq!(refs(&read["pinned"]), [row.1]);
    assert_eq!(read["items"], json!([]));
    let (code, reply) = sent(&world, &phone, "POST", &pin, &json!({"pinned": false}));
    assert_eq!(code, "200", "{reply}");
    let read = json_of(&world, "/api/direct/packer/shelf");
    assert_eq!(read["pinned"], json!([]));
    assert_eq!(refs(&read["items"]), [row.1]);
    let item = format!("/api/shelf/{old}");
    let (code, reply) = sent(&world, &phone, "DELETE", &item, &json!({}));
    assert_eq!(code, "200", "{reply}");
}
