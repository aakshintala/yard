//! `POST /api/tickets/{id}/comments` through a socket (console-api.md,
//! Comments on a ticket; t-2130).

use serde_json::{Value, json};

use super::passkey::{Authenticator, enrolled_in, request};
use super::threads::{ok, refused, reply};
use super::tickets::{json_of, ticket};
use super::*;
use crate::store::TicketState;

const ROLE: &str = "charter = \"charter.md\"\n\
    model = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n\
    max_tokens_per_day = 1000000\n";

/// A console over roles yard starts, `example/widgets`'s being flywheel,
/// with the owner signed in.
fn console(name: &str) -> (World, Authenticator) {
    let world = world_with_signed_writes(name, false);
    let mut config = (*world.live.get()).clone();
    let role: crate::config::Role = toml::from_str(ROLE).unwrap();
    config.roles = Some(
        ["surveyor", "flywheel"]
            .map(|name| (name.to_string(), role.clone()))
            .into(),
    );
    world.live.replace(config, world.live.file());
    enrolled_in(world)
}

fn widgets(world: &World) -> TicketId {
    ticket(world, "example/widgets", "Carries things", "", None)
}

fn path(id: TicketId) -> String {
    format!("/api/tickets/{id}/comments")
}

fn comment(world: &World, phone: &Authenticator, id: TicketId, text: &str) -> Value {
    ok(world, phone, &path(id), json!({"text": text}))
}

fn read(world: &World, id: TicketId) -> Value {
    json_of(world, &format!("/api/tickets/{id}"))["comments"].clone()
}

/// The roles with an activation, with the ticket each is for.
fn started(world: &World) -> Vec<(String, Option<TicketId>)> {
    let all = world.store.activations(None, None).unwrap();
    all.into_iter().map(|a| (a.role, a.ticket)).collect()
}

#[test]
fn the_first_comment_opens_a_direct_thread_and_starts_the_repos_role() {
    let (world, phone) = console("comment-first");
    let id = widgets(&world);
    assert_eq!(
        read(&world, id),
        json!({"topic": null, "to": "flywheel", "count": 0})
    );
    let first_file =
        super::files::uploaded(&world, &phone.session, "first.txt", b"First attachment");
    let later_file =
        super::files::uploaded(&world, &phone.session, "later.txt", b"Later attachment");
    let sent = ok(
        &world,
        &phone,
        &path(id),
        json!({
            "text": "Why this?", "model": "sonnet", "effort": "high", "files": [first_file]
        }),
    );
    let root = sent["topic"].as_i64().unwrap();
    assert_eq!(
        world.store.thread_pick(root).unwrap(),
        ("sonnet".into(), "high".into())
    );
    ok(
        &world,
        &phone,
        &path(id),
        json!({
            "text": "Use less effort.", "model": "haiku", "effort": "low", "files": [later_file]
        }),
    );
    assert_eq!(
        world.store.thread_pick(root).unwrap(),
        ("haiku".into(), "low".into())
    );
    comment(&world, &phone, id, "Older app.");
    assert_eq!(
        world.store.thread_pick(root).unwrap(),
        ("haiku".into(), "low".into())
    );
    assert_eq!(
        sent,
        json!({"ok": true, "text": "Reply sent to flywheel", "topic": root, "post": root})
    );
    let post = world.store.post(root).unwrap();
    assert_eq!(
        (post.sender.as_str(), post.addressee.as_str(), post.ticket),
        ("owner", "flywheel", Some(id))
    );
    let thread = json_of(&world, &format!("/api/topics/{root}"));
    assert_eq!(thread["direct_role"], "flywheel", "{thread}");
    assert_eq!(thread["posts"][0]["files"][0]["id"], first_file);
    assert_eq!(thread["posts"][1]["files"][0]["id"], later_file);
    assert_eq!(
        world.store.stored_title(root).unwrap(),
        format!("{id}: Carries things")
    );
    assert_eq!(started(&world), [("flywheel".to_string(), Some(id))]);
    assert_eq!(
        read(&world, id),
        json!({"topic": root, "to": "flywheel", "count": 3})
    );
}

#[test]
fn a_second_comment_and_the_roles_reply_land_in_the_same_thread() {
    let (world, phone) = console("comment-second");
    let id = widgets(&world);
    let root = comment(&world, &phone, id, "One.")["topic"]
        .as_i64()
        .unwrap();
    let answer = reply(&world, "flywheel", root, "Because.");
    let second = comment(&world, &phone, id, "Two.");
    assert_eq!(second["topic"], root, "{second}");
    let post = world.store.post(second["post"].as_i64().unwrap()).unwrap();
    assert_eq!(
        (post.topic, post.addressee.as_str()),
        (Some(root), "flywheel")
    );
    assert_eq!(world.store.post(answer).unwrap().addressee, "owner");
    assert_eq!(
        read(&world, id),
        json!({"topic": root, "to": "flywheel", "count": 3})
    );
    let threads = json_of(&world, &format!("/api/tickets/{id}"))["threads"].clone();
    assert_eq!(threads.as_array().unwrap().len(), 1, "{threads}");
    // A comment written against a stale read of the thread.
    let stale = json!({"text": "Three.", "seen": root});
    refused(&world, &phone, &path(id), stale, "409");
}

