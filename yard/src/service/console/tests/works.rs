//! Editing a channel (console-api.md, "Channels"): `POST /api/works/{slug}`,
//! its two tiers, the event each change writes, and the rule that no two
//! places show the same name.

use super::passkey::{Authenticator, enrolled_with, request};
use super::threads::{ok, pressed, refused, write};
use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, NewWork, PostKind, WORK_EDITED};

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

/// The name, scope and keeper of the channel `slug`.
fn shown(world: &World, slug: &str) -> (String, String, Option<String>) {
    let work = world.store.work(slug).unwrap();
    (work.name, work.scope, work.keeper)
}

/// An edit that names `keeper`, with its one-use challenge.
fn keeper_edit(world: &World, phone: &Authenticator, slug: &str, body: Value) -> (String, Value) {
    let path = format!("/api/works/{slug}");
    pressed(world, phone, &path, &body.to_string())
}

fn payloads(world: &World) -> Vec<Value> {
    let events = world.store.work_events().unwrap();
    assert!(events.iter().all(|event| event.name == WORK_EDITED));
    events.into_iter().map(|event| event.payload).collect()
}

fn thread_count(world: &World) -> usize {
    json_of(world, "/api/topics?work=kiln&state=any&order=started")["topics"]
        .as_array()
        .unwrap()
        .len()
}

#[test]
fn each_field_and_all_three_are_edited_with_one_event_each() {
    let (world, phone) = enrolled_with("works-edit", false);
    open_work(&world, "kiln", "Kiln");
    let path = "/api/works/kiln";
    let reply = ok(&world, &phone, path, json!({"name": " The kiln "}));
    assert_eq!(
        (&reply["text"], &reply["slug"]),
        (&json!("Channel The kiln saved"), &json!("kiln"))
    );
    ok(&world, &phone, path, json!({"scope": "Firing."}));
    let (code, value) = keeper_edit(&world, &phone, "kiln", json!({"keeper": "switchyard"}));
    assert_eq!(code, "200", "{value}");
    let (code, value) = keeper_edit(
        &world,
        &phone,
        "kiln",
        json!({"name": "Ovens", "scope": "All ovens.", "keeper": null}),
    );
    assert_eq!(code, "200", "{value}");
    assert_eq!(
        shown(&world, "kiln"),
        ("Ovens".to_string(), "All ovens.".to_string(), None)
    );
    assert_eq!(
        payloads(&world),
        [
            json!({"by": "owner", "name": {"old": "Kiln", "new": "The kiln"}}),
            json!({"by": "owner", "scope": {"old": "All of kiln.", "new": "Firing."}}),
            json!({"by": "owner", "keeper": {"old": null, "new": "switchyard"}}),
            json!({
                "by": "owner",
                "name": {"old": "The kiln", "new": "Ovens"},
                "scope": {"old": "Firing.", "new": "All ovens."},
                "keeper": {"old": "switchyard", "new": null},
            }),
        ]
    );
    // What changes nothing writes no event, and no edit posts anything.
    ok(&world, &phone, path, json!({"name": "Ovens"}));
    ok(&world, &phone, path, json!({}));
    assert_eq!(payloads(&world).len(), 4);
    assert_eq!(thread_count(&world), 0);
}

