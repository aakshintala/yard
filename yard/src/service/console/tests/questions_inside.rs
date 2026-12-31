//! Questions inside a thread (console-api/board.md, One question's own
//! state): each is read and settled by its own id. `yard post` writes none
//! yet, so these rows are written as the older ones stand.

use super::close::{activating, ask, asks, close, queued};
use super::dismiss::{dismiss, needs_you};
use super::passkey::{enrolled_with, json_body, request, sign};
use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, PostKind};

fn ask_inside(world: &World, root: i64) -> i64 {
    let question = NewPost {
        sender: "switchyard".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Question,
        ticket: None,
        reply_to: Some(root),
        body: asks(true, true),
    };
    world.store.insert_old_post(&question).unwrap().id
}

/// The state `GET /api/topics/{root}` gives each of `questions`.
fn states(world: &World, root: i64, questions: &[i64]) -> Vec<String> {
    let read = json_of(world, &format!("/api/topics/{root}"));
    let posts = read["posts"].as_array().unwrap();
    let state = |id: &i64| {
        let post = posts.iter().find(|post| post["id"] == *id).unwrap();
        post["question_state"].as_str().unwrap().to_string()
    };
    questions.iter().map(state).collect()
}

#[test]
fn settling_one_question_leaves_the_thread_and_every_other_question() {
    let (world, phone) = enrolled_with("inside-settle", true);
    let store = activating(&world);
    let root = ask(&world, &asks(false, true));
    let inside: Vec<i64> = (0..5).map(|_| ask_inside(&world, root)).collect();
    let [dismissed, closed, withdrawn, answered, open] = inside[..] else {
        unreachable!()
    };
    let all = [root, dismissed, closed, withdrawn, answered, open];
    let answer = |id: i64| {
        let path = format!("/api/questions/{id}/answer");
        let body = json!({"option": "A"}).to_string();
        // A keep-list approval stays signed, by the question's own path.
        let assertion = sign(world.addr, &phone, &path, &body);
        let session = Some(phone.session.as_str());
        let sent = Some(assertion.as_str());
        let answer = request(world.addr, session, "POST", &path, &body, sent);
        (status(&answer).to_string(), json_body(&answer))
    };

    let body = json!({"topics": [dismissed]}).to_string();
    assert_eq!(dismiss(&world, &phone, &body).1["dismissed"], 1);
    assert_eq!(dismiss(&world, &phone, &body).1["dismissed"], 0, "once");

    store.close_with_note(closed, "Neither.", &[]).unwrap();
    let topic = store.topic(root).unwrap();
    let note = topic.replies.last().unwrap();
    assert_eq!(
        (note.body.as_str(), note.addressee.as_str(), note.reply_to),
        ("Neither.", "switchyard", Some(closed))
    );
    assert_eq!(store.quotes_in(root).unwrap()[&note.id], closed);
    assert!(store.close_line(note).unwrap().is_some());
    let asker = ("switchyard".to_string(), format!("topic:{root}"));
    assert_eq!(queued(&store), [asker], "the asker starts once");

    assert!(
        store
            .withdraw_question(withdrawn, "flywheel", "No")
            .is_err()
    );
    store
        .withdraw_question(withdrawn, "switchyard", "Moot")
        .unwrap();
    let (code, value) = answer(answered);
    assert!(code.contains("200"), "{value}");

    let settled = ["dismissed", "closed_with_note", "withdrawn", "answered"];
    let mut expected = vec!["open"];
    expected.extend(settled);
    expected.push("open");
    assert_eq!(states(&world, root, &all), expected);
    assert!(store.topic(root).unwrap().open);
    assert_eq!(needs_you(&world), [root]);

    // A settled one takes no answer, pressed, typed or written, and no note.
    for id in [dismissed, closed, withdrawn] {
        let (code, value) = answer(id);
        assert!(code.contains("409"), "{id}: {value}");
        let typed = store.typed_answer(root, Some(id), "yes").unwrap();
        assert!(typed.is_none(), "{id}");
        let written = store.new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(id),
            body: "A. Delete".to_string(),
        });
        assert!(written.is_err(), "{id}");
        let (code, value) = close(&world, &phone, id, &json!({"text": "Again"}));
        assert!(code.contains("409"), "{id}: {value}");
    }
    assert_eq!(answer(withdrawn).1["error"], "withdrawn");

    // The root's answer settles the thread and not the question still open.
    assert!(answer(root).0.contains("200"));
    expected[0] = "answered";
    assert_eq!(states(&world, root, &all), expected);
    assert!(needs_you(&world).is_empty());
    assert!(answer(open).0.contains("200"));
    assert_eq!(states(&world, root, &[open]), ["answered"]);
}

/// A thread whose alert is dismissed leaves Needs you with the last of its
/// questions, in the list read and in the count.
#[test]
fn a_settled_question_owes_nothing_and_a_root_reads_its_threads_state() {
    let (world, phone) = enrolled_with("inside-owed", false);
    let root = super::writes::root(&world, "switchyard", "owner", PostKind::Alert, "Look");
    let question = ask_inside(&world, root);
    let body = json!({"topics": [root]}).to_string();
    dismiss(&world, &phone, &body);
    assert_eq!(needs_you(&world), [root], "owed through the question");
    let body = json!({"topics": [question]}).to_string();
    assert_eq!(dismiss(&world, &phone, &body).1["dismissed"], 1);
    assert!(needs_you(&world).is_empty());
    assert_eq!(super::dismiss::count(&world).0, 0);

    let [gone, noted, moot, ended] = [0; 4].map(|_| ask(&world, &asks(false, true)));
    dismiss(&world, &phone, &json!({"topics": [gone]}).to_string());
    world.store.close_with_note(noted, "Neither.", &[]).unwrap();
    let store = &world.store;
    store.withdraw_question(moot, "switchyard", "Moot").unwrap();
    store.resolve_topic(ended, "yardd", None).unwrap();
    for (id, state) in [
        (gone, "dismissed"),
        (noted, "closed_with_note"),
        (moot, "withdrawn"),
        (ended, "resolved"),
    ] {
        assert_eq!(states(&world, id, &[id]), [state]);
    }
}
