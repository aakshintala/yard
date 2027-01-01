//! Currency checks between the watch's alert and its activation.

use super::*;

#[test]
fn stale_stall_is_closed_even_inside_the_watch_throttle() {
    let (mut watched, _dir) = Watched::new("watch-recheck-stall");
    let id = ticket(&watched.store, "quiet", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 7}))
        .unwrap();
    watched.tick_after(46);
    assert!(watched.open().contains(&format!("stall:{id}")));
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    watched.dispatcher.recheck_watch().unwrap();
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

#[test]
fn a_lane_claimed_in_the_alert_tick_never_alerts() {
    let (mut watched, _dir, host, filler) = idle_rig("watch-idle-claim-race");
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    watched.dispatcher.note_lanes(watched.fake.now()).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    // A read before placement sees an idle candidate, not an alert.
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.alerts().is_empty());
    watched.tick_after(0);
    assert!(!watched.open().contains(&format!("idle:{host}")));
    assert!(watched.alerts().is_empty());
}

#[test]
fn idle_needs_a_full_tick_after_a_claim_attempt() {
    let (mut watched, _dir, host, filler) = idle_rig("watch-idle-full-tick");
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    watched.dispatcher.note_lanes(watched.fake.now()).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched
        .dispatcher
        .note_idle_tick(watched.fake.now())
        .unwrap();
    watched.dispatcher.watch_now().unwrap();
    watched.dispatcher.watch_now().unwrap();
    assert!(
        watched.alerts().is_empty(),
        "two watch reads are not two claim attempts"
    );
    watched.fake.advance(Duration::from_secs(30));
    watched
        .dispatcher
        .note_idle_tick(watched.fake.now())
        .unwrap();
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("idle:{host}")));
    for ticket in watched.store.list_tickets().unwrap() {
        watched
            .store
            .release_claim(ticket.id, &holder(&host))
            .unwrap();
    }
    for ticket in watched.store.list_tickets().unwrap() {
        watched
            .store
            .claim(ticket.id, &holder(&host), Duration::from_secs(3600))
            .unwrap();
    }
    watched.dispatcher.recheck_watch().unwrap();
    assert!(!watched.open().contains(&format!("idle:{host}")));
}

#[test]
fn a_ruling_after_the_churn_alert_closes_it_before_activation() {
    let (mut watched, _dir) = Watched::new("watch-churn-recheck");
    let id = ticket(&watched.store, "churn", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    for name in [
        "wait_ci.merged_main",
        "merge.repair_started",
        "wait_ci.merged_main_before_rerun",
    ] {
        watched.store.append_event(id, name, &json!({})).unwrap();
    }
    watched.fake.advance(Duration::from_secs(5 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("churn:{id}")));
    watched
        .store
        .record_decision(
            id,
            crate::store::DecisionKind::Team,
            "The churn is expected",
            None,
            Some("coordinator"),
            None,
        )
        .unwrap();
    watched.dispatcher.recheck_watch().unwrap();
    assert!(!watched.open().contains(&format!("churn:{id}")));
}

#[test]
fn notes_acknowledge_only_counted_churn_including_later_repeated_failures() {
    let (mut watched, _dir) = Watched::new("watch-churn-note-failures");
    let id = ticket(&watched.store, "churn", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
        .unwrap();
    watched
        .store
        .note(id, "coordinator", "Earlier work is expected", None)
        .unwrap();
    for commit in ["c1", "c2", "c3"] {
        watched
            .store
            .append_event(
                id,
                "ci.tests_failed",
                &json!({"commit":commit,"tests":["test_a"]}),
            )
            .unwrap();
    }
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("churn:{id}")));
    watched
        .store
        .note(id, "coordinator", "These failures are expected", None)
        .unwrap();
    watched.dispatcher.recheck_watch().unwrap();
    assert!(!watched.open().contains(&format!("churn:{id}")));
    watched
        .store
        .append_event(
            id,
            "check.failed",
            &json!({"job":1,"commit":"c4","tests":["test_a"],"log":"failed"}),
        )
        .unwrap();
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("churn:{id}")));
}

#[test]
fn red_main_merge_does_not_invalidate_a_note() {
    let (mut watched, _dir) = Watched::new("watch-red-churn-note");
    let id = ticket(&watched.store, "churn", &[]).id;
    let repo = watched.store.ticket(id).unwrap().repo;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
        .unwrap();
    for commit in ["c1", "c2", "c3"] {
        watched
            .store
            .append_event(id, "wait_ci.merged_main", &json!({"commit":commit}))
            .unwrap();
    }
    watched
        .store
        .note(id, "coordinator", "These merges are expected", None)
        .unwrap();
    watched.fake.advance(Duration::from_secs(1));
    watched.store.record_main(&repo, true).unwrap();
    watched.fake.advance(Duration::from_secs(1));
    watched
        .store
        .append_event(id, "wait_ci.merged_main", &json!({"commit":"c4"}))
        .unwrap();
    watched.fake.advance(Duration::from_secs(5 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("churn:{id}")));
}

#[test]
fn a_roles_note_acknowledges_only_churn_before_the_note() {
    let (mut watched, _dir) = Watched::new("watch-churn-note");
    let id = ticket(&watched.store, "churn", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    for name in [
        "wait_ci.merged_main",
        "merge.repair_started",
        "wait_ci.merged_main_before_rerun",
    ] {
        watched.store.append_event(id, name, &json!({})).unwrap();
    }
    watched
        .store
        .note(id, "coordinator", "These merges are expected", None)
        .unwrap();
    watched.tick_after(5);
    assert!(watched.alerts().is_empty());
    watched
        .store
        .append_event(id, "merge.repair_started", &json!({}))
        .unwrap();
    watched.tick_after(5);
    assert_eq!(watched.alerts().len(), 1);
}
