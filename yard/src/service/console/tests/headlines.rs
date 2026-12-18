//! The owner's long first line through the app's send path: stored whole
//! and fitted on read, where a role's is refused (console-api.md,
//! Headlines; D-996-1).

use serde_json::json;

use super::passkey::enrolled_with;
use super::threads::{ok, post};
use super::tickets::json_of;
use crate::store::{PostKind, StoreError, fit_headline};

#[test]
fn an_owners_300_byte_first_line_is_stored_and_a_roles_is_refused() {
    let (world, phone) = enrolled_with("headlines-owner-long", false);
    let first = "x".repeat(300);
    let text = format!("\n{first}\nThe rest.");
    let topic = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": text, "to": "surveyor"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let root = world.store.topic(topic).unwrap().root;
    assert_eq!(root.sender, "owner");
    // The leading blank line is dropped; the rest is stored as written.
    assert_eq!(root.body, format!("{first}\nThe rest."));
    let fitted = fit_headline(&first);
    assert!(fitted.len() <= 140, "{}", fitted.len());
    assert_eq!(root.headline(), fitted);
    // Every reader shows the fitted headline.
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    assert_eq!(read["posts"][0]["headline"], json!(fitted), "{read}");
    let listed = json_of(&world, "/api/topics");
    let summary = listed["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(topic))
        .unwrap_or_else(|| panic!("{listed}"))
        .clone();
    assert_eq!(summary["title"], json!(fitted), "{summary}");
    assert_eq!(summary["headline"], json!(fitted), "{summary}");

    // A role's post with the same first line is refused, writing nothing.
    let before = world.store.posts_since(crate::types::Timestamp(0)).unwrap();
    let refused = world.store.new_post(&post(
        "surveyor",
        "owner",
        PostKind::Post,
        None,
        &format!("{first}\nThe rest."),
    ));
    match refused {
        Err(StoreError::Board(why)) => assert!(why.contains("140 bytes"), "{why}"),
        other => panic!("expected the headline refusal, got {other:?}"),
    }
    assert_eq!(
        world.store.posts_since(crate::types::Timestamp(0)).unwrap(),
        before
    );
}
