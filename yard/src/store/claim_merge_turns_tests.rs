//! Merge-turn recovery through the store: a stopped visit must not block a repo.

use super::*;
use crate::store::testing::{store, ticket};
use crate::store::{Reason, Waiting};

/// Restarting the daemon must not let a later arrival overtake ready work.
#[test]
fn merge_visits_and_predecessors_survive_reopening_the_store() {
    let dir = crate::testing::temp_path("merge-queue-restart");
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let path = dir.join("yard.db");
    let first = Store::open(&path, clock.clone()).unwrap();
    let holder = ticket(&first, "holder", &[]).id;
    let older = ticket(&first, "older", &[]).id;
    let later = ticket(&first, "later", &[]).id;
    let repo = "example/widgets";
    let lease = Duration::from_secs(60);
    assert_eq!(
        first.take_merge_lock(repo, holder, "a", lease).unwrap(),
        None
    );
    assert_eq!(
        first.take_merge_lock(repo, older, "b", lease).unwrap(),
        Some(holder)
    );
    assert_eq!(
        first.take_merge_lock(repo, later, "c", lease).unwrap(),
        Some(holder)
    );
    let before = first.merge_predecessors(repo, later).unwrap();
    assert_eq!(
        before.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![holder, older]
    );
    assert!(first.merge_predecessors(repo, holder).unwrap().is_empty());
    drop(first);
    let reopened = Store::open(&path, clock).unwrap();
    assert_eq!(reopened.merge_predecessors(repo, later).unwrap(), before);
    reopened.release_merge_lock(repo, holder, "a").unwrap();
    assert_eq!(
        reopened.take_merge_lock(repo, later, "c", lease).unwrap(),
        Some(older)
    );
    assert_eq!(
        reopened.take_merge_lock(repo, older, "b", lease).unwrap(),
        None
    );
    reopened.release_merge_lock(repo, older, "b").unwrap();
    assert_eq!(
        reopened.take_merge_lock(repo, later, "c", lease).unwrap(),
        None
    );
    drop(reopened);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A disappeared lane must not stop every healthy lane in the repo, but a
/// reclaimed ticket keeps its original place among the eligible waiters.
#[test]
fn an_expired_waiter_is_skipped_until_its_lane_reclaims_it() {
    let (store, clock) = store();
    let lease = Duration::from_secs(60);
    let repo = "example/widgets";
    let holder = ticket(&store, "holder", &[]).id;
    let expired = ticket(&store, "expired", &[]).id;
    let healthy = ticket(&store, "healthy", &[]).id;
    let later = ticket(&store, "later", &[]).id;
    store.claim(expired, "disconnected", lease).unwrap();
    store.claim(healthy, "healthy", lease * 10).unwrap();
    store.claim(later, "later", lease * 10).unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, holder, "holder", lease)
            .unwrap(),
        None
    );
    for (id, lane) in [
        (expired, "disconnected"),
        (healthy, "healthy"),
        (later, "later"),
    ] {
        assert_eq!(
            store.take_merge_lock(repo, id, lane, lease).unwrap(),
            Some(holder)
        );
    }
    clock.advance(lease);
    assert_eq!(
        store.take_merge_lock(repo, later, "later", lease).unwrap(),
        Some(healthy)
    );
    assert_eq!(
        store
            .take_merge_lock(repo, healthy, "healthy", lease)
            .unwrap(),
        None
    );
    store.release_merge_lock(repo, healthy, "healthy").unwrap();
    // The expired row still exists: renewal as another claim must not move
    // this ticket behind the later waiter.
    store.claim(expired, "replacement", lease).unwrap();
    assert_eq!(
        store.take_merge_lock(repo, later, "later", lease).unwrap(),
        Some(expired)
    );
    assert_eq!(
        store
            .take_merge_lock(repo, expired, "replacement", lease)
            .unwrap(),
        None
    );
    store
        .release_merge_lock(repo, expired, "replacement")
        .unwrap();
    assert_eq!(
        store.take_merge_lock(repo, later, "later", lease).unwrap(),
        None
    );
}

