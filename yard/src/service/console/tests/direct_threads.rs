//! Direct once each message is a thread of its own, through a socket: a new
//! message, and a conversation the migration moved, as an installed app
//! reads and writes both (console-api.md, Direct; t-1974).

use serde_json::{Value, json};

use super::World;
use super::passkey::{Authenticator, enrolled_with};
use super::seen::open_work;
use super::threads::{ok, post, refused};
use super::tickets::json_of;
use crate::store::{NewPost, PostKind, legacy_standing_topic};

/// The old conversation's root, and each subject's message by the owner with
/// the role's answer.
struct Subjects {
    standing: i64,
    first: i64,
    first_answer: i64,
    second: i64,
    second_answer: i64,
}

/// Two subjects of one old conversation, each its own thread after the move.
fn moved(name: &str) -> (World, Authenticator, Subjects) {
    let (world, phone) = enrolled_with(name, false);
    let standing = legacy_standing_topic(&world.store, "flywheel");
    let say = |sender: &str, reply_to: i64| {
        world
            .store
            .new_post(&NewPost {
                sender: sender.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(reply_to),
                body: "A historical message.".to_string(),
            })
            .unwrap()
            .id
    };
    let first = say("owner", standing);
    let first_answer = say("flywheel", first);
    let second = say("owner", standing);
    let second_answer = say("flywheel", second);
    let subjects = Subjects {
        standing,
        first,
        first_answer,
        second,
        second_answer,
    };
    world.store.move_direct_threads().unwrap();
    (world, phone, subjects)
}

fn direct(world: &World) -> Value {
    json_of(world, "/api/direct/flywheel")
}

fn ids(list: &Value) -> Vec<i64> {
    let rows = list["topics"].as_array().unwrap();
    rows.iter().map(|row| row["id"].as_i64().unwrap()).collect()
}

fn write(world: &World, phone: &Authenticator, id: i64, action: &str, body: Value) -> Value {
    ok(world, phone, &format!("/api/topics/{id}/{action}"), body)
}

#[test]
fn a_moved_conversation_lists_its_messages_as_threads_and_not_its_old_root() {
    let (world, _phone, s) = moved("direct-moved-list");
    let page = direct(&world);
    assert_eq!(page["standing"], Value::Null, "{page}");
    assert_eq!(page["threads"], json!([]), "{page}");
    assert_eq!(page["marked"], json!([]), "{page}");
    assert_eq!(ids(&page), [s.first, s.second], "{page}");
    assert_eq!(page["unread"], json!({"count": 2, "oldest": s.first}));
    for row in page["topics"].as_array().unwrap() {
        assert_eq!(row["direct_role"], "flywheel", "{row}");
        assert_eq!(row["place"], "flywheel", "{row}");
    }
    let inbox = json_of(&world, "/api/inbox");
    let listed = inbox["unread"].as_array().unwrap();
    assert!(listed.iter().all(|row| row["id"] != json!(s.standing)));
    assert_eq!(listed.len(), 2, "{inbox}");
    let read = json_of(&world, &format!("/api/topics/{}", s.first));
    assert_eq!(read["direct_in"], Value::Null, "{read}");
    let posts = read["posts"].as_array().unwrap();
    assert!(posts.iter().all(|post| post["thread"] == Value::Null));
    // An installed app takes a thread with a role and no split for the old
    // conversation, and hides its actions.
    assert_eq!(read["direct_role"], "flywheel", "{read}");
    assert_eq!(read["direct_split"], true, "{read}");
    assert_eq!(read["posts"].as_array().unwrap().len(), 2, "{read}");
}

#[test]
fn a_moved_thread_is_read_marked_unread_and_answered_apart_from_the_others() {
    let (world, phone, s) = moved("direct-moved-writes");
    let count = || direct(&world)["unread"]["count"].clone();
    write(
        &world,
        &phone,
        s.first,
        "seen",
        json!({"post": s.first_answer}),
    );
    assert_eq!(
        direct(&world)["unread"],
        json!({"count": 1, "oldest": s.second})
    );
    write(&world, &phone, s.first, "unread", json!({}));
    assert_eq!(count(), 2);
    write(
        &world,
        &phone,
        s.second,
        "reply",
        json!({"text": "More on it.", "reply_to": s.second_answer}),
    );
    assert_eq!(world.store.topic(s.second).unwrap().replies.len(), 2);
    assert_eq!(world.store.topic(s.first).unwrap().replies.len(), 1);
}

