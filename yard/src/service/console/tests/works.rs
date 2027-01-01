//! Editing a channel (console-api.md, "Channels"): `POST /api/works/{slug}`,
//! its two tiers, the event each change writes, and the rule that no two
//! places show the same name.

use super::passkey::{Authenticator, enrolled_with, request};
use super::threads::{ok, refused, write};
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

/// An older client's edit containing `keeper`.
fn keeper_edit(world: &World, phone: &Authenticator, slug: &str, body: Value) -> (String, Value) {
    let path = format!("/api/works/{slug}");
    write(world, phone, &path, &body)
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
fn new_roots_follow_answering_role_but_tags_and_moves_do_not() {
    let config = crate::config::testing::own_roles(&crate::config::testing::full("yard.db"))
        .replace(
            "[roles.flywheel]\nactivations = false",
            "[roles.flywheel]\nactivations = true",
        );
    let world = world_from(
        "works-routing",
        Duration::from_secs(5),
        None,
        Some(false),
        &config,
    );
    let (world, phone) = super::passkey::enrolled_in(world);
    ok(
        &world,
        &phone,
        "/api/works",
        json!({"name": "Kiln", "scope": "Firing.", "answers": "flywheel"}),
    );
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["triage"], "surveyor");
    assert_eq!(nav["roles"]["flywheel"]["takes_activations"], true);
    assert_eq!(nav["roles"]["switchyard"]["takes_activations"], false);
    let start = |body| {
        ok(&world, &phone, "/api/topics", body)["topic"]
            .as_i64()
            .unwrap()
    };
    let root = start(json!({"text": "New", "work": "kiln"}));
    assert_eq!(world.store.post(root).unwrap().addressee, "flywheel");
    assert!(
        world
            .store
            .post_activations(&world.store.post(root).unwrap())
            .unwrap()
            .contains(&crate::store::PostActivation::Starts("flywheel".into()))
    );
    assert!(
        world
            .store
            .untriaged()
            .unwrap()
            .iter()
            .all(|row| row.topic != root)
    );
    assert!(
        world
            .store
            .subscribers(root)
            .unwrap()
            .contains(&"flywheel".to_string())
    );
    assert!(!world.store.is_triage_note(root).unwrap());
    let tagged = start(json!({"text": "Tagged", "work": "kiln", "tags": ["switchyard"]}));
    assert_eq!(world.store.post(tagged).unwrap().addressee, "switchyard");
    assert!(
        !world
            .store
            .subscribers(tagged)
            .unwrap()
            .contains(&"flywheel".to_string())
    );
    let general = start(json!({"text": "General"}));
    assert!(world.store.is_triage_note(general).unwrap());
    ok(
        &world,
        &phone,
        &format!("/api/topics/{general}/place"),
        json!({"work": "kiln"}),
    );
    assert_eq!(world.store.post(general).unwrap().addressee, "surveyor");
    assert!(
        !world
            .store
            .subscribers(general)
            .unwrap()
            .contains(&"flywheel".to_string())
    );
    ok(
        &world,
        &phone,
        "/api/works/kiln",
        json!({"answers": "switchyard"}),
    );
    let inactive = start(json!({"text": "Inactive", "work": "kiln"}));
    assert!(world.store.is_triage_note(inactive).unwrap());
    ok(&world, &phone, "/api/works/kiln", json!({"answers": null}));
    let unset = start(json!({"text": "Unset", "work": "kiln"}));
    assert!(world.store.is_triage_note(unset).unwrap());

    // The database survives a configuration reload that removes the role.
    ok(
        &world,
        &phone,
        "/api/works/kiln",
        json!({"answers": "flywheel"}),
    );
    let mut routing = world.config.park_routing();
    routing.roles.retain(|role| role != "flywheel");
    let removed = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(routing);
    let (reply, _) = super::super::writes::run(
        &removed,
        &["surveyor", "switchyard"],
        "surveyor",
        &super::super::writes::Target::Open,
        br#"{"text":"Removed", "work":"kiln"}"#,
        super::super::writes::By {
            label: "owner",
            signed: false,
            signed_writes: false,
        },
    )
    .unwrap();
    let removed_root = reply["topic"].as_i64().unwrap();
    assert!(removed.is_triage_note(removed_root).unwrap());
    assert_eq!(
        removed.work("kiln").unwrap().answers.as_deref(),
        Some("flywheel")
    );
}

