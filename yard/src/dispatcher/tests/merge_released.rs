//! A ticket waiting at merge on a merge hold or an overlapping ticket gives
//! up its lane, and takes the next one ahead of new work when the wait ends
//! (worker.md section 6a).

use crate::StoreConfig;
use serde_json::json;

use super::wait_rows::{Rig, job_cap, rig_with};
use super::*;
use crate::ports::job_runner::{JobKind, JobState};

fn wait(on: Wait) -> Outcome {
    Outcome::Wait {
        step: Step::Merge,
        on,
    }
}

fn lanes(rig: &Rig) -> (Vec<TicketId>, Vec<TicketId>) {
    let host = &rig.config.service.host;
    let lanes = host_lanes(&rig.store, &rig.config, &rig.shared, host).unwrap();
    (lanes.taking, lanes.at_merge)
}

#[test]
fn a_held_or_overlapping_ticket_frees_its_lane_and_resumes_before_new_work() {
    for overlap in [false, true] {
        let mut rig = rig_with(&format!("merge-released-{overlap}"), 2, |_| {});
        let ahead = rig.filler("ahead");
        let id = ticket(&rig.store, "a", &[]).id;
        let on = if overlap {
            rig.store
                .append_event(
                    id,
                    "merge.overlap_wait",
                    &json!({"behind": ahead.to_string(), "files": ["src/x"]}),
                )
                .unwrap();
            Wait::Overlap("waits".into())
        } else {
            rig.store
                .set_merge_hold(id, true, "admin", Some("ship order"))
                .unwrap();
            Wait::MergeHeld("held".into())
        };
        rig.script(id, vec![wait(on); 9]);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead], vec![id]));

        let next = ticket(&rig.store, "next", &[]).id;
        rig.script(next, vec![job_cap(); 9]);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]));

        // A restart of yardd changes nothing.
        rig.store.start_yardd_run().unwrap();
        rig.shared = Arc::new(Shared::new(1));
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]));

        // The wait ends as one lane frees: the ticket takes it, not the
        // ticket that has not started.
        let new = ticket(&rig.store, "new", &[]).id;
        if overlap {
            // The ticket ahead merges; nothing ends the waiter's record.
            rig.store
                .append_event(ahead, "merge.done", &json!({"pr": 1, "commit": "c1"}))
                .unwrap();
        } else {
            rig.store.set_merge_hold(id, false, "admin", None).unwrap();
        }
        // A pass under way reads the wait ended before the tick does: it
        // does not take a lane past the cap, before or after the tick's own
        // note of it.
        for _ in 0..2 {
            assert!(!take_lane_back(&rig.store, &rig.config, &rig.shared, id).unwrap());
            assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]));
        }
        // Ticks that find every lane taken leave it waiting to merge, over a
        // restart too.
        for _ in 0..2 {
            rig.advance(120);
            rig.tick();
            assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]), "{overlap}");
            rig.store.start_yardd_run().unwrap();
            rig.shared = Arc::new(Shared::new(1));
        }
        rig.free(ahead);
        rig.script(id, vec![job_cap(); 9]);
        rig.advance(120);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![id, next], vec![]), "overlap {overlap}");
        assert!(!rig.store.is_claimed(new).unwrap());
    }
}

/// A row from a newer yardd on either side of an overlap must not prevent
/// unrelated tickets from being dispatched.
#[test]
fn unparseable_overlap_history_does_not_stop_other_tickets() {
    for bad_ahead in [false, true] {
        let mut rig = rig_with(&format!("merge-released-bad-{bad_ahead}"), 2, |_| {});
        let ahead = rig.filler("ahead");
        let id = ticket(&rig.store, "waiting", &[]).id;
        rig.store
            .append_event(
                id,
                "merge.overlap_wait",
                &json!({"behind": ahead.to_string(), "files": ["src/x"]}),
            )
            .unwrap();
        rig.script(id, vec![wait(Wait::Overlap("waits".into())); 9]);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead], vec![id]));
        rig.store
            .append_event(
                if bad_ahead { ahead } else { id },
                "review.done",
                &json!({"invalid": true}),
            )
            .unwrap();
        let next = ticket(&rig.store, "next", &[]).id;
        rig.script(next, vec![job_cap(); 9]);
        rig.advance(120);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]));
    }
}

