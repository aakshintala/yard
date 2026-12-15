//! The Direct view as one conversation (t-844): the standing topic's posts are messages in time
//! order, its root is not drawn, and a split thread stays an entry with its fold at its root's
//! `at` (D-844-1).

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::super::{Read, Screen, State, home, tick};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, press, read, rect, runtime, until,
};

/// The root of standing topic 90.
const T0: i64 = 1_796_214_000_000;
const MINUTE: i64 = 60_000;

/// Thread 90, the coordinator's standing topic, with its opening note and `posts` (id, minutes
/// after the root, sender, text).
fn standing(posts: &[(u64, i64, &str, &str)]) -> String {
    let mut t: Value =
        serde_json::from_str(include_str!("../../../../yard/console/fixtures/threads/90.json"))
            .unwrap();
    let all = t["posts"].as_array_mut().unwrap();
    let template = all[1].clone();
    all[0]["sender"] = "yardd".into();
    all[0]["text"] = "The standing topic between the owner and coordinator.".into();
    all[0]["files"] = json!([]);
    all.truncate(1);
    for (id, after, sender, text) in posts {
        let mut p = template.clone();
        p["id"] = (*id).into();
        p["at"] = (T0 + after * MINUTE).into();
        p["sender"] = (*sender).into();
        p["text"] = (*text).into();
        p["files"] = json!([]);
        p["reactions"] = json!([]);
        all.push(p);
    }
    t["replies"] = posts.len().into();
    t.to_string()
}

const THREE: &[(u64, i64, &str, &str)] = &[
    (91, 1, "coordinator", "About two hours. The ticket is ready and ninth in line."),
    (92, 2, "owner", "Thanks. Tell me when it starts."),
    (93, 6, "coordinator", "It started."),
];

/// The coordinator's Direct page: standing topic 90 with `posts`, and thread 95, split out of it
/// at minute 4, with two replies, the last after every message.
fn serve(fake: &Fake, posts: &[(u64, i64, &str, &str)]) {
    let mut page: Value = serde_json::from_str(include_str!(
        "../../../../yard/console/fixtures/direct/coordinator.json"
    ))
    .unwrap();
    let topics = page["topics"].as_array_mut().unwrap();
    let mut split = topics[0].clone();
    split["id"] = 95.into();
    split["at"] = (T0 + 4 * MINUTE).into();
    split["last_at"] = (T0 + 30 * MINUTE).into();
    split["title"] = "Why is the prompt shown twice?".into();
    split["root_text"] = "Why is the prompt shown twice?".into();
    split["root_files"] = json!([]);
    split["replies"] = 2.into();
    split["last_id"] = 97.into();
    split["reactions"] = json!([]);
    topics.push(split);
    fake.serve("/api/direct/coordinator", page.to_string());
    fake.serve("/api/topics/90", standing(posts));
}

/// Home at `size`, then the coordinator's page, read.
fn opened(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("role-coordinator");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if matches!(c.read, Read::Ready) && !c.messages.is_empty())
        })
    });
    rt.frame(1.0 / 60.0);
    rt
}

fn typed(rt: &mut Runtime<State>, s: &str) {
    for c in s.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn top(rt: &Runtime<State>, key: &str) -> f32 {
    rect(rt, key)[1]
}

#[test]
fn the_standing_topic_is_the_conversation_and_a_split_thread_keeps_its_fold() {
    for (size, name) in [(PHONE, "direct-phone"), (WIDE, "direct-wide")] {
        let fake = Arc::new(Fake::console());
        serve(&fake, THREE);
        let mut rt = opened(&fake, size);
        for id in [91, 92, 93] {
            assert!(has(&rt, &format!("message-{id}")), "{name}: message {id}");
        }
        assert!(!has(&rt, "message-90"), "{name}: the opening note is not drawn");
        assert!(!has(&rt, "entry-90") && !has(&rt, "replies-90"), "{name}");
        assert!(has(&rt, "entry-95") && has(&rt, "replies-95"), "{name}: split thread");
        // Thread 95 sits at its root's time, between 92 and 93, though its last reply is later.
        assert!(top(&rt, "message-91") < top(&rt, "message-92"), "{name}");
        assert!(top(&rt, "message-92") < top(&rt, "entry-95"), "{name}");
        assert!(top(&rt, "entry-95") < top(&rt, "message-93"), "{name}");
        // The page tells yardd the owner has seen the conversation's newest post.
        assert!(
            fake.written().iter().any(|(_, url, body)| {
                url == &format!("{KEPT}/api/topics/90/seen")
                    && serde_json::from_slice::<Value>(body).unwrap()["post"] == 93
            }),
            "{name}: seen"
        );
        compare(&mut rt, name);
    }
}

#[test]
fn a_send_from_the_box_shows_at_the_foot_of_the_conversation() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    // yardd stores the send as a reply in the standing topic.
    let mut after = THREE.to_vec();
    after.push((94, 8, "owner", "Good."));
    fake.serve("/api/topics/90", standing(&after));
    rt.click("compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "Good.");
    press(&mut rt, Key::Enter);
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 94)))
    });
    rt.frame(1.0 / 60.0);
    assert!(top(&rt, "message-93") < top(&rt, "message-94"));
    assert!(!has(&rt, "entry-90"));
    compare(&mut rt, "direct-sent-phone");
}

#[test]
fn a_reply_in_the_standing_topic_adds_a_message_and_opens_no_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    let mut after = THREE.to_vec();
    after.push((94, 9, "coordinator", "It merged."));
    fake.serve("/api/topics/90", standing(&after));
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 94)))
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "message-94"));
    assert!(top(&rt, "message-93") < top(&rt, "message-94"));
    assert!(!has(&rt, "replies-90") && !has(&rt, "entry-90"));
    let threads = read(&mut rt, |st| {
        st.screens
            .iter()
            .filter(|(_, s)| matches!(s, Screen::Thread(_)))
            .count()
    });
    assert_eq!(threads, 0, "no thread opened");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
}
