//! Hidden channels (console-api.md, Amendment 2026-12-06 (10), ticket 39):
//! `POST /api/works/{slug}/hidden` and what `GET /api/nav` and
//! `GET /api/needs-you` give for a hidden channel.

use super::passkey::{Authenticator, enrolled_with, request};
use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, NewWork, PostKind};

fn hidden(world: &World, phone: &Authenticator, slug: &str, body: &str) -> (String, Value) {
    let path = format!("/api/works/{slug}/hidden");
    let answer = request(world.addr, Some(&phone.session), "POST", &path, body, None);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

fn open_work(world: &World, slug: &str) {
    world
        .store
        .open_work(&NewWork {
            slug: slug.to_string(),
            name: slug.to_string(),
            scope: format!("All of {slug}."),
            keeper: None,
            by: "surveyor".to_string(),
        })
        .unwrap();
}

/// A role's post in `work`: a question to the owner, or a note.
fn placed(world: &World, work: &str, kind: PostKind, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("owner".to_string()),
                kind,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
            Some(work),
            None,
        )
        .unwrap()
        .id
}

fn row<'a>(nav: &'a Value, slug: &str) -> &'a Value {
    nav["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["slug"] == slug)
        .unwrap()
}

#[test]
fn the_hidden_write_stores_the_flag_and_refuses_general_and_an_unknown_work() {
    let (world, phone) = enrolled_with("hidden-write", false);
    open_work(&world, "eval");
    let (code, value) = hidden(&world, &phone, "eval", r#"{"hidden": true}"#);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["hidden"], true);
    assert!(
        world.store.work("eval").unwrap().hidden,
        "stored on the work"
    );
    let (code, value) = hidden(&world, &phone, "eval", r#"{"hidden": false}"#);
    assert_eq!(code, "200", "{value}");
    assert!(!world.store.work("eval").unwrap().hidden);
    let (code, value) = hidden(&world, &phone, "general", r#"{"hidden": true}"#);
    assert_eq!(
        (code.as_str(), &value["error"]),
        ("400", &json!("general")),
        "{value}"
    );
    let (code, _) = hidden(&world, &phone, "nope", r#"{"hidden": true}"#);
    assert_eq!(code, "404");
    let (code, _) = hidden(&world, &phone, "eval", r#"{"hidden": "yes"}"#);
    assert_eq!(code, "400");
    assert!(
        !world.store.work("eval").unwrap().hidden,
        "a refusal writes nothing"
    );
    // With no session nothing is written.
    let answer = request(
        world.addr,
        None,
        "POST",
        "/api/works/eval/hidden",
        r#"{"hidden": true}"#,
        None,
    );
    assert_ne!(status(&answer), "200");
    assert!(!world.store.work("eval").unwrap().hidden);
}

#[test]
fn a_hidden_channel_adds_to_no_unread_count_and_what_the_owner_owes_is_still_in_needs_you() {
    let (world, _phone) = enrolled_with("hidden-counts", false);
    open_work(&world, "eval");
    placed(&world, "eval", PostKind::Post, "An update");
    let asked = placed(&world, "eval", PostKind::Question, "Ship it?");
    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        (&row(&nav, "eval")["hidden"], &row(&nav, "eval")["unread"]),
        (&json!(false), &json!(2))
    );
    world.store.set_hidden("eval", true, "owner").unwrap();
    let nav = json_of(&world, "/api/nav");
    let eval = row(&nav, "eval");
    assert_eq!(
        (&eval["hidden"], &eval["unread"]),
        (&json!(true), &json!(0)),
        "{eval}"
    );
    assert_eq!(
        eval["needs_you"], 1,
        "the owed thread is still counted for the channel"
    );
    assert_eq!(nav["needs_you"], 1, "and in Needs you");
    let needs = json_of(&world, "/api/needs-you");
    assert!(
        needs["topics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|topic| topic["id"] == asked),
        "{needs}"
    );
    // A new post in it does not show it again.
    placed(&world, "eval", PostKind::Post, "Another update");
    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        (&row(&nav, "eval")["hidden"], &row(&nav, "eval")["unread"]),
        (&json!(true), &json!(0))
    );
    // Its threads read as before.
    let list = json_of(&world, "/api/topics?work=eval&state=any&order=started");
    assert_eq!(list["topics"].as_array().unwrap().len(), 3);
}

#[test]
fn a_finished_piece_of_work_is_hidden_only_when_the_owner_hides_it() {
    let (world, _phone) = enrolled_with("hidden-finished", false);
    open_work(&world, "eval");
    world
        .clock
        .advance(std::time::Duration::from_secs(8 * 24 * 3600));
    assert_eq!(
        row(&json_of(&world, "/api/nav"), "eval")["hidden"],
        false,
        "finished alone hides nothing"
    );
    world.store.set_hidden("eval", true, "owner").unwrap();
    let nav = json_of(&world, "/api/nav");
    let eval = row(&nav, "eval");
    assert_eq!(
        (&eval["hidden"], &eval["unread"]),
        (&json!(true), &json!(0))
    );
}

#[test]
fn general_is_refused_by_the_write_and_no_work_can_have_that_slug() {
    let (world, phone) = enrolled_with("hidden-general", false);
    // The slug is reserved (D-937-2): opening it is refused, so the write
    // refusal is General's alone.
    let opened = world.store.open_work(&NewWork {
        slug: "general".to_string(),
        name: "general".to_string(),
        scope: "All of general.".to_string(),
        keeper: None,
        by: "surveyor".to_string(),
    });
    assert!(opened.unwrap_err().to_string().contains("General's name"));
    let (code, value) = hidden(&world, &phone, "general", r#"{"hidden":true}"#);
    assert_eq!((code.as_str(), &value["error"]), ("400", &json!("general")));
    assert!(world.store.work("general").is_err());
}

#[test]
fn general_is_refused_by_the_write_even_when_a_store_holds_a_work_with_that_slug() {
    let (world, phone) = enrolled_with("hidden-general-row", false);
    // The reservation keeps new ones out; a row that is there anyway (the
    // known edge, D-937-2) is not hidden by hiding General.
    rusqlite::Connection::open(&world.config.database)
        .unwrap()
        .execute(
            "INSERT INTO works (slug, name, kind, scope, opened_by, keeper, at, last_at)
             VALUES ('general', 'The general', 'work', 'Scope', 'flywheel', NULL, 0, 0)",
            [],
        )
        .unwrap();
    let (code, value) = hidden(&world, &phone, "general", r#"{"hidden":true}"#);
    assert_eq!((code.as_str(), &value["error"]), ("400", &json!("general")));
    assert!(!world.store.work("general").unwrap().hidden);
}