#[test]
fn requested_close_finishes_without_a_lane_during_or_after_a_merge_wait() {
    use crate::conductor::Conductor;
    use crate::ports::git::fake::FakeGit;
    use crate::ports::github::fake::FakeCodeHost;
    use crate::ports::job_runner::fake::FakeJobRunner;

    for (overlap, phase) in [(true, 0), (true, 1), (false, 0), (false, 1), (false, 2)] {
        let mut rig = rig_with(&format!("close-merge-{overlap}-{phase}"), 1, |_| {});
        let id = ticket(&rig.store, "waiting", &[]).id;
        let ahead = ticket(&rig.store, "ahead", &[]).id;
        let on = if overlap {
            rig.store
                .append_event(
                    id,
                    "merge.overlap_wait",
                    &json!({"behind": ahead.to_string(), "files": ["src/x"]}),
                )
                .unwrap();
            Wait::Overlap("waits".into())
        } else {
            rig.store
                .set_merge_hold(id, true, "admin", Some("ship order"))
                .unwrap();
            Wait::MergeHeld("held".into())
        };
        rig.script(id, vec![wait(on); 9]);
        rig.tick();
        assert_eq!(lanes(&rig).1, vec![id]);
        let filler = rig.filler("fills lane");
        assert_eq!(lanes(&rig).0, vec![filler]);
        rig.store
            .request_close(
                id,
                "close.requested",
                &json!({"reason": "abandon", "by": "owner"}),
            )
            .unwrap();
        if phase > 0 {
            if overlap {
                rig.store
                    .append_event(ahead, "merge.done", &json!({"pr": 1, "commit": "c1"}))
                    .unwrap();
            } else {
                rig.store.set_merge_hold(id, false, "admin", None).unwrap();
            }
        }
        if phase == 2 {
            rig.store
                .wait_set(
                    id,
                    &Waiting::new(Reason::Merge)
                        .cause("hold_over")
                        .holding(false),
                )
                .unwrap();
        }
        let git = FakeGit::new();
        let code_host = FakeCodeHost::new();
        let jobs = FakeJobRunner::new();
        let retake = || take_lane_back(&rig.store, &rig.config, &rig.shared, id);
        let conductor = Conductor {
            store: &rig.store,
            code_host: &code_host,
            jobs: &jobs,
            git: &git,
            holder: holder(&rig.config.service.host),
            host: rig.config.service.host.clone(),
            passes: crate::testing::temp_path("close-merge-pass"),
            repo: rig.store.ticket(id).unwrap().repo,
            config: Arc::new(rig.config.clone()),
            fresh: None,
            hosts: None,
            others: None,
            retake: Some(&retake),
            told_main_red: Default::default(),
        };
        let report = conductor.run(id).unwrap();
        assert_eq!(
            rig.store.ticket(id).unwrap().state,
            TicketState::Closed,
            "overlap {overlap}, phase {phase}: {report:?}"
        );
        assert!(jobs.started().is_empty());
        assert_eq!(lanes(&rig).0, vec![filler]);
    }
}

#[test]
fn stale_failure_returns_a_reviewed_waiter_to_a_lane() {
    let mut rig = rig_with("merge-released-failed", 2, |_| {});
    let ahead = rig.filler("ahead");
    let id = ticket(&rig.store, "a", &[]).id;
    for (name, payload) in [
        ("build.done", json!({"job": 2, "commit": "c1"})),
        ("check.done", json!({"job": 3, "commit": "c1"})),
        ("push.done", json!({"commit": "c1"})),
        (
            "review.done",
            json!({"job": 4, "review": 4, "commit": "c1", "findings": [], "kind": "code"}),
        ),
        (
            "review.done",
            json!({"job": 5, "review": 5, "commit": "c1", "findings": [], "kind": "behaviour"}),
        ),
        (
            "merge.overlap_wait",
            json!({"behind": ahead.to_string(), "files": ["src/x"]}),
        ),
    ] {
        rig.store.append_event(id, name, &payload).unwrap();
    }
    rig.store
        .append_event(
            ahead,
            "wait_ci.failed",
            &json!({"commit": "c1", "checks": ["ci"]}),
        )
        .unwrap();
    rig.script(id, vec![wait(Wait::Overlap("waits".into())); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![ahead], vec![id]));
    rig.advance(59 * 60);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![ahead], vec![id]));
    rig.advance(60);
    rig.script(id, vec![job_cap(); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![ahead, id], vec![]));
}

#[test]
fn a_held_ticket_whose_work_is_not_saved_keeps_its_lane() {
    let mut rig = rig_with("merge-released-unsaved", 1, |_| {});
    let id = ticket(&rig.store, "a", &[]).id;
    rig.store
        .set_merge_hold(id, true, "admin", Some("ship order"))
        .unwrap();
    // An earlier job's work was saved; the last one ended and nothing saved
    // its work, as when yardd stops between the two.
    let host = rig.config.service.host.clone();
    let run = rig.store.start_run(id, &host).unwrap();
    let [first, last] = [(); 2].map(|()| {
        let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
        rig.store
            .finish_job(job.id, JobState::Succeeded, "log", None)
            .unwrap();
        job.id.0
    });
    rig.store.end_run(run, "wait").unwrap();
    let saved = |job| json!({"commit": "abc123", "after_job": job});
    rig.store
        .append_event(id, "wip.saved", &saved(first))
        .unwrap();
    rig.script(id, vec![wait(Wait::MergeHeld("held".into())); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![id], vec![]));
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(
        open.detail.as_deref(),
        Some("held; keeps its lane: its work is not saved")
    );

    rig.store
        .append_event(id, "wip.saved", &saved(last))
        .unwrap();
    rig.advance(120);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![], vec![id]));
}

/// A pass takes the ticket's lane back after the tick has begun to end its
/// merge wait: the tick does not give that lane away again.
#[test]
fn ending_merge_waits_does_not_undo_a_lane_taken_back() {
    let mut rig = rig_with("merge-released-retake", 1, |_| {});
    let id = ticket(&rig.store, "a", &[]).id;
    rig.store
        .set_merge_hold(id, true, "admin", Some("ship order"))
        .unwrap();
    rig.script(id, vec![wait(Wait::MergeHeld("held".into())); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![], vec![id]));
    rig.store.set_merge_hold(id, false, "admin", None).unwrap();

    let (config, shared, clock) = (rig.config.clone(), rig.shared.clone(), rig.clock.clone());
    let admitting = rig.shared.admission();
    let (done, ended) = std::sync::mpsc::channel();
    let tick = std::thread::spawn(move || {
        let store = Store::open_configured(&config, clock).unwrap();
        end_merge_waits(&store, &config, &shared).unwrap();
        done.send(()).unwrap();
    });
    // It waits for the lock: nothing it read before the retake is written.
    assert!(ended.recv_timeout(Duration::from_millis(500)).is_err());
    // What taking the lane back writes, under the same lock.
    rig.store.wait_end(id).unwrap();
    drop(admitting);
    tick.join().unwrap();
    assert!(rig.store.open_wait(id).unwrap().is_none());
}
