//! `yard job stop --until` (`docs/design/parks.md`, section 2, "A stop can
//! say when to unpark").

use crate::StoreConfig;
use std::time::Duration;

use super::*;
use crate::conductor::ParkReason;
use crate::dispatcher::park_here;
use crate::ports::job_runner::JobKind;
use crate::store::{NewPost, PostKind};

/// A world where `surveyor` takes a stopped park, with one claimed ticket
/// running a build.
pub(super) fn stoppable(name: &str) -> (deploy_tests::World, TicketId) {
    let mut world = deploy_tests::world(&format!("until-{name}"));
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let mut config = (*world.server.config.get()).clone();
    let role: crate::config::Role = toml::from_str(
        "parks = [\"stopped\"]\ncharter = \"charter.md\"\n\
         model = { model = \"model-a\", family = \"family-a\" }\n",
    )
    .unwrap();
    let roles = config.roles.get_or_insert_default();
    roles.insert("surveyor".to_string(), role.clone());
    // A second role, to move a park to.
    let mut other = role;
    other.parks = Vec::new();
    roles.insert("designer".to_string(), other);
    world.server.config = config.into();
    let ticket = running(&world, "one");
    (world, ticket)
}

pub(super) fn running(world: &deploy_tests::World, title: &str) -> TicketId {
    let store = &world.store;
    let ticket = crate::store::testing::ticket(store, title, &[]).id;
    let run = store.start_run(ticket, "test-host").unwrap();
    store.new_job(run, ticket, JobKind::Build).unwrap();
    store
        .claim(ticket, "lane", Duration::from_secs(60))
        .unwrap();
    ticket
}

/// A post by `surveyor`, or `yardd` for an alert: a question to the owner, a
/// reply to its thread, any other to `designer`.
pub(super) fn post(
    store: &Store,
    kind: PostKind,
    on: Option<TicketId>,
    reply_to: Option<i64>,
) -> i64 {
    let (sender, to) = match kind {
        PostKind::Question => ("surveyor", "owner"),
        PostKind::Alert => ("yardd", "designer"),
        _ => ("surveyor", "designer"),
    };
    let new = NewPost {
        sender: sender.to_string(),
        addressee: reply_to.is_none().then(|| to.to_string()),
        kind,
        ticket: on,
        reply_to,
        body: "words".to_string(),
    };
    store.new_post(&new).unwrap().id
}

/// The store as yardd opens it: a new one is what a restart reads.
pub(super) fn reopened(world: &deploy_tests::World) -> Store {
    Store::open_configured(&world.server.config.get(), world.server.clock.clone()).unwrap()
}

pub(super) fn surveyor() -> actor::Actor {
    actor::Actor::Identity("role:surveyor".to_string())
}

/// `surveyor` stops `ticket` with `--until`, and the pass parks it.
fn stop_until(world: &deploy_tests::World, ticket: TicketId, until: &str) -> String {
    let id = ticket.to_string();
    let out = world
        .send_as(
            surveyor(),
            &["job", "stop", &id, "--why", "drain", "--until", until],
        )
        .unwrap();
    let store = reopened(world);
    park_here(&store, ticket, ParkReason::Stopped, "stopped".to_string()).unwrap();
    out.text
}

fn settle(store: &Store) {
    store.settle_untils(&["lane-b".to_string()]).unwrap();
}

pub(super) fn runs_of_surveyor(store: &Store, ticket: TicketId) -> usize {
    let runs = store.activations(Some("surveyor"), None).unwrap();
    runs.iter().filter(|run| run.ticket == Some(ticket)).count()
}

pub(super) fn park_another(store: &Store, ticket: TicketId) {
    park_here(store, ticket, ParkReason::JobFailed, "red".to_string()).unwrap();
}

#[test]
fn a_fired_until_unparks_the_stop_with_no_run_after_a_restart() {
    let (world, ticket) = stoppable("fires");
    let other = running(&world, "two");
    let until = format!("ticket:{other}:parked");
    let said = stop_until(&world, ticket, &until);
    assert!(
        said.contains(&format!("{ticket} unparks when {until}")),
        "{said}"
    );

    let store = reopened(&world);
    settle(&store);
    assert_eq!(store.pending_until(ticket).unwrap(), Some(until.clone()));
    let status = world.send(&["status"]).unwrap().text;
    assert!(
        status.contains(&format!("\tunparks when {until}")),
        "{status}"
    );
    let shown = world
        .send(&["ticket", "show", &ticket.to_string()])
        .unwrap()
        .text;
    assert!(shown.contains(&format!("unparks when {until}")), "{shown}");

    park_another(&store, other);
    let store = reopened(&world);
    settle(&store);
    let last = store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, "unparked");
    assert_eq!(last.payload["by"], "yardd");
    assert_eq!(last.payload["ruling"], format!("{until} fired"));
    assert_eq!(store.pending_until(ticket).unwrap(), None);
    assert!(store.open_park(ticket).unwrap().is_none());
    assert_eq!(runs_of_surveyor(&store, ticket), 0);
}

