//! A role's standing topic in Direct (roles.md section 10; ticket R17),
//! through a socket.

use serde_json::{Value, json};

use super::passkey::enrolled_with;
use super::threads::{ok, post};
use super::tickets::json_of;
use crate::store::{NewPost, PostKind};

#[test]
fn direct_names_no_standing_topic_yet() {
    let (world, _phone) = enrolled_with("threads-standing", false);
    assert_eq!(
        json_of(&world, "/api/direct/surveyor")["standing"],
        Value::Null
    );
}

#[test]
fn direct_names_the_standing_topic_and_the_composer_replies_in_it_even_when_a_role_is_tagged_in() {
    let (world, phone) = enrolled_with("threads-standing-open", false);
    let roles = world.config.role_names();
    world.store.open_standing_topics(&roles).unwrap();
    let standing = world.store.standing_topic("flywheel").unwrap().unwrap();
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["standing"], json!(standing));
    let listed = |direct: &Value| -> Vec<i64> {
        direct["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect()
    };
    assert!(listed(&direct).contains(&standing));
    // A newer split topic exists, and the composer still writes in the standing one.
    let newer = world
        .store
        .new_post(&post("flywheel", "owner", PostKind::Post, None, "A matter"))
        .unwrap()
        .id;
    assert_ne!(newer, standing);
    let sent = ok(
        &world,
        &phone,
        &format!("/api/topics/{standing}/reply"),
        json!({"text": "Hello again."}),
    );
    assert_eq!(
        world.store.topic(standing).unwrap().replies.len(),
        1,
        "{sent}"
    );
    // The role tags another role in: the topic has three subscribers, and stays in Direct.
    world
        .store
        .new_post_placed(
            &NewPost {
                addressee: None,
                ..post("flywheel", "all", PostKind::Post, Some(standing), "Look.")
            },
            &["surveyor".to_string()],
            None,
            None,
        )
        .unwrap();
    assert_eq!(world.store.topic(standing).unwrap().subscribers.len(), 3);
    let direct = json_of(&world, "/api/direct/flywheel");
    assert!(listed(&direct).contains(&standing), "{direct}");
    // The composer's next reply, with no tag, still reaches the role.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{standing}/reply"),
        json!({"text": "And now?"}),
    );
    assert!(world.store.topic(standing).unwrap().unread_by("flywheel"));
}

/// A Direct conversation threads as a channel does (D-998-1): a reply to a
/// message starts its thread, the Direct read gives the thread's counts, the
/// message's id reads the thread, and seeing it leaves the conversation's mark.
#[test]
fn a_reply_to_a_direct_message_starts_its_thread_and_reads_apart() {
    let (world, phone) = enrolled_with("threads-standing-dm", false);
    world
        .store
        .open_standing_topics(&world.config.role_names())
        .unwrap();
    let standing = world.store.standing_topic("flywheel").unwrap().unwrap();
    let say = |sender: &str, reply_to: i64, text: &str| {
        world
            .store
            .new_post(&NewPost {
                addressee: None,
                reply_to: Some(reply_to),
                ..post(sender, "all", PostKind::Post, Some(standing), text)
            })
            .unwrap()
            .id
    };
    let message = say("owner", standing, "Two things.");
    let answer = say("flywheel", message, "On the first.");
    // The owner replies through the message's fold: `reply_to` defaults to it.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{message}/reply"),
        json!({"text": "Thanks."}),
    );
    let later = say("flywheel", standing, "Something new.");
    let direct = json_of(&world, "/api/direct/flywheel");
    let threads = direct["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1, "{direct}");
    assert_eq!(threads[0]["root"], message);
    assert_eq!(threads[0]["replies"], 2);
    assert_eq!(threads[0]["repliers"], json!(["flywheel"]));
    assert_eq!(threads[0]["unread"], 1);
    // The conversation names each post's thread; top-level messages have none.
    let conversation = json_of(&world, &format!("/api/topics/{standing}"));
    let thread_of: Vec<(i64, Value)> = conversation["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_i64().unwrap(), p["thread"].clone()))
        .collect();
    assert!(thread_of.contains(&(message, Value::Null)), "{thread_of:?}");
    assert!(
        thread_of.contains(&(answer, json!(message))),
        "{thread_of:?}"
    );
    assert!(thread_of.contains(&(later, Value::Null)), "{thread_of:?}");
    // The message's id reads its thread, in the standing topic.
    let thread = json_of(&world, &format!("/api/topics/{message}"));
    let ids: Vec<i64> = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 3, "{thread}");
    assert_eq!(ids[..2], [message, answer]);
    assert_eq!(thread["direct_in"], standing);
    // Seeing the conversation's newest message leaves the thread unread;
    // seeing the thread reads it.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{standing}/seen"),
        json!({"post": later}),
    );
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["threads"][0]["unread"], 1, "{direct}");
    ok(
        &world,
        &phone,
        &format!("/api/topics/{message}/seen"),
        json!({"post": answer}),
    );
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["threads"][0]["unread"], 0, "{direct}");
}