/// Recovering a check must not make its predecessor visit look like new work.
#[test]
fn an_unread_checks_visit_identity_survives_a_replacement_claim() {
    let (store, clock) = store();
    let lease = Duration::from_secs(60);
    let repo = "example/widgets";
    let first = ticket(&store, "first", &[]).id;
    let later = ticket(&store, "later", &[]).id;
    store.claim(first, "old", lease).unwrap();
    let run = store.start_run(first, "test-host").unwrap();
    assert_eq!(
        store.take_merge_lock(repo, first, "old", lease).unwrap(),
        None
    );
    assert_eq!(
        store.take_merge_lock(repo, later, "later", lease).unwrap(),
        Some(first)
    );
    let before = store.merge_predecessors(repo, later).unwrap();
    assert_eq!(
        before.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![first]
    );
    let job = store.new_job(run, first, JobKind::Check).unwrap();
    store.set_job_handle(job.id, "unread-check").unwrap();
    store
        .append_event(first, "job.started", &serde_json::json!({"job": job.id.0}))
        .unwrap();
    store.release_merge_lock(repo, first, "old").unwrap();
    clock.advance(lease);
    store.claim(first, "replacement", lease).unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, first, "replacement", lease)
            .unwrap(),
        None
    );
    assert_eq!(store.merge_predecessors(repo, later).unwrap(), before);
}

#[test]
fn an_unread_check_on_an_expired_lane_does_not_stop_healthy_lanes() {
    let (store, clock) = store();
    let lease = Duration::from_secs(60);
    let repo = "example/widgets";
    let lost = ticket(&store, "lost", &[]).id;
    let healthy = ticket(&store, "healthy", &[]).id;
    store.claim(lost, "disconnected", lease).unwrap();
    store.claim(healthy, "healthy", lease * 10).unwrap();
    let run = store.start_run(lost, "test-host").unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, lost, "disconnected", lease)
            .unwrap(),
        None
    );
    let job = store.new_job(run, lost, JobKind::Check).unwrap();
    store.set_job_handle(job.id, "running-check").unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, healthy, "healthy", lease)
            .unwrap(),
        Some(lost)
    );
    store
        .release_merge_lock(repo, lost, "disconnected")
        .unwrap();
    clock.advance(lease);
    assert!(store.merge_predecessors(repo, healthy).unwrap().is_empty());
    assert_eq!(
        store
            .take_merge_lock(repo, healthy, "healthy", lease)
            .unwrap(),
        None
    );
}

/// An overlap waiter must not block the very ticket whose merge it needs.
#[test]
fn an_overlap_waiter_yields_until_its_latest_overlap_wait_is_done() {
    let (store, _) = store();
    let lease = Duration::from_secs(60);
    let repo = "example/widgets";
    let holder = ticket(&store, "holder", &[]).id;
    let first = ticket(&store, "first", &[]).id;
    let ready = ticket(&store, "ready", &[]).id;
    store.claim(first, "first-lane", lease).unwrap();
    store.claim(ready, "ready-lane", lease).unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, holder, "holder", lease)
            .unwrap(),
        None
    );
    // An older done must not clear a more recent wait, even when that wait
    // predates entry to the merge queue.
    for name in ["merge.overlap_done", "merge.overlap_wait"] {
        store
            .append_event(first, name, &serde_json::json!({"tickets": [ready.0]}))
            .unwrap();
    }
    for (id, lane) in [(first, "first-lane"), (ready, "ready-lane")] {
        assert_eq!(
            store.take_merge_lock(repo, id, lane, lease).unwrap(),
            Some(holder)
        );
    }
    store.release_merge_lock(repo, holder, "holder").unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, ready, "ready-lane", lease)
            .unwrap(),
        None
    );
    store.release_merge_lock(repo, ready, "ready-lane").unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, first, "first-lane", lease)
            .unwrap(),
        Some(first)
    );
    store
        .append_event(first, "merge.overlap_done", &serde_json::json!({}))
        .unwrap();
    assert_eq!(
        store
            .take_merge_lock(repo, first, "first-lane", lease)
            .unwrap(),
        None
    );
}

