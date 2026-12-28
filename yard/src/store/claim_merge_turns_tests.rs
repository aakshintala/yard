//! Merge-turn recovery through the store: a stopped visit must not block a repo.

use super::*;
use crate::store::testing::{store, ticket};

#[test]
fn an_unread_check_keeps_its_turn_but_not_after_its_ticket_leaves_merge() {
    let lease = Duration::from_secs(60);
    for event in [
        None,
        Some("parked"),
        Some("worktree.moved"),
        Some("close.requested"),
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