#[test]
fn two_first_comments_at_once_make_one_thread() {
    let (world, phone) = console("comment-race");
    let id = widgets(&world);
    let send = || {
        let body = json!({"text": "Me first."}).to_string();
        let answer = request(
            world.addr,
            Some(&phone.session),
            "POST",
            &path(id),
            &body,
            None,
        );
        serde_json::from_str::<Value>(super::body(&answer)).unwrap()
    };
    let (addr, session, target) = (world.addr, phone.session.clone(), path(id));
    let other = std::thread::spawn(move || {
        let body = json!({"text": "No, me."}).to_string();
        let answer = request(addr, Some(&session), "POST", &target, &body, None);
        serde_json::from_str::<Value>(super::body(&answer)).unwrap()
    });
    let (one, two) = (send(), other.join().unwrap());
    assert_eq!(one["topic"], two["topic"], "{one} {two}");
    assert_eq!(read(&world, id)["count"], 2);
}

#[test]
fn a_comment_on_a_parked_or_closed_ticket_leaves_it_as_it_was() {
    let (world, phone) = console("comment-states");
    let parked = widgets(&world);
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world
        .store
        .append_event(parked, "parked", &payload)
        .unwrap();
    let closed = widgets(&world);
    world.store.close_ticket(closed).unwrap();
    for id in [parked, closed] {
        let events = world.store.events(id).unwrap().len();
        let park = world.store.open_park(id).unwrap().is_some();
        let state = world.store.ticket(id).unwrap().state;
        comment(&world, &phone, id, "A word.");
        assert_eq!(world.store.events(id).unwrap().len(), events);
        assert_eq!(world.store.open_park(id).unwrap().is_some(), park);
        assert_eq!(world.store.ticket(id).unwrap().state, state);
        assert!(world.store.decisions(id).unwrap().is_empty());
    }
    assert!(world.store.open_park(parked).unwrap().is_some());
    assert_eq!(
        world.store.ticket(closed).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_refused_comment_writes_nothing() {
    let (world, phone) = console("comment-refused");
    let id = widgets(&world);
    refused(&world, &phone, &path(id), json!({"text": "  "}), "400");
    for picks in [
        json!({"text": "Hello.", "model": "unknown"}),
        json!({"text": "Hello.", "effort": "unknown"}),
    ] {
        refused(&world, &phone, &path(id), picks, "400");
    }
    let body = json!({"text": "Hello."}).to_string();
    let answer = request(world.addr, None, "POST", &path(id), &body, None);
    assert_eq!(status(&answer), "401", "{answer}");
    let other = ticket(&world, "example/yard", "Elsewhere", "", None);
    refused(&world, &phone, &path(other), json!({"text": "Hi."}), "409");
    assert_eq!(
        read(&world, other),
        json!({"topic": null, "to": null, "count": 0})
    );
    for id in [id, other] {
        assert_eq!(world.store.comment_thread(id).unwrap(), None);
        assert!(world.store.topics_naming(id).unwrap().is_empty());
    }
}

#[test]
fn a_changed_repo_role_takes_the_next_comment_in_the_same_thread() {
    let (world, phone) = console("comment-role");
    let id = widgets(&world);
    let root = comment(&world, &phone, id, "One.")["topic"]
        .as_i64()
        .unwrap();
    let mut config = (*world.live.get()).clone();
    config.repos.get_mut("example/widgets").unwrap().role = Some("surveyor".to_string());
    world.live.replace(config, world.live.file());
    let second = comment(&world, &phone, id, "Two.");
    assert_eq!(second["topic"], root, "{second}");
    let post = world.store.post(second["post"].as_i64().unwrap()).unwrap();
    assert_eq!(post.addressee, "surveyor");
    let mut subscribers = world.store.subscribers(root).unwrap();
    subscribers.sort();
    assert_eq!(subscribers, ["owner", "surveyor"]);
    assert!(started(&world).contains(&("surveyor".to_string(), Some(id))));
    let thread = json_of(&world, &format!("/api/topics/{root}"));
    assert_eq!(thread["direct_role"], "surveyor", "{thread}");
    assert_eq!(read(&world, id)["to"], "surveyor");
}