#[test]
fn a_direct_thread_is_renamed_summarised_and_followed_as_a_channel_thread_is() {
    let (world, phone, s) = moved("direct-moved-menu");
    write(&world, &phone, s.first, "title", json!({"title": "Fuel"}));
    assert_eq!(world.store.topic(s.first).unwrap().title(), "Fuel");
    assert_ne!(world.store.topic(s.second).unwrap().title(), "Fuel");
    write(&world, &phone, s.first, "summary", json!({}));
    assert_eq!(world.store.live_summary_jobs().unwrap().len(), 1);
    write(&world, &phone, s.first, "unsubscribe", json!({}));
    assert!(!world.store.is_subscribed(s.first, "owner").unwrap());
    assert!(world.store.is_subscribed(s.second, "owner").unwrap());
    write(&world, &phone, s.first, "subscribe", json!({}));
    assert!(world.store.is_subscribed(s.first, "owner").unwrap());
    // Placing one in a channel takes it out of Direct; its posts stay.
    open_work(&world, "fuel");
    write(&world, &phone, s.first, "place", json!({"work": "fuel"}));
    assert_eq!(ids(&direct(&world)), [s.second]);
    let placed = world.store.topic(s.first).unwrap();
    assert!(placed.replies.iter().any(|post| post.id == s.first_answer));
}

/// An app that read the conversation before the update still names its root.
#[test]
fn a_write_to_the_old_root_marks_nothing_and_opens_or_answers_a_thread() {
    let (world, phone, s) = moved("direct-moved-stale");
    let before = direct(&world)["unread"].clone();
    for seen in [s.standing, s.second_answer] {
        write(&world, &phone, s.standing, "seen", json!({"post": seen}));
    }
    assert_eq!(direct(&world)["unread"], before);
    refused(
        &world,
        &phone,
        &format!("/api/topics/{}/unread", s.standing),
        json!({}),
        "409",
    );
    write(
        &world,
        &phone,
        s.standing,
        "reply",
        json!({"text": "A third subject."}),
    );
    let page = direct(&world);
    let roots = ids(&page);
    assert_eq!(roots.len(), 3, "{page}");
    let third = world.store.topic(roots[2]).unwrap();
    assert_eq!(third.root.body, "A third subject.");
    assert_eq!(third.root.addressee, "flywheel");
    // A quoted post says which thread the reply belongs to.
    write(
        &world,
        &phone,
        s.standing,
        "reply",
        json!({"text": "On this one.", "reply_to": s.first_answer}),
    );
    assert_eq!(world.store.topic(s.first).unwrap().replies.len(), 2);
    assert_eq!(ids(&direct(&world)).len(), 3);
}

#[test]
fn a_quoted_post_outside_the_moved_conversation_is_refused() {
    let (world, phone, s) = moved("direct-moved-quote");
    let other = world
        .store
        .new_post(&post(
            "owner",
            "surveyor",
            PostKind::Post,
            None,
            "Elsewhere",
        ))
        .unwrap();
    refused(
        &world,
        &phone,
        &format!("/api/topics/{}/reply", s.standing),
        json!({"text": "Wrong place.", "reply_to": other.id}),
        "400",
    );
    assert!(world.store.topic(other.id).unwrap().replies.is_empty());
}