#[test]
fn a_non_takers_stop_starts_the_taker_and_still_unparks() {
    let (world, ticket) = stoppable("other-stopper");
    let id = ticket.to_string();
    let args = [
        "job",
        "stop",
        &id,
        "--why",
        "drain",
        "--until",
        "host:lane-b:free",
    ];
    let flywheel = actor::Actor::Identity("role:flywheel".to_string());
    world.send_as(flywheel, &args).unwrap();
    let store = reopened(&world);
    park_here(&store, ticket, ParkReason::Stopped, "stopped".to_string()).unwrap();
    assert_eq!(runs_of_surveyor(&store, ticket), 1);
    store.fire_host_free("lane-b").unwrap();
    settle(&store);
    assert_eq!(
        store.events(ticket).unwrap().pop().unwrap().name,
        "unparked"
    );
}

#[test]
fn a_trigger_that_can_no_longer_fire_starts_the_taker() {
    let (world, ticket) = stoppable("never");
    let other = running(&world, "two");
    stop_until(&world, ticket, &format!("ticket:{other}:merged"));
    let store = reopened(&world);
    assert_eq!(runs_of_surveyor(&store, ticket), 0);
    let dropped = crate::store::testing::ticket(&store, "unstarted", &[]).id;
    let removed = running(&world, "three");
    stop_until(&world, removed, "host:lane-b:free");
    // The host leaves the config.
    store.settle_untils(&[]).unwrap();
    assert_eq!(store.pending_until(removed).unwrap(), None);
    assert_eq!(runs_of_surveyor(&store, removed), 1);
    assert_eq!(store.events(removed).unwrap().pop().unwrap().name, "parked");

    let waits = running(&world, "four");
    stop_until(&world, waits, &format!("ticket:{dropped}:merged"));
    store
        .close_or_request(
            dropped,
            None,
            "close.requested",
            &serde_json::json!({"by": "owner", "reason": "not wanted"}),
            || Ok(()),
        )
        .unwrap();
    settle(&store);
    assert_eq!(store.pending_until(waits).unwrap(), None);
    assert_eq!(runs_of_surveyor(&store, waits), 1);
}

#[test]
fn a_refused_until_stops_nothing() {
    let (world, ticket) = stoppable("refused");
    let closed = crate::store::testing::ticket(&world.store, "gone", &[]).id;
    world
        .store
        .close_or_request(
            closed,
            None,
            "close.requested",
            &serde_json::json!({"by": "owner", "reason": "not wanted"}),
            || Ok(()),
        )
        .unwrap();
    let id = ticket.to_string();
    let job = world.store.unfinished_jobs(ticket).unwrap()[0].id.0;
    let topic = post(&world.store, PostKind::Post, Some(ticket), None);
    world.store.subscribe_topic(topic, "flywheel").unwrap();
    let reply = post(&world.store, PostKind::Post, Some(ticket), Some(topic));
    let asked = post(&world.store, PostKind::Question, Some(ticket), None);
    let elsewhere = post(&world.store, PostKind::Post, None, None);
    for (until, why) in [
        (format!("ticket:{id}:merged"), "the ticket stopped"),
        (format!("job:{job}:ended"), "stopped"),
        ("job:9999:ended".to_string(), "can no longer happen"),
        (format!("ticket:{closed}:closed"), "has happened"),
        (format!("ticket:{closed}:merged"), "can no longer happen"),
        ("at:2000-01-01T00:00Z".to_string(), "has happened"),
        ("every:1h".to_string(), "one-shot"),
        ("post:due".to_string(), "due"),
        ("host:nowhere:free".to_string(), "lane-b"),
        ("whenever".to_string(), "whenever"),
        (format!("ticket:{id}:unparked"), "the ticket stopped"),
        (format!("topic:{topic}:closed"), "the ticket stopped"),
        (format!("topic:{reply}:closed"), "the ticket stopped"),
        (format!("question:{asked}:answered"), "the ticket stopped"),
        (format!("question:{elsewhere}:answered"), "not a question"),
        (format!("alert:{elsewhere}:resolved"), "not an alert"),
        (format!("ticket:{closed}:unparked"), "can no longer happen"),
    ] {
        let args = ["job", "stop", &id, "--why", "drain", "--until", &until];
        let error = world.send_as(surveyor(), &args).unwrap_err();
        assert!(format!("{error:?}").contains(why), "{until}: {error:?}");
    }
    let args = [
        "job",
        "stop",
        &id,
        "--why",
        "drain",
        "--until",
        "deploy:done",
    ];
    let error = world.send_as(actor::Actor::Admin, &args).unwrap_err();
    assert!(
        format!("{error:?}").contains("--until is for a role"),
        "{error:?}"
    );

    let store = reopened(&world);
    assert_eq!(store.unfinished_jobs(ticket).unwrap().len(), 1);
    assert!(
        store
            .events(ticket)
            .unwrap()
            .iter()
            .all(|e| e.name != "job.stopped")
    );
    assert_eq!(store.pending_until(ticket).unwrap(), None);
}

