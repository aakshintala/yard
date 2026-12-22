//! `direct[].state` of `GET /api/nav`: the dot on a role's picture (t-1376).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::nav;
use crate::ports::clock::fake::FakeClock;
use crate::store::{Activating, Ended, Exit, Started, Store, Subject};

const ROLES: [&str; 3] = ["flywheel", "switchyard", "design"];
/// The roles run as jobs: `design` is not one.
const JOBS: [&str; 2] = ["flywheel", "switchyard"];

fn store() -> (Store, Arc<FakeClock>) {
    let (store, clock) = crate::store::testing::store();
    let mut routing = crate::store::testing::routing();
    for role in JOBS {
        routing.activating.insert(
            role.to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 3,
                max_minutes: 30,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
    }
    (store.with_routing(routing), clock)
}

fn states(store: &Store) -> Value {
    let reply = nav(store, &ROLES, &JOBS, false).unwrap();
    reply["direct"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["state"].clone())
        .collect()
}

fn flywheel(store: &Store) -> Value {
    states(store)[0].clone()
}

/// A queued job of flywheel on its own `post:<n>` subject.
fn queue(store: &Store, n: i64) -> i64 {
    let subject = Subject::parse(&format!("post:{n}")).unwrap();
    store
        .start_activation("flywheel", subject, "owner")
        .unwrap()
        .id
}

fn start(store: &Store, id: i64) {
    let started = Started {
        key: format!("A-{id}"),
        ..Started::default()
    };
    store.mark_running(id, &started).unwrap();
}

fn end(store: &Store, id: i64, exit: Exit) {
    store.end_activation(id, exit, &Ended::default()).unwrap();
}

/// A store whose flywheel jobs can name posts 1 to 3.
fn with_posts() -> (Store, Arc<FakeClock>) {
    let (store, clock) = store();
    for _ in 0..3 {
        store
            .new_post(&crate::store::NewPost {
                sender: "owner".into(),
                addressee: Some("design".into()),
                kind: crate::store::PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Look.".into(),
            })
            .unwrap();
    }
    (store, clock)
}

#[test]
fn a_role_with_no_job_is_idle_and_one_not_run_as_jobs_has_no_state() {
    let (store, _) = with_posts();
    assert_eq!(states(&store), json!(["idle", "idle", null]));
}

#[test]
fn a_running_job_is_working_whatever_failed_or_waits() {
    let (store, clock) = with_posts();
    let (first, second) = (queue(&store, 1), queue(&store, 2));
    queue(&store, 3);
    start(&store, first);
    start(&store, second);
    assert_eq!(states(&store), json!(["working", "idle", null]));
    clock.advance(Duration::from_secs(3600));
    end(&store, second, Exit::Timeout);
    assert_eq!(flywheel(&store), "working");
}

#[test]
fn a_newest_end_that_failed_or_timed_out_is_stuck() {
    for exit in [Exit::Job { succeeded: false }, Exit::Timeout] {
        let (store, clock) = with_posts();
        let job = queue(&store, 1);
        start(&store, job);
        end(&store, job, exit);
        assert_eq!(flywheel(&store), "stuck", "{exit:?}");
        // A job that ends after it, and not badly, clears it.
        clock.advance(Duration::from_secs(1));
        let next = queue(&store, 2);
        start(&store, next);
        assert_eq!(flywheel(&store), "working");
        end(&store, next, Exit::Stopped);
        assert_eq!(flywheel(&store), "idle");
    }
}

#[test]
fn the_newest_end_is_by_when_it_ended_not_when_it_was_queued() {
    let (store, clock) = with_posts();
    let (first, second) = (queue(&store, 1), queue(&store, 2));
    start(&store, first);
    start(&store, second);
    end(&store, second, Exit::Stopped);
    clock.advance(Duration::from_secs(1));
    end(&store, first, Exit::Timeout);
    assert_eq!(flywheel(&store), "stuck");
}

#[test]
fn a_job_queued_over_ten_minutes_with_none_running_is_stuck() {
    let (store, clock) = with_posts();
    queue(&store, 1);
    clock.advance(Duration::from_secs(600));
    assert_eq!(flywheel(&store), "idle");
    clock.advance(Duration::from_millis(1));
    assert_eq!(flywheel(&store), "stuck");
    let other = queue(&store, 2);
    start(&store, other);
    assert_eq!(flywheel(&store), "working");
}
