//! A channel's whole unread count and Mark all read (console-api.md, A
//! channel and a role's page, New replies; t-937): `unread` on a channel's
//! and a role's page read, and `POST /api/seen?in=`.

use super::passkey::{enrolled_with, request};
use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, NewWork, PostKind};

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

/// A role's post to the owner: placed in `work`, or Direct when `None`.
fn post(world: &World, work: Option<&str>, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
            work,
            None,
        )
        .unwrap()
        .id
}

fn reply(world: &World, root: i64, body: &str) {
    world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: body.to_string(),
        })
        .unwrap();
}

fn seen(world: &World, session: Option<&str>, channel: &str, body: &str) -> (String, Value) {
    let path = format!("/api/seen?in={channel}");
    let answer = request(world.addr, session, "POST", &path, body, None);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

#[test]
fn a_channel_read_counts_every_unread_thread_and_mark_all_read_clears_them() {
    let (world, phone) = enrolled_with("seen-channel", false);
    open_work(&world, "eval");
    let roots: Vec<i64> = (0..45)
        .map(|n| post(&world, Some("eval"), &format!("Update {n}")))
        .collect();
    // 12 stay unread, the oldest of them on the older page.
    let unread: Vec<i64> = (0..36).step_by(3).map(|n| roots[n]).collect();
    for root in roots.iter().filter(|root| !unread.contains(root)) {
        world.store.mark_read(*root, *root).unwrap();
    }
    let path = "/api/topics?work=eval&order=started&state=any";
    let page = json_of(&world, path);
    assert_eq!(
        page["topics"].as_array().unwrap().len(),
        30,
        "the first page"
    );
    assert!(
        page["topics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|topic| topic["id"] != roots[0]),
        "the oldest unread is not on it"
    );
    assert_eq!(
        page["unread"],
        json!({"count": 12, "oldest": roots[0]}),
        "{}",
        page["unread"]
    );

    // A post arriving, and a thread being read, change the next read's count.
    reply(&world, roots[1], "More");
    assert_eq!(json_of(&world, path)["unread"]["count"], 13);
    world.store.mark_read(roots[0], roots[0]).unwrap();
    let after = json_of(&world, path)["unread"].clone();
    assert_eq!(after, json!({"count": 12, "oldest": roots[1]}), "{after}");

    // Mark all read: with no body, then repeated with an empty object.
    let answer = send_with_no_body(&world, &phone.session, "/api/seen?in=eval");
    assert_eq!(status(&answer), "200", "{answer}");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["marked"], 12, "{value}");
    assert_eq!(
        json_of(&world, path)["unread"],
        json!({"count": 0, "oldest": null})
    );
    let (code, value) = seen(&world, Some(&phone.session), "eval", "{}");
    assert_eq!(
        (code.as_str(), &value["marked"]),
        ("200", &json!(0)),
        "{value}"
    );
    // General's read carries the field too.
    assert_eq!(
        json_of(&world, "/api/topics?general=1")["unread"],
        json!({"count": 0, "oldest": null})
    );
}

/// `POST` with no body and no content type, as the app sends Mark all read.
fn send_with_no_body(world: &World, session: &str, path: &str) -> String {
    let text = format!(
        "POST {path} HTTP/1.1\r\nOrigin: {}\r\nCookie: yard_session={session}\r\n\
         Content-Length: 0\r\n\r\n",
        super::passkey::origin(world.addr),
    );
    send(world.addr, text.as_bytes())
}

#[test]
fn a_roles_page_carries_its_unread_and_marks_by_role() {
    let (world, phone) = enrolled_with("seen-role", false);
    let first = post(&world, None, "Direct one");
    post(&world, None, "Direct two");
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["unread"], json!({"count": 2, "oldest": first}));
    let (code, value) = seen(&world, Some(&phone.session), "role:flywheel", "");
    assert_eq!(
        (code.as_str(), &value["marked"]),
        ("200", &json!(2)),
        "{value}"
    );
    assert_eq!(
        json_of(&world, "/api/direct/flywheel")["unread"],
        json!({"count": 0, "oldest": null})
    );
    let (code, _) = seen(&world, Some(&phone.session), "role:nobody", "");
    assert_eq!(code, "404");
    let (code, _) = seen(&world, Some(&phone.session), "nope", "");
    assert_eq!(code, "404");
    let (code, _) = seen(&world, Some(&phone.session), "", "");
    assert_eq!(code, "400");
}

#[test]
fn mark_all_read_refuses_without_a_session_and_marks_nothing() {
    let (world, _phone) = enrolled_with("seen-session", false);
    open_work(&world, "eval");
    post(&world, Some("eval"), "An update");
    let (code, _) = seen(&world, None, "eval", "");
    assert_ne!(code, "200");
    assert_eq!(
        json_of(&world, "/api/topics?work=eval")["unread"]["count"],
        1,
        "nothing was marked"
    );
}
