//! A role's standing topic in Direct (roles.md section 10; ticket R17),
//! through a socket.

use serde_json::{Value, json};

use super::passkey::enrolled_with;
use super::threads::{ok, post, refused};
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
    // The thread names its role, and a reply sent to it is stored to it
    // (t-1147), as the message and the reply with no `to` above are.
    assert_eq!(thread["direct_role"], "flywheel");
    assert_eq!(
        json_of(&world, &format!("/api/topics/{standing}"))["direct_role"],
        "flywheel"
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{message}/reply"),
        json!({"text": "And another.", "to": "flywheel"}),
    );
    let owners: Vec<String> = world
        .store
        .topic(standing)
        .unwrap()
        .replies
        .iter()
        .filter(|p| p.sender == "owner")
        .map(|p| p.addressee.clone())
        .collect();
    assert_eq!(owners, ["flywheel"; 3], "{owners:?}");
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

/// A role's Direct conversation with two subjects: the standing topic, each
/// subject's message by the owner, and a reply to each by the role.
struct Subjects {
    standing: i64,
    first: i64,
    first_answer: i64,
    second: i64,
    second_answer: i64,
}

fn two_subjects(world: &super::World) -> Subjects {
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
    let first = say("owner", standing, "The first subject.");
    let first_answer = say("flywheel", first, "On the first.");
    let second = say("owner", standing, "The second subject.");
    let second_answer = say("flywheel", second, "On the second.");
    Subjects {
        standing,
        first,
        first_answer,
        second,
        second_answer,
    }
}

/// A thread inside a conversation keeps what the conversation holds for its
/// posts: the quote a reply makes, the pick-ups on the owner's reply, the
/// role's `has_it`, and no summary that belongs to another subject.
#[test]
fn a_direct_thread_keeps_its_quotes_and_pickups_and_none_of_the_conversations_summary() {
    let (world, phone) = enrolled_with("threads-standing-meta", false);
    let s = two_subjects(&world);
    let quoting = ok(
        &world,
        &phone,
        &format!("/api/topics/{}/reply", s.first),
        json!({"text": "Quoting you.", "reply_to": s.first_answer}),
    );
    let quoting = quoting["post"].as_i64().unwrap();
    world.store.pick_up("flywheel", &[quoting]).unwrap();
    // The conversation has a summary job; the thread has none of its own.
    let limits = world.config.summary_limits();
    world.store.press_summary(s.standing, limits).unwrap();
    let thread = json_of(&world, &format!("/api/topics/{}", s.first));
    let post = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == quoting)
        .unwrap();
    assert_eq!(post["quote"]["id"], s.first_answer, "{thread}");
    assert_eq!(post["picked_up"][0]["role"], "flywheel", "{thread}");
    assert_eq!(post["picked_up_by_all"], true, "{thread}");
    assert_eq!(thread["activity"][0]["state"], "has_it", "{thread}");
    assert_eq!(thread["summary"]["pending"], false, "{thread}");
    assert_eq!(thread["summary"]["text"], Value::Null, "{thread}");
    // The conversation's own read still shows its job.
    let whole = json_of(&world, &format!("/api/topics/{}", s.standing));
    assert_eq!(whole["summary"]["pending"], true, "{whole}");
}

/// A thread has no title, summary or subscription of its own: the writes
/// that would change the conversation's, named by a message, are refused.
#[test]
fn a_direct_threads_menu_writes_name_the_conversation_and_are_refused_on_a_message() {
    let (world, phone) = enrolled_with("threads-standing-menu", false);
    let s = two_subjects(&world);
    let title = world.store.topic(s.standing).unwrap().title();
    for id in [s.first, s.first_answer, s.second] {
        refused(
            &world,
            &phone,
            &format!("/api/topics/{id}/title"),
            json!({"title": "Renamed"}),
            "409",
        );
        refused(
            &world,
            &phone,
            &format!("/api/topics/{id}/summary"),
            json!({}),
            "409",
        );
        refused(
            &world,
            &phone,
            &format!("/api/topics/{id}/unsubscribe"),
            json!({}),
            "409",
        );
    }
    assert_eq!(world.store.topic(s.standing).unwrap().title(), title);
    assert!(world.store.is_subscribed(s.standing, "owner").unwrap());
    assert!(world.store.live_summary_jobs().unwrap().is_empty());
    // The conversation itself is still named by its root.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/title", s.standing),
        json!({"title": "Renamed"}),
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/unsubscribe", s.standing),
        json!({}),
    );
    assert!(!world.store.is_subscribed(s.standing, "owner").unwrap());
}

/// A reply names a post of its own thread: one in another subject's thread
/// is refused, and nothing is written.
#[test]
fn a_reply_quoting_a_post_in_another_thread_is_refused() {
    let (world, phone) = enrolled_with("threads-standing-scope", false);
    let s = two_subjects(&world);
    let before = world.store.topic(s.standing).unwrap().replies.len();
    refused(
        &world,
        &phone,
        &format!("/api/topics/{}/reply", s.first),
        json!({"text": "Wrong thread.", "reply_to": s.second_answer}),
        "400",
    );
    refused(
        &world,
        &phone,
        &format!("/api/topics/{}/reply", s.first),
        json!({"text": "Wrong message.", "reply_to": s.second}),
        "400",
    );
    assert_eq!(world.store.topic(s.standing).unwrap().replies.len(), before);
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/reply", s.first),
        json!({"text": "In its own thread.", "reply_to": s.first_answer}),
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/reply", s.first),
        json!({"text": "Quoting the message.", "reply_to": s.first}),
    );
    assert_eq!(
        world.store.topic(s.standing).unwrap().replies.len(),
        before + 2
    );
}

/// The role page counts threads, not the conversation: two subjects with
/// unread answers are two, the oldest is the earlier message, and seeing one
/// thread leaves the other.
#[test]
fn unread_in_direct_counts_each_message_thread_and_names_the_oldest_root() {
    let (world, phone) = enrolled_with("threads-standing-unread", false);
    let s = two_subjects(&world);
    let unread = || json_of(&world, "/api/direct/flywheel")["unread"].clone();
    // The conversation's own opening line is seen: what is left is in threads.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/seen", s.standing),
        json!({"post": s.standing}),
    );
    assert_eq!(unread(), json!({"count": 2, "oldest": s.first}));
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/seen", s.first),
        json!({"post": s.first_answer}),
    );
    assert_eq!(unread(), json!({"count": 1, "oldest": s.second}));
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/seen", s.second),
        json!({"post": s.second_answer}),
    );
    assert_eq!(unread()["count"], 0, "{}", unread());
}
