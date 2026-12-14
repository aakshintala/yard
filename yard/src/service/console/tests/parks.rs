//! The owner ends or moves a park through a socket (console-api.md ticket
//! 10): `POST /api/tickets/{id}/unpark` and `/park-move`, both signed.

use super::passkey::{Authenticator, enrolled, request, sign};
use super::*;
use crate::store::testing::ticket;
use crate::store::{DecisionKind, NewPost, PostKind};

/// A ticket parked on `ci_failed`, blocked on `blocked_by`.
fn parked(world: &World, blocked_by: &[TicketId]) -> TicketId {
    let id = ticket(&world.store, "one", blocked_by).id;
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world.store.append_event(id, "parked", &payload).unwrap();
    id
}

fn names(world: &World, id: TicketId) -> Vec<String> {
    let events = world.store.events(id).unwrap();
    events.into_iter().map(|event| event.name).collect()
}

/// `body` sent to `path` with a fresh assertion over it: the status and
/// the reply.
fn signed(world: &World, phone: &Authenticator, path: &str, body: &str) -> (String, Value) {
    let assertion = sign(world.addr, phone, path, body);
    sent(world, phone, path, body, Some(&assertion))
}

fn sent(
    world: &World,
    phone: &Authenticator,
    path: &str,
    body: &str,
    assertion: Option<&str>,
) -> (String, Value) {
    let s = Some(phone.session.as_str());
    let answer = request(world.addr, s, "POST", path, body, assertion);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

#[test]
fn a_signed_unpark_unparks_by_the_owner_and_closes_the_park_topic() {
    let (world, phone) = enrolled("p-unpark");
    let id = parked(&world, &[]);
    let topic = world.store.open_park(id).unwrap().unwrap();
    let (status, value) = signed(&world, &phone, &format!("/api/tickets/{id}/unpark"), "{}");
    assert_eq!(status, "200", "{value}");
    let events = world.store.events(id).unwrap();
    let last = events.last().unwrap();
    assert_eq!(
        (last.name.as_str(), &last.payload["by"]),
        ("unparked", &json!("owner"))
    );
    assert!(!world.store.topic(topic.id).unwrap().open);
    assert!(world.store.decisions(id).unwrap().is_empty());
}

#[test]
fn an_unpark_with_a_note_records_it_as_the_owners_decision() {
    let (world, phone) = enrolled("p-unpark-note");
    let id = parked(&world, &[]);
    let body = r#"{"note": "  The red check is flaky; run it again.  "}"#;
    let (status, value) = signed(&world, &phone, &format!("/api/tickets/{id}/unpark"), body);
    assert_eq!(status, "200", "{value}");
    let decisions = world.store.decisions(id).unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].kind, DecisionKind::Owner);
    assert_eq!(decisions[0].decided_by.as_deref(), Some("owner"));
    assert_eq!(decisions[0].text, "The red check is flaky; run it again.");
    let events = world.store.events(id).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "unparked");
    assert_eq!(last.payload["ruling"], decisions[0].name());
}

#[test]
fn a_signed_park_move_hands_the_park_to_the_role() {
    let (world, phone) = enrolled("p-move");
    let id = parked(&world, &[]);
    let body = r#"{"to": "surveyor", "why": "Is the ticket still wanted?"}"#;
    let (status, value) = signed(
        &world,
        &phone,
        &format!("/api/tickets/{id}/park-move"),
        body,
    );
    assert_eq!(status, "200", "{value}");
    let events = world.store.events(id).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "park.moved");
    assert_eq!(last.payload["to"], "surveyor");
    assert_eq!(last.payload["by"], "owner");
    assert_eq!(
        world.store.open_park(id).unwrap().unwrap().addressee,
        "surveyor"
    );
}

