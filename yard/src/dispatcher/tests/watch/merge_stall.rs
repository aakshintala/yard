//! The merge stall (pipeline.md, "The watch"; t-2825).

use super::*;
use crate::StoreConfig;
use crate::ports::HeldBy;

/// A ticket whose record has it at the merge step.
fn ready(watched: &Watched, title: &str) -> TicketId {
    let id = ticket(&watched.store, title, &[]).id;
    let mut record = vec![
        (
            "claim.done",
            json!({"holder": "run@m1", "worktree": {"path": "worktrees/t", "branch": "yard/t"}}),
        ),
        ("questions.done", json!({"job": 1, "questions": []})),
        ("build.done", json!({"job": 2, "commit": "c1"})),
        ("check.done", json!({"job": 3, "commit": "c1"})),
        ("push.done", json!({"commit": "c1"})),
        ("open_pr.done", json!({"pr": 1})),
        ("wait_ci.done", json!({"commit": "c1"})),
    ];
    for (job, kind) in [(4, "code"), (5, "behaviour")] {
        record.push((
            "review.done",
            json!({"job": job, "review": job, "commit": "c1", "findings": [], "kind": kind}),
        ));
    }
    for (name, payload) in record {
        watched.store.append_event(id, name, &payload).unwrap();
    }
    id
}

fn stalls(watched: &Watched) -> usize {
    watched
        .alerts()
        .iter()
        .filter(|body| body.contains("merged nothing"))
        .count()
}

#[test]
fn a_stuck_merge_turn_is_told_once_at_30_minutes_and_a_merge_resolves_it() {
    let (mut watched, _dir) = Watched::new("watch-merge-stall");
    let holder = ready(&watched, "a");
    let waiting = ready(&watched, "b");
    // A wait row is written only once the run has ticked.
    watched.tick_after(0);
    let lock = Wait::Held(
        Duration::from_secs(20),
        HeldBy::MergeLock {
            repo: "example/widgets".into(),
            holder,
        },
    );
    at_merge(&watched, waiting, &lock);
    watched
        .store
        .take_merge_lock(
            "example/widgets",
            holder,
            "run@m1",
            Duration::from_secs(24 * 3600),
        )
        .unwrap();
    let name = "merge-stall:example/widgets".to_string();

    watch_after(&mut watched, 0);
    watch_after(&mut watched, 29);
    assert_eq!(stalls(&watched), 0);
    watch_after(&mut watched, 1);
    watch_after(&mut watched, 30);
    assert_eq!(stalls(&watched), 1);
    let alerts = watched.alerts().join("\n");
    assert!(
        alerts.contains(&format!("{holder} holds the merge turn")),
        "{alerts}"
    );

    // The merge resolves it, though a ticket is still ready.
    watched
        .store
        .append_event(holder, "merge.done", &json!({"pr": 1, "commit": "m1"}))
        .unwrap();
    watch_after(&mut watched, 1);
    assert!(!watched.open().contains(&name));
    // The 30 minutes count again from that merge.
    watch_after(&mut watched, 30);
    assert!(watched.open().contains(&name));
    // Nothing ready resolves it too.
    watched
        .store
        .set_merge_hold(waiting, true, "admin", Some("ship order"))
        .unwrap();
    watch_after(&mut watched, 1);
    assert!(!watched.open().contains(&name));
}