#[test]
fn opening_with_an_answering_role_is_atomic_and_validated() {
    let (world, phone) = enrolled_with("works-answers-open", false);
    refused(
        &world,
        &phone,
        "/api/works",
        json!({"name": "Kiln", "scope": "Firing.", "answers": "unknown"}),
        "400",
    );
    assert!(world.store.find_work("kiln").unwrap().is_none());
    ok(
        &world,
        &phone,
        "/api/works",
        json!({"name": "Kiln", "scope": "Firing.", "answers": "flywheel"}),
    );
    assert_eq!(
        json_of(&world, "/api/nav")["works"][0]["answers"],
        "flywheel"
    );
    assert_eq!(
        payloads(&world),
        [json!({"by": "owner", "answers": {"old": null, "new": "flywheel"}})]
    );
}

#[test]
fn name_and_scope_edits_write_events_but_legacy_keeper_does_not() {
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
    assert_eq!(value["staying"], 0);
    assert!(payloads(&world).len() == 2);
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
            json!({
                "by": "owner",
                "name": {"old": "The kiln", "new": "Ovens"},
                "scope": {"old": "Firing.", "new": "All ovens."},
            }),
        ]
    );
    // What changes nothing writes no event, and no edit posts anything.
    ok(&world, &phone, path, json!({"name": "Ovens"}));
    ok(&world, &phone, path, json!({}));
    assert_eq!(payloads(&world).len(), 3);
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
    // Older clients may send any keeper value without changing the channel.
    for body in [json!({"keeper": "switchyard"}), json!({"keeper": null})] {
        let (code, value) = write(&world, &phone, path, &body);
        assert_eq!(code, "200", "{body}: {value}");
        assert_eq!(value["staying"], 0);
    }
    let answer = request(world.addr, None, "POST", path, r#"{"scope": "No."}"#, None);
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(shown(&world, "kiln"), before);
    assert_eq!(payloads(&world), Vec::<Value>::new());
}

#[test]
fn signed_writes_accept_legacy_keeper_and_name_in_a_session() {
    let (world, phone) = enrolled_with("works-edit-signed", true);
    open_work(&world, "kiln", "Kiln");
    let path = "/api/works/kiln";
    let (code, value) = write(&world, &phone, path, &json!({"keeper": "switchyard"}));
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["staying"], 0);
    ok(
        &world,
        &phone,
        path,
        json!({"name": "Ovens", "scope": "All."}),
    );
    assert_eq!(shown(&world, "kiln").2, None);
}

#[test]
fn legacy_keeper_edits_preserve_tickets_and_allow_new_ones() {
    let (world, phone) = enrolled_with("works-edit-tickets", false);
    open_work(&world, "kiln", "Kiln");
    open_work(&world, "eval", "Eval");
    let file = |title: &str| crate::store::testing::ticket(&world.store, title, &[]).id;
    let (first, second, third) = (file("One"), file("Two"), file("Three"));
    let (code, value) = keeper_edit(&world, &phone, "kiln", json!({"keeper": "switchyard"}));
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["staying"], 0);
    for ticket in [first, second, third] {
        assert!(world.store.ticket(ticket).is_ok());
    }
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
        json!({"answers": "flywheel"}),
    );
    ok(
        &world,
        &phone,
        "/api/works/kiln",
        json!({"name": "Ovens", "scope": "All ovens.", "keeper": "old-client"}),
    );
    assert_eq!((json_of(&world, threads), json_of(&world, shelf)), before);
    // The sidebar and the channel's top both read `works` of the nav.
    let nav = json_of(&world, "/api/nav");
    let row = &nav["works"][0];
    assert_eq!(
        (&row["slug"], &row["name"], &row["scope"]),
        (&json!("kiln"), &json!("Ovens"), &json!("All ovens."))
    );
    assert_eq!(row["answers"], "flywheel");
    assert_eq!(row["keeper"], Value::Null);
    ok(&world, &phone, "/api/works/kiln", json!({"answers": null}));
    assert_eq!(
        json_of(&world, "/api/nav")["works"][0]["answers"],
        Value::Null
    );
}