#[test]
fn each_write_without_an_assertion_is_refused_and_writes_nothing() {
    let (world, phone) = enrolled("p-unsigned");
    let id = parked(&world, &[]);
    let before = names(&world, id);
    for (path, body) in [
        (format!("/api/tickets/{id}/unpark"), "{}"),
        (format!("/api/tickets/{id}/unpark"), r#"{"note": "go on"}"#),
        (
            format!("/api/tickets/{id}/park-move"),
            r#"{"to": "surveyor", "why": "yours"}"#,
        ),
    ] {
        let (status, value) = sent(&world, &phone, &path, body, None);
        assert_eq!(status, "401", "{path}: {value}");
        assert_eq!(value["error"], "assertion_required", "{value}");
        // An assertion over another body is no assertion for this one.
        let other = sign(world.addr, &phone, &path, r#"{"note": "other"}"#);
        let (status, value) = sent(&world, &phone, &path, body, Some(&other));
        assert_eq!(status, "401", "{path}: {value}");
    }
    assert_eq!(names(&world, id), before, "nothing written");
    assert!(world.store.decisions(id).unwrap().is_empty());
}

#[test]
fn an_unpark_of_a_ticket_that_is_not_parked_is_409() {
    let (world, phone) = enrolled("p-not-parked");
    let id = ticket(&world.store, "one", &[]).id;
    let (status, value) = signed(&world, &phone, &format!("/api/tickets/{id}/unpark"), "{}");
    assert_eq!(status, "409", "{value}");
    // Unparked once, it is not parked the second time.
    let id = parked(&world, &[]);
    let path = format!("/api/tickets/{id}/unpark");
    assert_eq!(signed(&world, &phone, &path, "{}").0, "200");
    let (status, value) = signed(&world, &phone, &path, r#"{"note": "again"}"#);
    assert_eq!(status, "409", "{value}");
    assert!(world.store.decisions(id).unwrap().is_empty());
}

#[test]
fn an_unpark_after_a_park_move_succeeds() {
    let (world, phone) = enrolled("p-after-move");
    let id = parked(&world, &[]);
    let body = r#"{"to": "surveyor", "why": "yours"}"#;
    assert_eq!(
        signed(
            &world,
            &phone,
            &format!("/api/tickets/{id}/park-move"),
            body
        )
        .0,
        "200"
    );
    assert_eq!(names(&world, id).last().unwrap(), "park.moved");
    let (status, value) = signed(&world, &phone, &format!("/api/tickets/{id}/unpark"), "{}");
    assert_eq!(status, "200", "{value}");
    assert_eq!(names(&world, id).last().unwrap(), "unparked");
}

#[test]
fn a_park_move_is_refused_with_the_status_the_table_names() {
    let (world, phone) = enrolled("p-move-refused");
    let id = parked(&world, &[]);
    let path = format!("/api/tickets/{id}/park-move");
    let before = names(&world, id);
    for (body, want) in [
        (r#"{"to": "surveyor", "why": "  "}"#, "400"),
        (r#"{"to": "surveyor"}"#, "400"),
        (r#"{"to": "nobody", "why": "yours"}"#, "404"),
    ] {
        let (status, value) = signed(&world, &phone, &path, body);
        assert_eq!(status, want, "{body}: {value}");
        assert_eq!(value["ok"], false);
    }
    assert_eq!(names(&world, id), before, "nothing written");
    let free = ticket(&world.store, "two", &[]).id;
    let path = format!("/api/tickets/{free}/park-move");
    let (status, value) = signed(
        &world,
        &phone,
        &path,
        r#"{"to": "surveyor", "why": "yours"}"#,
    );
    assert_eq!(status, "409", "{value}");
    let path = "/api/tickets/t-999/park-move";
    let (status, value) = signed(
        &world,
        &phone,
        path,
        r#"{"to": "surveyor", "why": "yours"}"#,
    );
    assert_eq!(status, "404", "{value}");
}

#[test]
fn an_unpark_while_a_blocker_is_open_asks_to_confirm_and_consumes_its_challenge() {
    let (world, phone) = enrolled("p-confirm");
    let blocker = ticket(&world.store, "blocker", &[]).id;
    let id = parked(&world, &[blocker]);
    let path = format!("/api/tickets/{id}/unpark");
    let assertion = sign(world.addr, &phone, &path, "{}");
    let (status, value) = sent(&world, &phone, &path, "{}", Some(&assertion));
    assert_eq!(status, "409", "{value}");
    assert_eq!(value["error"], "confirm");
    let detail = value["detail"].as_array().expect("detail is an array");
    assert_eq!(detail.len(), 1);
    assert!(
        detail[0].as_str().unwrap().contains(&blocker.to_string()),
        "{value}"
    );
    assert_eq!(names(&world, id).last().unwrap(), "parked");
    // The 409 consumed the challenge: the same assertion is refused.
    let (status, value) = sent(&world, &phone, &path, "{}", Some(&assertion));
    assert_eq!(status, "401", "{value}");
    // A new challenge with `confirm` unparks.
    let (status, value) = signed(&world, &phone, &path, r#"{"confirm": true}"#);
    assert_eq!(status, "200", "{value}");
    assert_eq!(names(&world, id).last().unwrap(), "unparked");
}

#[test]
fn a_press_on_a_park_topic_that_is_no_longer_open_is_409_and_writes_nothing() {
    let (world, phone) = enrolled("p-stale-topic");
    let id = parked(&world, &[]);
    let shown = world.store.open_park(id).unwrap().unwrap();
    // Another actor moves the park: a new topic opens, the shown one closes.
    world
        .store
        .move_park(id, "flywheel", "surveyor", "yours now", || Ok(()))
        .unwrap();
    let current = world.store.open_park(id).unwrap().unwrap();
    assert_ne!(current.id, shown.id);
    let before = names(&world, id);
    let unpark = format!("/api/tickets/{id}/unpark");
    let body = format!(r#"{{"topic": {}}}"#, shown.id);
    let (status, value) = signed(&world, &phone, &unpark, &body);
    assert_eq!(status, "409", "{value}");
    let path = format!("/api/tickets/{id}/park-move");
    let body = format!(
        r#"{{"to": "surveyor", "why": "mine", "topic": {}}}"#,
        shown.id
    );
    let (status, value) = signed(&world, &phone, &path, &body);
    assert_eq!(status, "409", "{value}");
    assert_eq!(names(&world, id), before, "nothing written");
    assert_eq!(world.store.open_park(id).unwrap().unwrap().id, current.id);
    // The current topic is accepted.
    let body = format!(r#"{{"topic": {}}}"#, current.id);
    let (status, value) = signed(&world, &phone, &unpark, &body);
    assert_eq!(status, "200", "{value}");
}

/// A `ci_failed` park a role has taken puts nothing in front of the owner:
/// no entry or alert in `GET /api/needs-you`, nothing added to
/// `GET /api/nav`'s `needs_you`; the park still shows in System.
#[test]
fn a_role_taken_ci_failed_park_shows_the_owner_nothing() {
    let world = world("ci-failed-no-owner", Duration::from_secs(5));
    let read =
        |path: &str| -> Value { serde_json::from_str(body(&get(world.addr, path))).unwrap() };
    let before = read("/api/nav")["needs_you"].clone();
    let id = parked(&world, &[]);
    world
        .store
        .move_park(id, "surveyor", "flywheel", "yours", || Ok(()))
        .unwrap();
    let needs = read("/api/needs-you");
    assert_eq!(needs["topics"], json!([]), "{needs}");
    assert_eq!(needs["alerts"], json!([]), "{needs}");
    assert_eq!(read("/api/nav")["needs_you"], before);
    let system = read("/api/system").to_string();
    assert!(system.contains(&id.to_string()), "{system}");
}

/// A park thread says what the owner's park bar offers (t-618): `plain`
/// for most parks, `push` for a `workflow_edit` park on a held push.
#[test]
fn a_park_thread_says_what_the_owners_park_bar_offers() {
    let world = world("park-offer", Duration::from_secs(5));
    let read =
        |path: &str| -> Value { serde_json::from_str(body(&get(world.addr, path))).unwrap() };
    let plain = parked(&world, &[]);
    let root = world.store.open_park(plain).unwrap().unwrap().id;
    assert_eq!(read(&format!("/api/topics/{root}"))["park_offer"], "plain");
    let held = ticket(&world.store, "two", &[]).id;
    let push = json!({"commit": "c1", "branch": "b", "remote": "c0"});
    world.store.append_event(held, "push.held", &push).unwrap();
    let payload = json!({"step": "push", "reason": "workflow_edit", "seen": "ci.yml", "logs": []});
    world.store.append_event(held, "parked", &payload).unwrap();
    let root = world.store.open_park(held).unwrap().unwrap().id;
    assert_eq!(read(&format!("/api/topics/{root}"))["park_offer"], "push");
}

/// A stale-park alert leaves Needs you, and `nav.needs_you` drops it, once
/// `end` ends its park or the taker acts (t-758). `end` runs on a ticket
/// parked to flywheel whose alert has fired.
fn stale_alert_leaves_needs_you(name: &str, end: impl FnOnce(&World, TicketId, i64)) {
    let world = world(name, Duration::from_secs(5));
    let read =
        |path: &str| -> Value { serde_json::from_str(body(&get(world.addr, path))).unwrap() };
    let id = parked(&world, &[]);
    let topic = world.store.open_park(id).unwrap().unwrap().id;
    world.clock.advance(Duration::from_secs(30 * 60));
    assert_eq!(world.store.alert_stale_parks(4, 30).unwrap().len(), 1);
    let needs = read("/api/needs-you");
    assert_eq!(needs["topics"][0]["kind"], "alert", "{needs}");
    let before = read("/api/nav")["needs_you"].clone();
    end(&world, id, topic);
    world.store.alert_stale_parks(4, 30).unwrap();
    let needs = read("/api/needs-you");
    assert_eq!(needs["topics"], json!([]), "{needs}");
    assert_eq!(needs["alerts"], json!([]), "{needs}");
    let after = read("/api/nav")["needs_you"].clone();
    assert_ne!(after, before, "nav.needs_you drops the alert");
}

#[test]
fn an_unparked_tickets_stale_alert_leaves_needs_you() {
    stale_alert_leaves_needs_you("stale-unparked", |world, id, _| {
        world.store.unpark(id, "flywheel", || Ok(())).unwrap();
    });
}

/// `yard settle` releases a park by appending `unparked`.
#[test]
fn a_settled_parks_stale_alert_leaves_needs_you() {
    stale_alert_leaves_needs_you("stale-settled", |world, id, _| {
        let payload = json!({"by": "flywheel", "settled": true});
        world.store.append_event(id, "unparked", &payload).unwrap();
    });
}

#[test]
fn a_moved_parks_stale_alert_leaves_needs_you() {
    stale_alert_leaves_needs_you("stale-moved", |world, id, _| {
        let moved = world
            .store
            .move_park(id, "surveyor", "flywheel", "a call", || Ok(()));
        moved.unwrap();
    });
}

#[test]
fn a_closed_tickets_stale_alert_leaves_needs_you() {
    stale_alert_leaves_needs_you("stale-closed", |world, id, _| {
        world.store.close_ticket(id).unwrap();
    });
}

#[test]
fn a_takers_event_resolves_the_stale_alert_in_needs_you() {
    stale_alert_leaves_needs_you("stale-acted", |world, id, _| {
        let note = json!({"by": "flywheel"});
        world.store.append_event(id, "note", &note).unwrap();
    });
}

#[test]
fn a_takers_post_in_the_park_topic_resolves_the_stale_alert_in_needs_you() {
    stale_alert_leaves_needs_you("stale-posted", |world, id, topic| {
        let post = NewPost {
            sender: "flywheel".into(),
            addressee: None,
            kind: PostKind::Reply,
            ticket: Some(id),
            reply_to: Some(topic),
            body: "looking at the log".into(),
        };
        world.store.new_post(&post).unwrap();
    });
}