#[test]
fn an_excepted_wait_or_a_pause_raises_no_merge_stall() {
    let waits = [
        Wait::MergeHeld("held by admin".into()),
        Wait::SecondReview("surveyor has not approved".into()),
        Wait::Blockers("waiting for t-9".into()),
        Wait::Overlap("t-9 is ahead".into()),
        Wait::ChecksPending,
        Wait::MainRed("ci failed".into()),
    ];
    for (at, wait) in waits.iter().enumerate() {
        let (mut watched, _dir) = Watched::new(&format!("watch-merge-stall-{at}"));
        let id = ready(&watched, "a");
        // A wait row is written only once the run has ticked.
        watched.tick_after(0);
        at_merge(&watched, id, wait);
        watch_after(&mut watched, 0);
        watch_after(&mut watched, 31);
        assert_eq!(stalls(&watched), 0, "{at}");
    }

    let (mut watched, _dir) = Watched::new("watch-merge-stall-release");
    ready(&watched, "a");
    watched
        .store
        .condition_open("release:example/widgets", None)
        .unwrap();
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 31);
    assert_eq!(stalls(&watched), 0);

    let (mut watched, _dir) = Watched::new("watch-merge-stall-paused");
    ready(&watched, "a");
    watched
        .store
        .set_pause(&crate::store::Pause {
            by: "admin".into(),
            reason: None,
            since: Timestamp(1_000),
        })
        .unwrap();
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 31);
    assert_eq!(stalls(&watched), 0);
}

/// `yardd` starting again over the same store.
fn restart(watched: &mut Watched) {
    watched.store.start_yardd_run().unwrap();
    let config = watched.dispatcher.config.clone();
    let clock: Arc<dyn Clock> = watched.fake.clone();
    let lanes = Claiming {
        config: config.clone(),
        clock: clock.clone(),
    };
    watched.dispatcher =
        Dispatcher::new(config, clock, Arc::new(lanes), Arc::new(Shared::new(1))).unwrap();
}

#[test]
fn a_restart_keeps_the_time_a_ticket_has_been_ready() {
    let (mut watched, _dir) = Watched::new("watch-merge-stall-restart");
    ready(&watched, "a");
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 29);
    restart(&mut watched);
    watch_after(&mut watched, 1);
    assert_eq!(stalls(&watched), 1);
}

#[test]
fn the_30_minutes_start_again_when_a_release_hold_or_a_pause_ends() {
    let release = "release:example/widgets";
    for paused in [false, true] {
        let (mut watched, _dir) = Watched::new(&format!("watch-merge-stall-again-{paused}"));
        let id = ready(&watched, "a");
        // A wait row is written only once the run has ticked.
        watched.tick_after(0);
        let lock = HeldBy::MergeLock {
            repo: "example/widgets".into(),
            holder: id,
        };
        at_merge(&watched, id, &Wait::Held(Duration::from_secs(20), lock));
        watch_after(&mut watched, 0);
        if paused {
            let pause = crate::store::Pause {
                by: "admin".into(),
                reason: None,
                since: watched.fake.now(),
            };
            watched.store.set_pause(&pause).unwrap();
        } else {
            watched.store.condition_open(release, None).unwrap();
        }
        watch_after(&mut watched, 40);
        if paused {
            watched.store.clear_pause().unwrap();
        } else {
            watched.store.condition_close(release).unwrap();
        }
        watch_after(&mut watched, 0);
        watch_after(&mut watched, 29);
        assert_eq!(stalls(&watched), 0, "{paused}");
        watch_after(&mut watched, 1);
        assert_eq!(stalls(&watched), 1, "{paused}");
    }
}

#[test]
fn a_gate_the_record_shows_shut_is_no_stall_after_a_restart() {
    // Checks last seen pending, whose wait row the restart ends.
    let (mut watched, _dir) = Watched::new("watch-merge-stall-checks");
    let id = ready(&watched, "a");
    watched.tick_after(0);
    at_merge(&watched, id, &Wait::ChecksPending);
    restart(&mut watched);
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 31);
    assert_eq!(stalls(&watched), 0);

    // A second review found due and never approved, with no wait open.
    let (mut watched, _dir) = Watched::new("watch-merge-stall-second-review");
    let id = ready(&watched, "a");
    let due = json!({"head": "c1", "paths": [], "check": ["ci.yml"], "role": "surveyor"});
    watched
        .store
        .append_event(id, "second_review.due", &due)
        .unwrap();
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 31);
    assert_eq!(stalls(&watched), 0);
    // Its approval makes the ticket ready, with no pass to see it.
    let approved = json!({"role": "surveyor", "head": "c1"});
    watched
        .store
        .append_event(id, "second_review.approved", &approved)
        .unwrap();
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 30);
    assert_eq!(stalls(&watched), 1);
}