#[test]
fn a_bad_edit_is_refused_and_writes_nothing() {
    let (world, phone) = enrolled_with("works-edit-bad", false);
    open_work(&world, "kiln", "Kiln");
    let before = shown(&world, "kiln");
    let path = "/api/works/kiln";
    let long = "x".repeat(141);
    for bad in [
        json!({"name": " "}),
        json!({"scope": ""}),
        json!({"name": long}),
        json!({"scope": long}),
        json!({"scope": "Two\nlines."}),
        json!({"name": "Fine", "scope": " "}),
        json!({"slug": "oven"}),
    ] {
        refused(&world, &phone, path, bad, "400");
    }
    let (code, value) = keeper_edit(&world, &phone, "kiln", json!({"keeper": "nobody"}));
    assert_eq!(code, "400", "{value}");
    let (code, value) = write(
        &world,
        &phone,
        "/api/works/general",
        &json!({"scope": "No."}),
    );
    assert_eq!(
        (code.as_str(), &value["error"]),
        ("400", &json!("general")),
        "{value}"
    );
    refused(
        &world,
        &phone,
        "/api/works/nope",
        json!({"scope": "No."}),
        "404",
    );
    // A body that names `keeper` is one-use, whatever it names.
    for bad in [json!({"keeper": "switchyard"}), json!({"keeper": null})] {
        let (code, value) = write(&world, &phone, path, &bad);
        assert_eq!(
            (code.as_str(), &value["error"]),
            ("401", &json!("challenge_required")),
            "{bad}: {value}"
        );
    }
    let answer = request(world.addr, None, "POST", path, r#"{"scope": "No."}"#, None);
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(shown(&world, "kiln"), before);
    assert_eq!(payloads(&world), Vec::<Value>::new());
}

#[test]
fn with_signed_writes_a_keeper_change_needs_an_assertion_and_a_name_does_not() {
    let (world, phone) = enrolled_with("works-edit-signed", true);
    open_work(&world, "kiln", "Kiln");
    let path = "/api/works/kiln";
    let (code, value) = write(&world, &phone, path, &json!({"keeper": "switchyard"}));
    assert_eq!(
        (code.as_str(), &value["error"]),
        ("401", &json!("assertion_required")),
        "{value}"
    );
    ok(
        &world,
        &phone,
        path,
        json!({"name": "Ovens", "scope": "All."}),
    );
    assert_eq!(shown(&world, "kiln").2, None);
}

#[test]
fn a_keeper_leaves_a_channels_tickets_in_it_and_refuses_new_ones() {
    let (world, phone) = enrolled_with("works-edit-tickets", false);
    open_work(&world, "kiln", "Kiln");
    open_work(&world, "eval", "Eval");
    let file = |title: &str| crate::store::testing::ticket(&world.store, title, &[]).id;
    let (first, second, third) = (file("One"), file("Two"), file("Three"));
    world.store.set_ticket_work(first, "kiln").unwrap();
    world.store.set_ticket_work(second, "kiln").unwrap();
    let (code, value) = keeper_edit(&world, &phone, "kiln", json!({"keeper": "switchyard"}));
    assert_eq!(code, "200", "{value}");
    assert_eq!(
        value["text"],
        "2 tickets stay in this channel; new ones can't be added"
    );
    assert_eq!(value["staying"], 2);
    for ticket in [first, second] {
        assert_eq!(
            world.store.ticket_work(ticket).unwrap().unwrap().slug,
            "kiln"
        );
    }
    let error = world.store.set_ticket_work(third, "kiln").unwrap_err();
    assert!(error.to_string().contains("has a keeper"), "{error}");
    // Another keeper adds none, so it counts nothing.
    let (_, value) = keeper_edit(&world, &phone, "kiln", json!({"keeper": "surveyor"}));
    assert_eq!(value["text"], "Channel Kiln saved", "{value}");
    assert_eq!(value["staying"], 0);
    world.store.set_ticket_work(third, "eval").unwrap();
    let (_, value) = keeper_edit(&world, &phone, "eval", json!({"keeper": "surveyor"}));
    assert_eq!(
        value["text"],
        "1 ticket stays in this channel; new ones can't be added"
    );
    assert_eq!(value["staying"], 1);
}

#[test]
fn no_two_places_are_given_the_same_shown_name() {
    let (world, phone) = enrolled_with("works-edit-names", false);
    open_work(&world, "kiln", "Kiln");
    open_work(&world, "cold-store", "Cold store");
    open_work(&world, "attic", "Attic");
    world.store.set_hidden("attic", true, "owner").unwrap();
    let path = "/api/works/kiln";
    for (name, why) in [
        ("  cold   STORE ", "cold   STORE is already a channel"),
        ("attic", "attic is already a channel"),
        ("general", "general is already a place in Yard"),
        ("Inbox", "Inbox is already a place in Yard"),
    ] {
        for (path, body) in [
            (path, json!({"name": name})),
            ("/api/works", json!({"name": name, "scope": "New."})),
        ] {
            let (code, value) = write(&world, &phone, path, &body);
            assert_eq!(
                (code.as_str(), &value["error"]),
                ("409", &json!(why)),
                "{path} {body}: {value}"
            );
        }
        // `yard work open` calls the store.
        let opened = world.store.open_work(&NewWork {
            slug: "fresh".to_string(),
            name: name.to_string(),
            scope: "New.".to_string(),
            keeper: None,
            by: "surveyor".to_string(),
        });
        assert_eq!(opened.unwrap_err().to_string(), why);
    }
    assert_eq!(shown(&world, "kiln").0, "Kiln");
    // Its own name in another case is allowed.
    ok(&world, &phone, path, json!({"name": "KILN"}));
    // A renamed channel frees its old name and takes its new one.
    ok(&world, &phone, path, json!({"name": "Ovens"}));
    refused(
        &world,
        &phone,
        "/api/works",
        json!({"name": "ovens", "scope": "New."}),
        "409",
    );
    ok(
        &world,
        &phone,
        "/api/works/cold-store",
        json!({"name": "Kiln"}),
    );
    // The old slug is still taken, though nothing shows its name.
    ok(
        &world,
        &phone,
        "/api/works/cold-store",
        json!({"name": "Ice"}),
    );
    let (code, value) = write(
        &world,
        &phone,
        "/api/works",
        &json!({"name": "Kiln", "scope": "New."}),
    );
    assert_eq!(
        (code.as_str(), &value["error"]),
        ("409", &json!("slug kiln is taken: a channel has it")),
        "{value}"
    );
}

#[test]
fn a_shown_name_that_makes_no_slug_is_refused_as_taken() {
    let (world, phone) = enrolled_with("works-edit-no-slug", false);
    open_work(&world, "kiln", "Kiln");
    for name in ["123", "窯"] {
        ok(&world, &phone, "/api/works/kiln", json!({"name": name}));
        let body = json!({"name": name, "scope": "New."});
        let (code, value) = write(&world, &phone, "/api/works", &body);
        assert_eq!(
            (code.as_str(), &value["error"]),
            ("409", &json!(format!("{name} is already a channel"))),
            "{value}"
        );
        // `yard work open` with a bad slug of its own.
        let opened = world.store.open_work(&NewWork {
            slug: "1st".to_string(),
            name: name.to_string(),
            scope: "New.".to_string(),
            keeper: None,
            by: "surveyor".to_string(),
        });
        assert_eq!(
            opened.unwrap_err().to_string(),
            format!("{name} is already a channel")
        );
    }
    // A name nothing shows is still refused for its slug.
    let body = json!({"name": "456", "scope": "New."});
    refused(&world, &phone, "/api/works", body, "400");
}

#[test]
fn a_channel_that_cannot_be_read_is_a_server_error_and_not_a_404() {
    let (world, phone) = enrolled_with("works-edit-unreadable", false);
    open_work(&world, "kiln", "Kiln");
    crate::store::testing::execute(
        &world.store,
        "UPDATE works SET scope = CAST(x'ff' AS TEXT) WHERE slug = 'kiln'",
        [],
    );
    let body = json!({"scope": "Firing."});
    let (code, value) = write(&world, &phone, "/api/works/kiln", &body);
    assert_eq!(code, "500", "{value}");
}

#[test]
fn a_new_name_keeps_the_slug_threads_and_shelf_and_the_sidebar_gives_it() {
    let (world, phone) = enrolled_with("works-edit-keeps", false);
    open_work(&world, "kiln", "Kiln");
    let root = NewPost {
        sender: "owner".to_string(),
        addressee: Some("all".to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Fire it.".to_string(),
    };
    world
        .store
        .new_post_placed(&root, &[], Some("kiln"), None)
        .unwrap();
    ok(
        &world,
        &phone,
        "/api/works/kiln/shelf",
        json!({"url": "https://example.com/cones", "title": "Cone chart"}),
    );
    let threads = "/api/topics?work=kiln&state=any&order=started";
    let shelf = "/api/works/kiln/shelf";
    let before = (json_of(&world, threads), json_of(&world, shelf));
    ok(
        &world,
        &phone,
        "/api/works/kiln",
        json!({"name": "Ovens", "scope": "All ovens."}),
    );
    assert_eq!((json_of(&world, threads), json_of(&world, shelf)), before);
    // The sidebar and the channel's top both read `works` of the nav.
    let nav = json_of(&world, "/api/nav");
    let row = &nav["works"][0];
    assert_eq!(
        (&row["slug"], &row["name"], &row["scope"]),
        (&json!("kiln"), &json!("Ovens"), &json!("All ovens."))
    );
}