#[test]
fn an_unread_check_keeps_its_turn_but_not_after_its_ticket_leaves_merge() {
    let lease = Duration::from_secs(60);
    for event in [
        None,
        Some("parked"),
        Some("worktree.moved"),
        Some("close.requested"),
        Some("merge.overlap_wait"),
    ] {
        let (store, _) = store();
        let first = ticket(&store, "first", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        let repo = "example/widgets";
        store.claim(first, "first-lane", lease).unwrap();
        let run = store.start_run(first, "test-host").unwrap();
        assert_eq!(
            store
                .take_merge_lock(repo, first, "first-lane", lease)
                .unwrap(),
            None
        );
        let job = store.new_job(run, first, JobKind::Check).unwrap();
        store.set_job_handle(job.id, "running-check").unwrap();
        store
            .append_event(
                first,
                "job.started",
                &serde_json::json!({"job": job.id.0, "revision": 1}),
            )
            .unwrap();
        assert_eq!(
            store
                .take_merge_lock(repo, later, "later-lane", lease)
                .unwrap(),
            Some(first)
        );
        store.release_merge_lock(repo, first, "first-lane").unwrap();
        if let Some(event) = event {
            store
                .append_event(first, event, &serde_json::json!({}))
                .unwrap();
            assert_eq!(
                store
                    .take_merge_lock(repo, later, "later-lane", lease)
                    .unwrap(),
                None,
                "{event}"
            );
        } else {
            assert_eq!(
                store
                    .take_merge_lock(repo, later, "later-lane", lease)
                    .unwrap(),
                Some(first)
            );
            assert_eq!(
                store
                    .take_merge_lock(repo, first, "first-lane", lease)
                    .unwrap(),
                None
            );
            store
                .finish_job(
                    job.id,
                    crate::ports::job_runner::JobState::Succeeded,
                    "passed",
                    None,
                )
                .unwrap();
            store.release_merge_lock(repo, first, "first-lane").unwrap();
            assert_eq!(
                store
                    .take_merge_lock(repo, later, "later-lane", lease)
                    .unwrap(),
                None
            );
        }
    }
}

#[test]
fn a_waiter_without_a_lane_does_not_hold_the_turn() {
    let (store, _clock) = store();
    store.start_yardd_run().unwrap();
    store.yardd_ticked().unwrap();
    let lease = Duration::from_secs(60);
    let [first, waits, healthy] = ["first", "waits", "healthy"].map(|title| {
        let id = ticket(&store, title, &[]).id;
        store.claim(id, title, lease).unwrap();
        id
    });
    let take = |id, holder| store.take_merge_lock("r", id, holder, lease).unwrap();
    assert_eq!(take(first, "first"), None);
    assert_eq!(take(waits, "waits"), Some(first));
    assert_eq!(take(healthy, "healthy"), Some(first));
    store.release_merge_lock("r", first, "first").unwrap();
    let before = store.merge_predecessors("r", healthy).unwrap();
    assert_eq!(
        before.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![waits]
    );
    let row = Waiting::new(Reason::Merge).cause("overlap").holding(false);
    store.wait_set(waits, &row).unwrap();
    assert!(store.merge_predecessors("r", healthy).unwrap().is_empty());
    // Taking its lane again restores the same visit, not a new queue place.
    store.wait_set(waits, &row.clone().holding(true)).unwrap();
    assert_eq!(store.merge_predecessors("r", healthy).unwrap(), before);
    store.wait_set(waits, &row).unwrap();
    assert_eq!(take(healthy, "healthy"), None);
}