#[test]
fn a_new_direct_thread_stays_direct_with_a_third_role_tagged_in() {
    let (world, phone) = enrolled_with("direct-new-tagged", false);
    ok(
        &world,
        &phone,
        "/api/topics",
        json!({"to": "flywheel", "text": "A subject."}),
    );
    let page = direct(&world);
    assert_eq!(page["standing"], Value::Null, "{page}");
    let root = ids(&page)[0];
    world
        .store
        .new_post_placed(
            &NewPost {
                addressee: None,
                ..post("flywheel", "all", PostKind::Post, Some(root), "Look.")
            },
            &["surveyor".to_string()],
            None,
            None,
        )
        .unwrap();
    assert_eq!(world.store.topic(root).unwrap().subscribers.len(), 3);
    assert_eq!(ids(&direct(&world)), [root]);
    let read = json_of(&world, &format!("/api/topics/{root}"));
    assert_eq!(read["place"], "flywheel", "{read}");
    assert_eq!(direct(&world)["unread"]["count"], 1);
}

/// A reply names a post of its own thread: one in another thread is refused,
/// and nothing is written.
#[test]
fn a_reply_quoting_a_post_in_another_thread_is_refused() {
    let (world, phone, s) = moved("direct-moved-scope");
    for reply_to in [s.second_answer, s.second] {
        refused(
            &world,
            &phone,
            &format!("/api/topics/{}/reply", s.first),
            json!({"text": "Wrong thread.", "reply_to": reply_to}),
            "400",
        );
    }
    assert_eq!(world.store.topic(s.first).unwrap().replies.len(), 1);
    for reply_to in [s.first_answer, s.first] {
        write(
            &world,
            &phone,
            s.first,
            "reply",
            json!({"text": "In its own thread.", "reply_to": reply_to}),
        );
    }
    assert_eq!(world.store.topic(s.first).unwrap().replies.len(), 3);
}

/// Whether `id` is in a list read's `topics`.
fn listed(list: &Value, id: i64) -> bool {
    ids(list).contains(&id)
}

#[test]
fn a_direct_thread_with_three_subscribers_stays_direct_until_channelled() {
    let (world, _) = enrolled_with("direct-three-channelled", false);
    let message = world
        .store
        .new_post(&post(
            "owner",
            "flywheel",
            PostKind::Post,
            None,
            "A subject",
        ))
        .unwrap()
        .id;
    world.clock.advance(std::time::Duration::from_secs(1));
    let reply = world
        .store
        .new_post(&NewPost {
            addressee: None,
            ..post(
                "switchyard",
                "all",
                PostKind::Post,
                Some(message),
                "A reply",
            )
        })
        .unwrap();
    assert_eq!(world.store.topic(message).unwrap().subscribers.len(), 3);
    // `in:<role>` finds the thread only while it has no channel.
    let searched = |place: &str| {
        let answer = json_of(&world, &format!("/api/search?q=subject&in={place}"));
        let results = answer["results"].as_array().unwrap();
        results
            .iter()
            .map(|result| result["id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    let general = || json_of(&world, "/api/topics?general=1&state=any");
    assert_eq!(searched("role:flywheel"), [message]);
    let read = json_of(&world, &format!("/api/topics/{message}"));
    assert_eq!(read["place"], "flywheel", "{read}");
    assert_eq!(read["direct_role"], "flywheel", "{read}");
    assert_eq!(read["direct_split"], true, "{read}");
    assert!(listed(&direct(&world), message));
    assert!(!listed(&general(), message));
    let nav = json_of(&world, "/api/nav");
    let role = nav["direct"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["role"] == "flywheel")
        .unwrap();
    assert!(role["unread"].as_u64().unwrap() >= 1, "{nav}");
    assert_eq!(role["last_at"], reply.at.0, "{nav}");
    assert_eq!(nav["general"]["last_at"], Value::Null, "{nav}");
    assert_eq!(nav["general"]["unread"], 0, "{nav}");
    open_work(&world, "work");
    world
        .store
        .place_topic(message, Some("work"), "owner")
        .unwrap();
    let read = json_of(&world, &format!("/api/topics/{message}"));
    assert_eq!(read["place"], "#work", "{read}");
    assert!(searched("role:flywheel").is_empty());
    assert_eq!(searched("work"), [message]);
    assert!(!listed(&direct(&world), message));
    assert!(!listed(&general(), message));
}
