//! `POST /api/needs-you/dismiss` (console-api.md, Needs you, Dismiss): the
//! owner takes alerts out of Needs you, and nothing else.

use super::passkey::{Authenticator, enrolled_with, request};
use super::tickets::{json_of, ticket};
use super::*;
use crate::store::cards::Card;
use crate::store::{Asked, NewPost, PermissionAsk, PostFilter, PostKind};

fn dismiss(world: &World, phone: &Authenticator, body: &str) -> (String, Value) {
    let answer = request(
        world.addr,
        Some(&phone.session),
        "POST",
        "/api/needs-you/dismiss",
        body,
        None,
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

/// An open alert card from `yardd` to the owner, keyed by `key`.
fn alert(world: &World, key: &str, first: &str) -> i64 {
    let card = Card {
        first: first.to_string(),
        ..Card::default()
    };
    world
        .store
        .card_once(PostKind::Alert, "owner", None, key, card)
        .unwrap()
        .unwrap()
        .id
}

/// The topic ids in `GET /api/needs-you`.
fn needs_you(world: &World) -> Vec<i64> {
    json_of(world, "/api/needs-you")["topics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|topic| topic["id"].as_i64())
        .collect()
}

fn count(world: &World) -> (usize, Value) {
    (
        crate::service::console::topics::needs_you_count(&world.store).unwrap(),
        json_of(world, "/api/nav")["needs_you"].clone(),
    )
}

/// Every post the board holds, to see that a refusal wrote nothing.
fn all_posts(world: &World) -> usize {
    world
        .store
        .read_posts(&PostFilter {
            addressee: "all",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .len()
        + world
            .store
            .all_topics()
            .unwrap()
            .iter()
            .map(|topic| 1 + topic.replies.len())
            .sum::<usize>()
}

#[test]
fn a_dismissed_alert_leaves_needs_you_and_a_later_resolution_still_clears_it() {
    let (world, phone) = enrolled_with("dismiss-alert", false);
    let one = alert(&world, "stale:1", "A park has waited 4 hours");
    let two = alert(&world, "stale:2", "Another park has waited 4 hours");
    let kept = alert(&world, "stale:3", "A third park has waited 4 hours");
    assert_eq!(needs_you(&world), vec![one, two, kept]);
    assert_eq!(count(&world), (3, json!(3)));

    // The owner has read the alert; the dismissal makes it unread again
    // nowhere.
    world.store.mark_read(one, one).unwrap();
    let body = format!(r#"{{"topics": [{one}, {two}]}}"#);
    let (code, value) = dismiss(&world, &phone, &body);
    assert_eq!(code, "200", "{value}");
    assert_eq!(
        value,
        json!({"ok": true, "text": "Dismissed 2 alerts", "dismissed": 2})
    );
    assert_eq!(needs_you(&world), vec![kept], "the dismissed alerts left");
    assert_eq!(count(&world), (1, json!(1)), "and the count and the badge");

    // The thread stays, open, with its subscribers and the owner's event.
    let thread = world.store.topic(one).unwrap();
    assert!(thread.open, "dismissing closes nothing");
    assert!(thread.subscribers.iter().any(|member| member == "owner"));
    let event = thread.replies.last().unwrap();
    assert_eq!(
        (event.kind, event.sender.as_str(), event.body.as_str()),
        (PostKind::Event, "owner", "You dismissed this alert")
    );
    let read = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(read["unread"], json!(false), "{read}");

    // Dismissing resolves nothing: the card is still open, and its
    // resolution writes the clearing line.
    assert_eq!(world.store.open_card("stale:1").unwrap(), Some(one));
    let cleared = world
        .store
        .resolve_card("stale:1", "The park ended.")
        .unwrap()
        .expect("the dismissed alert is still open to resolve");
    let thread = world.store.topic(one).unwrap();
    assert_eq!(thread.replies.last().unwrap().id, cleared.id);
    assert_eq!(cleared.body, "The park ended.");
    assert_eq!(world.store.open_card("stale:1").unwrap(), None);

    // Dismissed or resolved again: accepted, and nothing changes.
    let posts = all_posts(&world);
    let (code, value) = dismiss(&world, &phone, &body);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["dismissed"], 0, "{value}");
    assert_eq!(value["text"], "Dismissed 0 alerts", "{value}");
    assert_eq!(all_posts(&world), posts, "nothing written");
    assert_eq!(needs_you(&world), vec![kept]);
}

#[test]
fn a_park_or_a_permission_is_refused_and_nothing_is_written() {
    let (world, phone) = enrolled_with("dismiss-refused", false);
    let alert = alert(&world, "stale:1", "A park has waited 4 hours");
    // A park the owner takes.
    let parked = ticket(&world, "o/r", "Fix it", "", None);
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world
        .store
        .append_event(parked, "parked", &payload)
        .unwrap();
    world
        .store
        .move_park(parked, "owner", "flywheel", Some("yours"), || Ok(()))
        .unwrap();
    // A park opens no thread (t-697): its notice to the owner is refused.
    let park = world
        .store
        .open_park(parked)
        .unwrap()
        .expect("the park's notice")
        .id;
    // A permission request's thread.
    let activation =
        crate::store::journal_tests::running(&world.store, "flywheel", "topic:1", None);
    let ask = PermissionAsk {
        activation,
        tool: "Bash".to_string(),
        input: "git push origin v1.2".to_string(),
        removed: 1,
        reason: "The release needs the tag pushed.".to_string(),
        session: None,
        input_hash: "h".to_string(),
    };
    let Asked::Waiting(request) = world.store.ask_permission(&ask, 600_000, 5).unwrap() else {
        panic!("over the limit");
    };
    let permission = request.post.unwrap();
    let before = needs_you(&world);
    assert!(before.contains(&alert), "{alert} in {before:?}");
    // A permission request is in no read (D-1184-1), yet still refused.
    assert!(!before.contains(&permission), "{before:?}");
    let posts = all_posts(&world);

    for (what, body) in [
        ("empty", r#"{"topics": []}"#.to_string()),
        ("park", format!(r#"{{"topics": [{alert}, {park}]}}"#)),
        (
            "permission",
            format!(r#"{{"topics": [{alert}, {permission}]}}"#),
        ),
        ("no post", format!(r#"{{"topics": [{alert}, 9999]}}"#)),
    ] {
        let (code, value) = dismiss(&world, &phone, &body);
        assert_eq!(code, "400", "{what}: {value}");
        assert_eq!(value["ok"], false, "{what}: {value}");
        assert_eq!(all_posts(&world), posts, "{what}: nothing written");
        assert_eq!(needs_you(&world), before, "{what}: Needs you unchanged");
    }
}

#[test]
fn a_dismissal_needs_only_the_session_even_when_writes_are_signed() {
    let (world, phone) = enrolled_with("dismiss-signed", true);
    let one = alert(&world, "stale:1", "A park has waited 4 hours");
    let (code, value) = dismiss(&world, &phone, &format!(r#"{{"topics": [{one}]}}"#));
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["dismissed"], 1, "{value}");
    assert!(needs_you(&world).is_empty());
}

#[test]
fn an_alert_still_owed_through_a_question_counts_once() {
    let (world, phone) = enrolled_with("dismiss-owed", false);
    let one = alert(&world, "stale:1", "A park has waited 4 hours");
    // A question inside a thread, as one written before t-695 stands.
    world
        .store
        .insert_old_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: Some(one),
            body: "Ship it?".to_string(),
        })
        .unwrap();
    let body = format!(r#"{{"topics": [{one}]}}"#);
    let (_, value) = dismiss(&world, &phone, &body);
    assert_eq!(
        value["dismissed"], 0,
        "still owed through the question: {value}"
    );
    assert_eq!(needs_you(&world), vec![one], "the thread stays");
    let posts = all_posts(&world);
    let (_, value) = dismiss(&world, &phone, &body);
    assert_eq!(value["dismissed"], 0, "{value}");
    assert_eq!(all_posts(&world), posts, "nothing written again");

    // A resolved alert is not dismissed either.
    let two = alert(&world, "stale:2", "Another park");
    world.store.resolve_card("stale:2", "Ended.").unwrap();
    let posts = all_posts(&world);
    let (_, value) = dismiss(&world, &phone, &format!(r#"{{"topics": [{two}]}}"#));
    assert_eq!(value["dismissed"], 0, "{value}");
    assert_eq!(all_posts(&world), posts);
}

#[test]
fn a_reply_in_a_resolved_alerts_thread_is_unread_and_its_history_is_not() {
    let (world, _) = enrolled_with("resolved-unread", false);
    let one = alert(&world, "stale:1", "A park has waited 4 hours");
    world.store.resolve_card("stale:1", "Ended.").unwrap();
    assert!(!world.store.topic(one).unwrap().open);
    // Settled and never opened: nothing in it is news.
    let read = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(read["unread"], json!(false), "{read}");
    // The owner looks; a role then replies in the settled thread: unread.
    let last = world.store.topic(one).unwrap().replies.last().unwrap().id;
    world.store.mark_read(one, last).unwrap();
    world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(one),
            body: "The park came back\n\nIt waited again.".to_string(),
        })
        .unwrap();
    let read = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(read["unread"], json!(true), "{read}");
}

#[test]
fn a_dismissed_alert_never_opened_is_not_in_the_unread_list() {
    let (world, phone) = enrolled_with("dismiss-unread", false);
    let one = alert(&world, "stale:9", "A park has waited 4 hours");
    // Dismissed from the list by a swipe, never opened: no read mark.
    let (code, value) = dismiss(&world, &phone, &format!(r#"{{"topics": [{one}]}}"#));
    assert_eq!(code, "200", "{value}");
    assert_eq!(needs_you(&world), Vec::<i64>::new());
    let inbox = json_of(&world, "/api/inbox");
    let unread: Vec<i64> = inbox["unread"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|topic| topic["id"].as_i64())
        .collect();
    assert!(!unread.contains(&one), "dismissed alert is unread: {inbox}");
    let read = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(read["unread"], json!(false), "{read}");
}

#[test]
fn a_reply_after_a_dismissal_is_unread_again() {
    let (world, phone) = enrolled_with("dismiss-then-reply", false);
    let one = alert(&world, "stale:8", "A park has waited 4 hours");
    let (code, value) = dismiss(&world, &phone, &format!(r#"{{"topics": [{one}]}}"#));
    assert_eq!(code, "200", "{value}");
    let read = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(read["unread"], json!(false), "{read}");
    world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(one),
            body: "The park came back\n\nIt waited again.".to_string(),
        })
        .unwrap();
    let read = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(read["unread"], json!(true), "{read}");
}

/// t-1188: a question withdrawn because its ticket closed leaves Needs you
/// with no answer recorded, and the owner's answer to it after is 409.
#[test]
fn a_withdrawn_question_leaves_needs_you_and_refuses_an_answer() {
    let (world, phone) = enrolled_with("withdrawn-question", false);
    let id = ticket(&world, "o/r", "Lock-screen buttons", "", None);
    let post = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(id),
            reply_to: None,
            body: "Test the buttons".to_string(),
        })
        .unwrap();
    let card = super::writes::example_card().to_string();
    let question = world.store.put_card(post, &card).unwrap().id;
    assert!(needs_you(&world).contains(&question));

    let line = crate::store::withdrawn_line(id, Some("buttons removed"));
    let withdrawn = world.store.withdraw_questions(id, &line).unwrap();

    assert_eq!(withdrawn, vec![question]);
    assert!(!needs_you(&world).contains(&question));
    let path = format!("/api/questions/{question}/answer");
    let body = json!({"source": "skip", "values": {
        "day": "2026-12-10", "hosts": ["box"], "note": ""}})
    .to_string();
    let answer = request(world.addr, Some(&phone.session), "POST", &path, &body, None);
    assert_eq!(status(&answer), "409", "{}", self::body(&answer));
    let refused: Value = serde_json::from_str(self::body(&answer)).unwrap();
    assert_eq!(refused["error"], "withdrawn", "{refused}");
    let topic = world.store.topic(question).unwrap();
    assert!(
        topic
            .replies
            .iter()
            .all(|post| post.kind != PostKind::Answer)
    );
    assert_eq!(
        topic.replies.last().unwrap().body,
        format!("Withdrawn: {id} closed: buttons removed")
    );
    let read = json_of(&world, &format!("/api/topics/{question}"));
    assert_eq!(
        read["resolution"],
        format!("Withdrawn: {id} closed: buttons removed"),
        "{read}"
    );
}

/// t-1188, D-1188-1: the owner dismisses a waiting question, ticket or none,
/// without answering it: it leaves Needs you, the thread says "Dismissed by
/// the owner", nothing is recorded as an answer, and an answer to it after is
/// 409. A dismiss that names a post that is neither alert nor question to the
/// owner writes nothing.
#[test]
fn the_owner_dismisses_a_waiting_question_without_answering_it() {
    let (world, phone) = enrolled_with("dismiss-question", false);
    let ask = |ticket: Option<TicketId>| {
        let post = world
            .store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket,
                reply_to: None,
                body: "Test the buttons".to_string(),
            })
            .unwrap();
        let card = super::writes::example_card().to_string();
        world.store.put_card(post, &card).unwrap().id
    };
    let ticketless = ask(None);
    let kept = ask(None);
    assert!(needs_you(&world).contains(&ticketless));

    let (code, value) = dismiss(&world, &phone, &json!({"topics": [ticketless]}).to_string());
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["dismissed"], 1, "{value}");
    assert!(!needs_you(&world).contains(&ticketless));
    assert!(needs_you(&world).contains(&kept));
    let topic = world.store.topic(ticketless).unwrap();
    assert!(!topic.open);
    assert_eq!(topic.replies.last().unwrap().body, "Dismissed by the owner");
    assert!(
        topic
            .replies
            .iter()
            .all(|post| post.kind != PostKind::Answer)
    );
    // The thread read carries the line, so the card shows it with no later post loaded.
    let read = json_of(&world, &format!("/api/topics/{ticketless}"));
    assert_eq!(read["resolution"], "Dismissed by the owner", "{read}");
    assert_eq!(
        json_of(&world, &format!("/api/topics/{kept}"))["resolution"],
        Value::Null
    );

    // The answer after is refused as settled.
    let path = format!("/api/questions/{ticketless}/answer");
    let body = json!({"source": "skip", "values": {
        "day": "2026-12-10", "hosts": ["box"], "note": ""}})
    .to_string();
    let answer = request(world.addr, Some(&phone.session), "POST", &path, &body, None);
    assert_eq!(status(&answer), "409", "{}", self::body(&answer));

    // A dismissed question named again changes nothing, and a post that is no
    // alert or question to the owner refuses the whole dismiss.
    let (_, again) = dismiss(&world, &phone, &json!({"topics": [ticketless]}).to_string());
    assert_eq!(again["dismissed"], 0, "{again}");
    let note = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "A note".to_string(),
        })
        .unwrap();
    let before = all_posts(&world);
    let (code, _) = dismiss(
        &world,
        &phone,
        &json!({"topics": [kept, note.id]}).to_string(),
    );
    assert_eq!(code, "400");
    assert!(needs_you(&world).contains(&kept));
    assert_eq!(all_posts(&world), before);
}
