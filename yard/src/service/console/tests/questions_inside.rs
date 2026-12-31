//! Questions inside a thread (console-api/board.md, One question's own
//! state): each is asked, listed, read and settled by its own id.

use super::close::{activating, ask, asks, close, queued};
use super::dismiss::{dismiss, needs_you};
use super::passkey::{enrolled_with, json_body, request, sign};
use super::tickets::json_of;
use super::writes::example_card;
use super::*;
use crate::store::{NewPost, PostKind};

fn ask_inside(world: &World, root: i64) -> i64 {
    ask_inside_with(world, root, asks(true, true))
}

fn ask_inside_with(world: &World, root: i64, body: String) -> i64 {
    let question = NewPost {
        sender: "switchyard".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Question,
        ticket: None,
        reply_to: Some(root),
        body,
    };
    world.store.new_post(&question).unwrap().id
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

/// The question each Needs you entry is, none for a thread's own root.
fn items(world: &World) -> Vec<Option<i64>> {
    let read = json_of(world, "/api/needs-you");
    let topics = read["topics"].as_array().unwrap().iter();
    topics.map(|entry| entry["question"].as_i64()).collect()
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

    let card = example_card().to_string();
    let closed_card = store.post(closed).unwrap();
    store.put_card(closed_card, &card).unwrap();
    store.close_with_note(closed, "Neither.", &[]).unwrap();
    let topic = store.topic(root).unwrap();
    let note = topic.replies.last().unwrap();
    assert_eq!(
        (note.body.as_str(), note.addressee.as_str(), note.reply_to),
        ("Neither.", "switchyard", Some(closed))
    );
    assert_eq!(store.quotes_in(root).unwrap()[&note.id], closed);
    assert!(store.close_line(note).unwrap().is_some());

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
    // Each open question is an item of its own, on the thread it is in.
    assert_eq!(needs_you(&world), [root, root]);
    assert_eq!(items(&world), [None, Some(open)]);

    // An app from before `question_state` draws a card, with its controls,
    // for any post with a `question` or a `card` and no `answered`. The three
    // that ended with no answer are text to it; the others stay cards.
    let read = json_of(&world, &format!("/api/topics/{root}"));
    let post = |id: i64| {
        let mut posts = read["posts"].as_array().unwrap().iter();
        posts.find(|post| post["id"] == id).unwrap()
    };
    for id in [dismissed, closed, withdrawn] {
        for field in ["question", "card", "card_text", "answered"] {
            assert_eq!(post(id)[field], Value::Null, "{id} {field}");
        }
    }
    let words = "May I delete them?\n\n- A. Delete (recommended)\n- B. Keep\n\nA";
    assert_eq!(post(dismissed)["text"], words);
    let card_text = store.post(closed).unwrap().card_text.unwrap();
    assert_eq!(post(closed)["text"], format!("{words}\n\n{card_text}"));
    for id in [answered, open] {
        assert_eq!(post(id)["text"], "May I delete them?", "{id}");
        assert!(post(id)["question"].is_object(), "{id}");
    }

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
    assert_eq!(items(&world), [Some(open)]);
    assert!(store.topic(root).unwrap().open);
    assert!(answer(open).0.contains("200"));
    assert_eq!(states(&world, root, &[open]), ["answered"]);
    assert!(needs_you(&world).is_empty());
}

/// A root question that ended with no answer is no card while another question
/// holds its thread open: an app from before `question_state` would answer it.
#[test]
fn an_ended_root_is_text_while_another_question_keeps_its_thread_open() {
    let (world, phone) = enrolled_with("inside-root", false);
    let root = ask(&world, &asks(false, true));
    let shown = || {
        let read = json_of(&world, &format!("/api/topics/{root}"));
        let state = read["posts"][0]["question_state"].clone();
        (state, read["posts"][0]["question"].is_object())
    };
    assert_eq!(shown(), (json!("open"), true));
    let inside = ask_inside(&world, root);
    dismiss(&world, &phone, &json!({"topics": [root]}).to_string());
    assert_eq!(shown(), (json!("dismissed"), false));
    assert_eq!(items(&world), [Some(inside)]);
    // Dismissing the other leaves the thread as open as any conversation.
    dismiss(&world, &phone, &json!({"topics": [inside]}).to_string());
    assert_eq!(shown(), (json!("dismissed"), false));
    assert!(needs_you(&world).is_empty());
}

/// An app from before `open_question` draws controls on the latest post that
/// has a `question` and no `answered`, and on every form card. An earlier
/// question is text telling its reader to update, until it is the latest.
#[test]
fn an_older_app_reads_a_question_another_waits_after_as_text_saying_to_update() {
    let (world, phone) = enrolled_with("inside-older", false);
    let root = ask(&world, &asks(false, true));
    let form = ask_inside(&world, root);
    let card = example_card().to_string();
    let stored = world.store.post(form).unwrap();
    world.store.put_card(stored, &card).unwrap();
    let latest = ask_inside(&world, root);
    let read = || json_of(&world, &format!("/api/topics/{root}"))["posts"].clone();
    let cards = |posts: &Value| -> Vec<i64> {
        let posts = posts.as_array().unwrap().iter();
        let cards = posts.filter(|post| post["question"].is_object() && post["answered"].is_null());
        cards.map(|post| post["id"].as_i64().unwrap()).collect()
    };
    let posts = read();
    assert_eq!(cards(&posts), [form, latest]);
    assert_eq!(
        posts[0]["text"],
        "May I delete them?\n\n- A. Delete (recommended)\n- B. Keep\n\nA\n\n\
         This question still waits for your answer. Update Yard to answer it here."
    );
    // The newer app has the whole card beside it.
    let open = &posts[0]["open_question"];
    assert_eq!(open["text"], "May I delete them?");
    assert_eq!(open["question"]["options"][1]["label"], "Keep");

    let ids = json!({"topics": [form, latest]}).to_string();
    dismiss(&world, &phone, &ids);
    let posts = read();
    assert_eq!(cards(&posts), [root]);
    assert_eq!(posts[0]["text"], "May I delete them?");
    assert!(posts[0].get("open_question").is_none());
}

/// A root that ended with no answer takes none once a later question reopens
/// its thread, so no late press records an approval.
#[test]
fn an_ended_root_takes_no_answer_in_a_thread_a_later_question_reopened() {
    let (world, phone) = enrolled_with("inside-late", true);
    let store = &world.store;
    let [gone, noted, moot] = [0; 3].map(|_| ask(&world, &asks(true, true)));
    dismiss(&world, &phone, &json!({"topics": [gone]}).to_string());
    store.close_with_note(noted, "Neither.", &[]).unwrap();
    store.withdraw_question(moot, "switchyard", "Moot").unwrap();
    for (root, state) in [
        (gone, "dismissed"),
        (noted, "closed_with_note"),
        (moot, "withdrawn"),
    ] {
        let inside = ask_inside(&world, root);
        assert!(store.topic(root).unwrap().open);
        let path = format!("/api/questions/{root}/answer");
        let body = json!({"option": "A"}).to_string();
        let assertion = sign(world.addr, &phone, &path, &body);
        let session = Some(phone.session.as_str());
        let sent = Some(assertion.as_str());
        let pressed = request(world.addr, session, "POST", &path, &body, sent);
        assert!(status(&pressed).contains("409"), "{state}: {pressed}");
        if root == moot {
            assert_eq!(json_body(&pressed)["error"], "withdrawn");
        }
        assert_eq!(states(&world, root, &[root, inside]), [state, "open"]);
    }
}

/// An ended question's text is all a reader has left of it, so it holds the
/// options' prose or arguments and the whole of each diff.
#[test]
fn a_settled_questions_text_keeps_its_options_details_and_diffs() {
    let (world, phone) = enrolled_with("inside-text", false);
    let root = ask(&world, &asks(false, true));
    let body = json!({
        "topic": "CI", "keep_list": true, "title": "May this workflow change?",
        "context": ["It runs nightly."],
        "options": [
            {"key": "A", "label": "Allow", "recommended": true,
             "body": ["It only reads.\nNothing is pushed.", "Undo is a revert."]},
            {"key": "B", "label": "Refuse", "recommended": false,
             "for": ["No new access"], "against": ["The report stops"]}
        ],
        "recommendation": "A, it only reads.",
        "diffs": [{"path": "ci.yml", "text": " ```\n-old\n+new\n", "shown": 1}]
    });
    let question = ask_inside_with(&world, root, body.to_string());
    dismiss(&world, &phone, &json!({"topics": [question]}).to_string());

    let read = json_of(&world, &format!("/api/topics/{root}"));
    let mut posts = read["posts"].as_array().unwrap().iter();
    let post = posts.find(|post| post["id"] == question).unwrap();
    assert_eq!(post["question"], Value::Null);
    let expected = "May this workflow change?\n\nIt runs nightly.\n\n\
        - A. Allow (recommended)\n\n  It only reads.\n  Nothing is pushed.\n\n  Undo is a revert.\n\
        - B. Refuse\n\n  For: No new access\n\n  Against: The report stops\n\n\
        A, it only reads.\n\n\
        `ci.yml`:\n\n````diff\n ```\n-old\n+new\n````";
    assert_eq!(post["text"], expected);
}

/// In a thread another role opened and follows, closing a question and
/// answering one each start the role that asked it, once, and no one else.
#[test]
fn closing_or_answering_a_question_starts_its_asker_alone() {
    use super::super::writes::{By, Target, run};
    for operation in ["close", "answer"] {
        let (world, _phone) = enrolled_with(&format!("inside-{operation}"), false);
        let store = activating(&world);
        let body = asks(false, true);
        let root = super::writes::root(&world, "flywheel", "owner", PostKind::Question, &body);
        let question = ask_inside(&world, root);
        assert!(store.topic(root).unwrap().is_subscribed("flywheel"));
        assert_eq!(queued(&store), [], "{operation}: nothing waits before it");
        let id = question.to_string();
        let (target, body) = match operation {
            "close" => (Target::Close(id), json!({"text": "Neither."})),
            _ => (Target::Answer(id), json!({"option": "A"})),
        };
        let by = By {
            label: "phone",
            signed: true,
            signed_writes: false,
        };
        let roles = ["switchyard", "flywheel"];
        let body = body.to_string();
        run(&store, &roles, "switchyard", &target, body.as_bytes(), by).unwrap();
        // A note starts it on the thread, an answer on the answer itself.
        let last = store.topic(root).unwrap().replies.last().unwrap().id;
        let subject = match operation {
            "close" => format!("topic:{root}"),
            _ => format!("post:{last}"),
        };
        let asker = ("switchyard".to_string(), subject);
        assert_eq!(queued(&store), [asker], "{operation}");
    }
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
