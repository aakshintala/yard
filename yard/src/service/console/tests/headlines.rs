//! A long first line through the app's send path and reads: stored whole
//! and fitted on read, the owner's and a role's alike (console-api.md,
//! Headlines; D-996-1, t-1489).

use serde_json::json;

use super::passkey::enrolled_with;
use super::threads::{ok, post};
use super::tickets::json_of;
use crate::store::{PostKind, fit_headline};

#[test]
fn a_300_byte_first_line_is_stored_whole_and_fitted_for_the_owner_and_a_role() {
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

    // A role's post with the same first line is stored the same.
    let body = format!("{first}\nThe rest.");
    let made = world
        .store
        .new_post(&post("surveyor", "owner", PostKind::Post, None, &body))
        .unwrap();
    assert_eq!(made.body, body);
    let read = json_of(&world, &format!("/api/topics/{}", made.id));
    assert_eq!(read["posts"][0]["headline"], json!(fitted), "{read}");
}