#[test]
fn a_later_stop_replaces_or_keeps_the_until_and_says_so() {
    let (world, ticket) = stoppable("again");
    stop_until(&world, ticket, "host:lane-b:free");
    let id = ticket.to_string();
    let kept = world
        .send_as(surveyor(), &["job", "stop", &id, "--why", "drain"])
        .unwrap()
        .text;
    assert!(
        kept.contains("still unparks when host:lane-b:free"),
        "{kept}"
    );
    let args = [
        "job",
        "stop",
        &id,
        "--why",
        "drain",
        "--until",
        "deploy:done",
    ];
    let replaced = world.send_as(surveyor(), &args).unwrap().text;
    assert!(
        replaced.contains("unparks when deploy:done, in place of host:lane-b:free"),
        "{replaced}"
    );
}

#[test]
fn a_move_drops_the_until_says_so_and_starts_the_new_taker() {
    let (world, ticket) = stoppable("moved");
    stop_until(&world, ticket, "host:lane-b:free");
    let id = ticket.to_string();
    let args = ["park", "move", &id, "--to", "designer", "--why", "yours"];
    let said = world.send_as(surveyor(), &args).unwrap().text;
    assert!(
        said.contains("`--until host:lane-b:free` is dropped"),
        "{said}"
    );
    let store = reopened(&world);
    assert_eq!(store.pending_until(ticket).unwrap(), None);
    let runs = store.activations(Some("designer"), None).unwrap();
    assert!(
        runs.iter().any(|run| run.ticket == Some(ticket)),
        "{runs:?}"
    );
}

#[test]
fn the_takers_action_first_drops_the_until() {
    let (world, ticket) = stoppable("acted");
    stop_until(&world, ticket, "host:lane-b:free");
    let id = ticket.to_string();
    world
        .send_as(surveyor(), &["unpark", &id, "--why", "now"])
        .unwrap();
    let store = reopened(&world);
    store.fire_host_free("lane-b").unwrap();
    settle(&store);
    assert_eq!(store.pending_until(ticket).unwrap(), None);
    let unparks = store.events(ticket).unwrap();
    assert_eq!(unparks.iter().filter(|e| e.name == "unparked").count(), 1);
}

#[test]
fn an_answer_an_unpark_and_a_resolved_alert_each_unpark_the_stop() {
    let (world, on_question) = stoppable("forms");
    let on_unpark = running(&world, "two");
    let on_alert = running(&world, "three");
    let other = running(&world, "four");
    let store = reopened(&world);
    let question = post(&store, PostKind::Question, None, None);
    let alert = post(&store, PostKind::Alert, None, None);
    park_another(&store, other);

    stop_until(
        &world,
        on_question,
        &format!("question:{question}:answered"),
    );
    stop_until(&world, on_unpark, &format!("ticket:{other}:unparked"));
    stop_until(&world, on_alert, &format!("alert:{alert}:resolved"));
    settle(&store);
    for ticket in [on_question, on_unpark, on_alert] {
        assert!(store.pending_until(ticket).unwrap().is_some(), "{ticket}");
    }

    let answer = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Answer,
        ticket: None,
        reply_to: Some(question),
        body: "Yes".to_string(),
    };
    store.new_post(&answer).unwrap();
    store
        .append_event(other, "unparked", &serde_json::json!({"by": "owner"}))
        .unwrap();
    store
        .resolve_topic(alert, "yardd", Some("cleared"))
        .unwrap();
    settle(&store);
    for ticket in [on_question, on_unpark, on_alert] {
        let last = store.events(ticket).unwrap().pop().unwrap();
        assert_eq!(last.name, "unparked", "{ticket}");
        assert_eq!(runs_of_surveyor(&store, ticket), 0);
    }
}

#[test]
fn a_question_resolved_with_no_answer_starts_the_taker() {
    let (world, ticket) = stoppable("withdrawn");
    let store = reopened(&world);
    let question = post(&store, PostKind::Question, None, None);
    stop_until(&world, ticket, &format!("question:{question}:answered"));
    store
        .resolve_topic(question, "yardd", Some("moot"))
        .unwrap();
    settle(&store);
    assert_eq!(store.pending_until(ticket).unwrap(), None);
    assert_eq!(runs_of_surveyor(&store, ticket), 1);
}
