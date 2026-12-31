//! `POST /api/questions/{id}/close` (console-api.md, Writes): the owner
//! closes a question with only a note.

use super::files::uploaded;
use super::passkey::{Authenticator, enrolled_with, request};
use super::tickets::{json_of, ticket};
use super::writes::{card_question, example_card, root};
use super::*;
use crate::store::{Activating, ActivationState, NewPost, ParkRouting, PostKind, YARDD};

const RESOLUTION: &str = "Closed by the owner with a note";

/// A question with two options, or a plain yes with none.
pub(super) fn asks(keep_list: bool, options: bool) -> String {
    let options = match options {
        true => json!([
            {"key": "A", "label": "Delete", "recommended": true, "for": [], "against": []},
            {"key": "B", "label": "Keep", "recommended": false, "for": [], "against": []}
        ]),
        false => json!([]),
    };
    let recommendation = if options == json!([]) { "Yes." } else { "A" };
    json!({"topic": "Old backups", "keep_list": keep_list, "title": "May I delete them?",
           "context": [], "options": options, "recommendation": recommendation})
    .to_string()
}

pub(super) fn ask(world: &World, body: &str) -> i64 {
    root(world, "switchyard", "owner", PostKind::Question, body)
}

pub(super) fn post(
    world: &World,
    phone: &Authenticator,
    path: &str,
    body: &Value,
) -> (String, Value) {
    let session = Some(phone.session.as_str());
    let answer = request(world.addr, session, "POST", path, &body.to_string(), None);
    let value = serde_json::from_str(super::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

pub(super) fn close(
    world: &World,
    phone: &Authenticator,
    question: i64,
    body: &Value,
) -> (String, Value) {
    post(
        world,
        phone,
        &format!("/api/questions/{question}/close"),
        body,
    )
}

/// `world`'s store with activations on for two roles.
pub(super) fn activating(world: &World) -> Store {
    let mut routing = ParkRouting {
        yardd_replies_to: Some("flywheel".to_string()),
        ..crate::store::testing::team()
    };
    for role in ["switchyard", "flywheel"] {
        let on = Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        };
        routing.activating.insert(role.to_string(), on);
    }
    Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(routing)
}

/// The subjects of the activations waiting to start, as role and subject.
pub(super) fn queued(store: &Store) -> Vec<(String, String)> {
    let waiting = store.startable_activations().unwrap().into_iter();
    waiting
        .filter(|activation| activation.state == ActivationState::Queued)
        .map(|activation| (activation.role, activation.subject))
        .collect()
}

/// How many posts the thread of `question` holds under its root.
fn replies(world: &World, question: i64) -> usize {
    world.store.topic(question).unwrap().replies.len()
}

/// That the thread of `question` holds the resolution and then the note, and
/// no answer, decision or card answer.
fn closed_with(store: &Store, question: i64, asker: &str, note: &str) {
    let topic = store.topic(question).unwrap();
    assert!(!topic.open, "{topic:?}");
    let [.., event, post] = &topic.replies[..] else {
        panic!("{:?}", topic.replies)
    };
    assert_eq!(
        (event.kind, event.sender.as_str(), event.body.as_str()),
        (PostKind::Event, YARDD, RESOLUTION)
    );
    assert_eq!(
        (
            post.kind,
            post.sender.as_str(),
            post.addressee.as_str(),
            post.reply_to,
            post.body.as_str()
        ),
        (PostKind::Post, "owner", asker, Some(question), note)
    );
    assert!(
        topic
            .replies
            .iter()
            .all(|post| post.kind != PostKind::Answer && post.decision.is_none())
    );
    assert_eq!(topic.root.card_answer, None);
    assert!(store.owner_answers(asker).unwrap().is_empty());
}

#[test]
fn each_kind_of_question_closes_and_starts_only_its_asker() {
    let (world, _phone) = enrolled_with("close-kinds", false);
    let store = activating(&world);
    let options = ask(&world, &asks(false, true));
    let form = card_question(&world, "switchyard", &asks(false, true), &example_card());
    let keep = ask(&world, &asks(true, false));
    for question in [options, form, keep] {
        // Another subscriber of the thread, which the note does not start.
        world
            .store
            .new_post(&NewPost {
                sender: "flywheel".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(question),
                body: "Following.".to_string(),
            })
            .unwrap();
        store.close_with_note(question, "Neither.", &[]).unwrap();
        closed_with(&store, question, "switchyard", "Neither.");
    }
    let started: Vec<(String, String)> = [options, form, keep]
        .iter()
        .map(|id| ("switchyard".to_string(), format!("topic:{id}")))
        .collect();
    assert_eq!(queued(&store), started);
}

/// The asker's own `post:post` commitment matches the note: it fires, and
/// the asker still starts once, on the thread.
#[test]
fn an_asker_with_a_commitment_on_posts_starts_once() {
    for repeat in [false, true] {
        let (world, _phone) = enrolled_with(&format!("close-commitment-{repeat}"), false);
        let store = activating(&world);
        let question = ask(&world, &asks(false, true));
        let commitment = match repeat {
            true => {
                store.add_repeating_commitment("switchyard", "post:post", "read it", 30, Some(1))
            }
            false => store.add_commitment("switchyard", "post:post", "read it", 30),
        }
        .unwrap();
        store.close_with_note(question, "Neither.", &[]).unwrap();
        closed_with(&store, question, "switchyard", "Neither.");
        let started = ("switchyard".to_string(), format!("topic:{question}"));
        assert_eq!(queued(&store), [started], "repeat: {repeat}");
        let fired = store.commitment(commitment.id).unwrap();
        assert_eq!(fired.fires, 1, "repeat: {repeat}");
        assert!(fired.fired_post.is_some(), "repeat: {repeat}");
    }
}

#[test]
fn a_question_yardd_asked_starts_who_reads_a_reply_to_it() {
    let (world, _phone) = enrolled_with("close-yardd", false);
    let store = activating(&world);
    let question = root(
        &world,
        YARDD,
        "owner",
        PostKind::Question,
        &asks(false, true),
    );
    store.close_with_note(question, "Neither.", &[]).unwrap();
    closed_with(&store, question, YARDD, "Neither.");
    let started = ("flywheel".to_string(), format!("topic:{question}"));
    assert_eq!(queued(&store), [started]);
}

/// The write through the socket: a session is enough with signed writes on,
/// the thread leaves Needs you with its resolution and is read, and files go
/// on the note.
#[test]
fn the_write_needs_only_a_session_and_leaves_needs_you() {
    let (world, phone) = enrolled_with("close-write", true);
    let question = ask(&world, &asks(true, true));
    assert_eq!(json_of(&world, "/api/nav")["needs_you"], 1);
    let file = uploaded(&world, &phone.session, "why.txt", b"because");
    let body = json!({"text": "Neither: see the file.", "files": [file]});
    let (code, value) = close(&world, &phone, question, &body);
    assert_eq!(code, "200", "{value}");
    closed_with(
        &world.store,
        question,
        "switchyard",
        "Neither: see the file.",
    );
    let topic = world.store.topic(question).unwrap();
    let note = topic.replies.last().unwrap();
    assert_eq!(value["post"], note.id);
    assert_eq!(
        world.store.post_files(&[note.id]).unwrap()[&note.id].len(),
        1
    );
    assert!(!topic.unread_by("owner"), "{topic:?}");
    assert_eq!(json_of(&world, "/api/nav")["needs_you"], 0);
    let shown = json_of(&world, &format!("/api/topics/{question}"));
    assert_eq!(shown["resolution"], RESOLUTION, "{shown}");
}

/// "yes" sent as the note on the newest open keep-list question approves
/// nothing.
#[test]
fn a_yes_as_the_note_approves_nothing() {
    let (world, phone) = enrolled_with("close-yes", false);
    let question = ask(&world, &asks(true, false));
    let (code, value) = close(&world, &phone, question, &json!({"text": "yes"}));
    assert_eq!(code, "200", "{value}");
    closed_with(&world.store, question, "switchyard", "yes");
}

#[test]
fn a_blank_note_or_a_settled_question_writes_nothing() {
    let (world, phone) = enrolled_with("close-refused", false);
    let open = ask(&world, &asks(false, true));
    let file = uploaded(&world, &phone.session, "why.txt", b"because");
    for body in [
        json!({"text": "  \n"}),
        json!({"text": "", "files": [file]}),
        json!({"files": []}),
    ] {
        let (code, value) = close(&world, &phone, open, &body);
        assert_eq!(code, "400", "{body}: {value}");
    }
    assert!(world.store.topic(open).unwrap().open);
    assert_eq!(replies(&world, open), 0);

    let answered = ask(&world, &asks(false, true));
    let path = format!("/api/questions/{answered}/answer");
    let (code, value) = post(&world, &phone, &path, &json!({"option": "A"}));
    assert_eq!(code, "200", "{value}");
    let dismissed = ask(&world, &asks(false, true));
    let body = json!({"topics": [dismissed]});
    let (code, value) = post(&world, &phone, "/api/needs-you/dismiss", &body);
    assert_eq!(code, "200", "{value}");
    let withdrawn = ask(&world, &asks(false, true));
    world
        .store
        .withdraw_question(withdrawn, "switchyard", "No longer asked")
        .unwrap();
    let closed = ask(&world, &asks(false, true));
    let note = json!({"text": "Neither."});
    let (code, value) = close(&world, &phone, closed, &note);
    assert_eq!(code, "200", "{value}");

    for question in [answered, dismissed, withdrawn, closed] {
        let before = replies(&world, question);
        let (code, value) = close(&world, &phone, question, &note);
        assert_eq!(code, "409", "P-{question}: {value}");
        assert_eq!(replies(&world, question), before, "P-{question}");
    }

    // Once closed, it is settled for the other writes too.
    let before = replies(&world, closed);
    let path = format!("/api/questions/{closed}/answer");
    let (code, value) = post(&world, &phone, &path, &json!({"option": "A"}));
    assert_eq!(code, "409", "{value}");
    let body = json!({"topics": [closed]});
    let (code, value) = post(&world, &phone, "/api/needs-you/dismiss", &body);
    assert_eq!((code.as_str(), &value["dismissed"]), ("200", &json!(0)));
    assert_eq!(replies(&world, closed), before);

    let plain = root(&world, "switchyard", "owner", PostKind::Post, "Backups.");
    let (code, value) = close(&world, &phone, plain, &note);
    assert_eq!(code, "404", "{value}");
}

#[test]
fn a_note_that_cannot_be_written_leaves_the_question_open() {
    let (world, phone) = enrolled_with("close-half", false);
    let question = ask(&world, &asks(false, true));
    let body = json!({"text": "Neither.", "files": [9999]});
    let (code, value) = close(&world, &phone, question, &body);
    assert_ne!(code, "200", "{value}");
    assert!(world.store.topic(question).unwrap().open);
    assert_eq!(replies(&world, question), 0);
}

#[test]
fn a_stopped_ticket_stays_stopped() {
    let (world, phone) = enrolled_with("close-stopped", false);
    let stopped = ticket(&world, "o/r", "Fix it", "", None);
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world
        .store
        .append_event(stopped, "parked", &payload)
        .unwrap();
    let question = world
        .store
        .new_post(&NewPost {
            sender: "switchyard".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(stopped),
            reply_to: None,
            body: asks(false, true),
        })
        .unwrap()
        .id;
    let before = (
        world.store.parked(stopped).unwrap(),
        world.store.open_park(stopped).unwrap(),
        world.store.events(stopped).unwrap().len(),
    );
    assert!(before.0);
    let (code, value) = close(&world, &phone, question, &json!({"text": "Do neither."}));
    assert_eq!(code, "200", "{value}");
    let after = (
        world.store.parked(stopped).unwrap(),
        world.store.open_park(stopped).unwrap(),
        world.store.events(stopped).unwrap().len(),
    );
    assert_eq!(after, before);
}
