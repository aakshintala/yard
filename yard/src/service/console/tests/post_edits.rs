//! Edit and history routes, session gates and additive reader fields.

use super::passkey::{enrolled_with, request};
use super::threads::write;
use super::*;
use crate::store::{NewPost, PostKind};

fn post(world: &World, sender: &str, kind: PostKind) -> i64 {
    let reply_to = (kind == PostKind::Answer).then(|| post(world, "surveyor", PostKind::Question));
    world
        .store
        .insert_old_post(&NewPost {
            sender: sender.into(),
            addressee: Some("owner".into()),
            kind,
            ticket: None,
            reply_to,
            body: "original".into(),
        })
        .unwrap()
        .id
}

#[test]
fn edit_is_a_session_write_and_old_thread_readers_get_current_text() {
    for signed in [false, true] {
        let (world, phone) = enrolled_with("post-edits", signed);
        let id = post(&world, "owner", PostKind::Post);
        let path = format!("/api/posts/{id}/edit");
        let (status, value) = write(&world, &phone, &path, &json!({"at": 1, "text": "updated"}));
        assert_eq!(status, "200", "{value}");
        assert_eq!(
            value,
            json!({"ok": true, "post": id, "revision": 2, "edited": true, "text": "updated"})
        );
        let (status, conflict) = write(&world, &phone, &path, &json!({"at": 1, "text": "other"}));
        assert_eq!(status, "409", "{conflict}");
        assert_eq!(conflict["error"], "revision");
        assert_eq!(conflict["revision"], 2);
        assert_eq!(conflict["text"], "updated");
        let history = owner_get(&world, &format!("/api/posts/{id}/history"));
        assert_eq!(super::status(&history), "200", "{history}");
        let history: Value = serde_json::from_str(body(&history)).unwrap();
        assert_eq!(history[0]["revision"], 1);
        assert_eq!(history[0]["text"], "original");
        assert_eq!(history[0]["by"], "owner");
        assert_eq!(history[0]["at"], world.clock.now().0);
        let current = owner_get(&world, &format!("/api/topics/{id}"));
        assert_eq!(super::status(&current), "200", "{current}");
        let current: Value = serde_json::from_str(body(&current)).unwrap();
        assert_eq!(current["posts"][0]["text"], "updated");
        assert_eq!(current["posts"][0]["revision"], 2);
        assert_eq!(current["posts"][0]["edited"], true);
        assert!(current["posts"][0].get("history").is_none());
    }
}

#[test]
fn edit_and_history_routes_refuse_bad_requests_without_mutation() {
    let (world, phone) = enrolled_with("post-edit-refusals", false);
    let id = post(&world, "owner", PostKind::Post);
    let path = format!("/api/posts/{id}/edit");
    let anonymous = request(
        world.addr,
        None,
        "POST",
        &path,
        r#"{"at":1,"text":"x"}"#,
        None,
    );
    assert_eq!(status(&anonymous), "401");
    let anonymous = get(world.addr, &format!("/api/posts/{id}/history"));
    assert_eq!(status(&anonymous), "401");
    let oversized = format!(
        "POST {path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY + 1
    );
    assert_eq!(status(&send(world.addr, oversized.as_bytes())), "413");
    for (body, expected, error) in [
        (json!({"text": "updated"}), "400", None),
        (json!({"at": "1", "text": "updated"}), "400", None),
        (
            json!({"at": 1, "text": "original"}),
            "400",
            Some("no_change"),
        ),
        (json!({"at": 1, "text": "  "}), "400", None),
    ] {
        let (code, reply) = write(&world, &phone, &path, &body);
        assert_eq!(code, expected, "{reply}");
        if let Some(error) = error {
            assert_eq!(reply["error"], error);
        }
    }
    for (sender, kind, error) in [
        ("surveyor", PostKind::Post, "author"),
        ("owner", PostKind::Decision, "protected"),
        ("owner", PostKind::Answer, "protected"),
    ] {
        let id = post(&world, sender, kind);
        let (code, reply) = write(
            &world,
            &phone,
            &format!("/api/posts/{id}/edit"),
            &json!({"at": 1, "text": "updated"}),
        );
        assert_eq!(code, "403", "{reply}");
        assert_eq!(reply["error"], error);
    }
    assert_eq!(world.store.post(id).unwrap().revision, 1);
    assert!(world.store.post_history(id).unwrap().is_empty());
    let (code, _) = write(
        &world,
        &phone,
        "/api/posts/999999/edit",
        &json!({"at": 1, "text": "updated"}),
    );
    assert_eq!(code, "404");
    assert_eq!(
        status(&owner_get(&world, "/api/posts/999999/history")),
        "404"
    );
    let history = owner_get(&world, &format!("/api/posts/{id}/history"));
    assert_eq!(body(&history), "[]");
}
