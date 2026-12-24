//! `GET /api/inbox` over HTTP (console-api.md, Read endpoints, `GET /api/inbox`).

use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, PostKind};

fn post(world: &World, sender: &str, to: &str, kind: PostKind) -> i64 {
    world
        .store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind,
            ticket: None,
            reply_to: None,
            body: format!("From {sender}.\nMore."),
        })
        .unwrap()
        .id
}

#[test]
fn the_inbox_route_answers_needs_and_unread() {
    let world = world("inbox-route", Duration::from_secs(2));
    let asked = post(&world, "flywheel", "owner", PostKind::Question);
    let note = post(&world, "flywheel", "owner", PostKind::Post);
    let page = json_of(&world, "/api/inbox");
    let ids = |list: &str| -> Vec<i64> {
        page[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_i64().unwrap())
            .collect()
    };
    assert_eq!(ids("needs"), vec![asked]);
    assert_eq!(ids("unread"), vec![note]);
}

#[test]
fn an_inbox_read_with_no_credential_is_401_sign_in() {
    let world = world("inbox-no-reader", Duration::from_secs(2));
    post(&world, "flywheel", "owner", PostKind::Question);
    let answer = get(world.addr, "/api/inbox");
    assert_eq!(status(&answer), "401", "{answer}");
    assert!(answer.contains("sign_in"), "{answer}");
}
