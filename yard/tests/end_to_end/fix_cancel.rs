//! A red main's fix that waits for a runner cancels other tickets' CI, and
//! each cancelled run is asked for again once the fix's jobs have started
//! (`docs/design/ci-throughput.md`, section 6).

use super::*;
use yard::ports::github::{ActiveRun, CommitRun, RunAttempt};

fn commit_run(id: i64, status: &str, conclusion: Option<&str>) -> CommitRun {
    CommitRun {
        workflow: "CI".into(),
        run: RunAttempt {
            run: id,
            attempt: 1,
        },
        event: "pull_request".into(),
        status: status.into(),
        conclusion: conclusion.map(str::to_owned),
    }
}

/// A run of `ticket`'s branch in progress since `started`, whose workflow
/// takes `median` seconds.
fn active(run: i64, ticket: TicketId, started: Timestamp, median: u64) -> ActiveRun {
    ActiveRun {
        run: RunAttempt { run, attempt: 1 },
        branch: format!("yard/{ticket}"),
        started_at: started,
        median_secs: Some(median),
    }
}

#[test]
fn a_fix_waiting_on_a_runner_cancels_a_run_and_it_is_requeued_once_the_fix_runs() {
    let world = World::new();
    let victim = world.ticket(TicketKind::Task, &[]);
    let nearly_done = world.ticket(TicketKind::Task, &[]);
    let fix = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    for ticket in [victim, nearly_done, fix] {
        world.run(ticket);
    }
    world
        .code_host
        .put_commit_run("c1", commit_run(7, "completed", Some("cancelled")));
    world.store.record_main(REPO, true).unwrap();
    world
        .store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    let now = world.clock.now();
    world.code_host.set_active_runs(vec![
        active(7, victim, now, 600),
        // Two thirds through its workflow: past half, never cancelled.
        active(8, nearly_done, Timestamp(now.0 - 400_000), 600),
    ]);
    // Within `fix_cancel_after_secs` of the fix's first queued sighting
    // nothing is cancelled.
    world.clock.advance(Duration::from_secs(30));
    world.run(fix);
    assert_eq!(world.code_host.run_acts(), Vec::new());
    world.clock.advance(Duration::from_secs(31));
    world.run(fix);
    let cancel = ("cancel", RunAttempt { run: 7, attempt: 1 });
    assert_eq!(world.code_host.run_acts(), vec![cancel]);
    let events = world.store.events(victim).unwrap();
    let cancelled = events
        .iter()
        .find(|event| event.name == "ci.cancelled_for_fix")
        .expect("the cancel is recorded on the victim");
    // 61 s into a 600 s workflow: the fix is spared at most the other 539 s
    // (measure 8).
    assert_eq!(cancelled.payload["for"], fix.to_string());
    assert_eq!(cancelled.payload["saved_secs"], 539);
    // One runner was needed and one run was cancelled for it.
    world.run(fix);
    assert_eq!(world.code_host.run_acts(), vec![cancel]);
    // GitHub shows the cancelled run as a failed check on the attempt the
    // record names: it gives no verdict, so no rerun, fix round or park.
    let cancelled_check = |head: &str, attempt: u32, conclusion: &str| {
        let mut snapshot = FakeCodeHost::snapshot_at(&sha(head), CheckState::Failed, attempt);
        snapshot.checks[0].run = Some(RunAttempt { run: 7, attempt });
        snapshot.checks[0].conclusion = Some(conclusion.to_string());
        snapshot
    };
    world
        .code_host
        .set_pr(PrNumber(1), cancelled_check("c1", 1, "cancelled"))
        .unwrap();
    // The fix still waits for its runner: the victim's run is not asked for.
    let outcome = world.run(victim).outcome;
    assert!(
        matches!(outcome, Outcome::Wait { .. }),
        "a cancelled run is waited on, not judged: {outcome:?}"
    );
    assert_eq!(world.code_host.run_acts(), vec![cancel]);
    assert_eq!(world.code_host.reruns(), Vec::new());
    assert!(
        !world
            .record(victim)
            .iter()
            .any(|name| name.contains("ci_failed"))
    );
    // The fix's job starts; the victim's next pass asks for its run again.
    let mut running = FakeCodeHost::snapshot_at(&sha("c3"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.code_host.set_pr(PrNumber(3), running).unwrap();
    world.run(fix);
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "c1", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    world.run(victim);
    let reads = world.code_host.commit_run_reads("c1");
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "c1", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    assert_eq!(world.code_host.commit_run_reads("c1"), reads + 1);
    let rerun = ("rerun", RunAttempt { run: 7, attempt: 1 });
    assert_eq!(world.code_host.run_acts(), vec![cancel, rerun]);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    world.run(victim);
    assert_eq!(world.code_host.run_acts(), vec![cancel, rerun]);
    // The requeued run's own failure, a later attempt, is judged normally.
    world
        .code_host
        .set_pr(PrNumber(1), cancelled_check("c3", 2, "failure"))
        .unwrap();
    let outcome = world.run(victim).outcome;
    assert!(
        !matches!(outcome, Outcome::Wait { .. }),
        "a genuine failure is not waited on: {outcome:?}"
    );
}

/// A victim and a red main's fix, both queued, the victim's run 7 listed.
fn waiting_fix() -> (World, TicketId, TicketId) {
    let world = World::new().parking_ci();
    let victim = world.ticket(TicketKind::Task, &[]);
    let fix = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    for ticket in [victim, fix] {
        world.run(ticket);
    }
    world
        .code_host
        .put_commit_run("c1", commit_run(7, "completed", Some("cancelled")));
    world.store.record_main(REPO, true).unwrap();
    world
        .store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    let now = world.clock.now();
    world
        .code_host
        .set_active_runs(vec![active(7, victim, now, 600)]);
    world.clock.advance(Duration::from_secs(31));
    world.run(fix);
    world.clock.advance(Duration::from_secs(31));
    (world, victim, fix)
}

#[test]
fn a_held_victims_ci_commitment_waits_for_its_replacement_attempt() {
    use yard::conductor::end_unwaited_ci;
    use yard::store::{CommitmentState, Hold, PostFilter};

    let (world, victim, fix) = waiting_fix();
    let commitment = world
        .store
        .add_commitment(
            "switchyard",
            &format!("ticket:{victim}:ci_ended"),
            "Read the replacement CI",
            20,
        )
        .unwrap();
    world.run(fix);
    let mut cancelled = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    cancelled.checks[0].run = Some(RunAttempt { run: 7, attempt: 1 });
    cancelled.checks[0].conclusion = Some("cancelled".to_string());
    world.code_host.set_pr(PrNumber(1), cancelled).unwrap();
    let mut running = FakeCodeHost::snapshot(&sha("c2"), CheckState::Pending);
    running.checks[0].queued = false;
    world.code_host.set_pr(PrNumber(2), running).unwrap();
    world.run(fix);
    world.run(victim);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    world.store.release_claim(victim, "lane-a").unwrap();
    world
        .store
        .hold(
            victim,
            &Hold::Date {
                until: Timestamp(world.clock.now().0 + 86_400_000),
            },
        )
        .unwrap();
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().required_checks = vec!["ci".to_string()];
    let look = || {
        end_unwaited_ci(&world.store, &conductor.config, victim, |repo, pr| {
            Some(world.code_host.fetch_pr(repo, pr).unwrap())
        })
        .unwrap()
    };
    let posts = || {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
    };
    look();
    assert_eq!(
        world.store.commitment(commitment.id).unwrap().state,
        CommitmentState::Open
    );
    assert!(posts().is_empty());

    let mut passed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    passed.checks[0].run = Some(RunAttempt { run: 7, attempt: 2 });
    world.code_host.set_pr(PrNumber(1), passed).unwrap();
    look();
    look();
    assert_eq!(
        world.store.commitment(commitment.id).unwrap().state,
        CommitmentState::Fired
    );
    let posts = posts();
    assert_eq!(posts.len(), 1);
    assert!(
        posts[0]
            .body
            .contains(": pass; yard has not judged this head"),
        "{}",
        posts[0].body
    );
}

#[test]
fn a_cancel_github_refuses_leaves_no_run_owed() {
    let (world, victim, fix) = waiting_fix();
    world.code_host.fail_cancel(true);
    // The pass logs the refusal and goes on.
    world.run(fix);
    // The record was made before the call, then settled: the run is not
    // asked for again, and a later pass cancels it afresh.
    let names = world.store.events(victim).unwrap();
    let names: Vec<&str> = names.iter().map(|event| event.name.as_str()).collect();
    let cancelled = names
        .iter()
        .position(|name| *name == "ci.cancelled_for_fix");
    let requeued = names.iter().position(|name| *name == "ci.requeued");
    assert!(cancelled < requeued && requeued.is_some(), "{names:?}");
    assert_eq!(world.code_host.run_acts(), Vec::new());
    let ended = world.store.events(victim).unwrap();
    assert_eq!(
        ended
            .iter()
            .find(|event| event.name == "ci.requeued")
            .unwrap()
            .payload["reason"],
        "cancel refused"
    );
    world
        .code_host
        .put_commit_run("c1", commit_run(7, "completed", Some("failure")));
    let mut failed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    failed.checks[0].run = Some(RunAttempt { run: 7, attempt: 1 });
    failed.checks[0].conclusion = Some("failure".into());
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_head(sha("c1"));
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let outcome = world.run(victim).outcome;
    assert!(
        world
            .record(victim)
            .contains(&"wait_ci.merged_main_before_rerun".to_string()),
        "outcome: {outcome:?}, record: {:?}",
        world.record(victim)
    );
}

#[test]
fn a_run_rerun_since_it_was_listed_is_recorded_as_the_attempt_cancelled() {
    let (world, victim, fix) = waiting_fix();
    world.code_host.cancel_attempt(2);
    world.run(fix);
    assert_eq!(
        world.code_host.run_acts(),
        vec![("cancel", RunAttempt { run: 7, attempt: 2 })]
    );
    let events = world.store.events(victim).unwrap();
    let owed: Vec<_> = events
        .iter()
        .filter(|event| event.name == "ci.cancelled_for_fix")
        .map(|event| event.payload["attempt"].clone())
        .collect();
    assert_eq!(owed, vec![serde_json::json!(1), serde_json::json!(2)]);
    // Attempt 2's cancelled result gives no verdict.
    let mut snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    snapshot.checks[0].run = Some(RunAttempt { run: 7, attempt: 2 });
    snapshot.checks[0].conclusion = Some("cancelled".to_string());
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    let outcome = world.run(victim).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
}

#[test]
fn a_fix_parked_while_queued_no_longer_holds_back_the_requeue() {
    let (world, victim, fix) = waiting_fix();
    world.run(fix);
    // Without a runner the fix's check fails where no rerun can help: it
    // parks `ci_failed` with its queue stretch still open.
    let mut failed = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 1);
    failed.checks[0].run = None;
    world.code_host.set_pr(PrNumber(2), failed).unwrap();
    let Outcome::Park(_) = world.run(fix).outcome else {
        panic!("expected a park");
    };
    world.run(victim);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    assert_eq!(
        world.code_host.run_acts().last(),
        Some(&("rerun", RunAttempt { run: 7, attempt: 1 }))
    );
}

#[test]
fn the_cancel_is_recorded_before_github_is_asked() {
    let (world, victim, fix) = waiting_fix();
    // The call takes five seconds, and fails: what is stamped before it is
    // older than what is written after it.
    let clock = world.clock.clone();
    world
        .code_host
        .before_cancel(move || clock.advance(Duration::from_secs(5)));
    world.code_host.fail_cancel(true);
    world.run(fix);
    let events = world.store.events(victim).unwrap();
    let at = |name: &str| events.iter().find(|event| event.name == name).unwrap().at;
    assert!(at("ci.cancelled_for_fix").0 < at("ci.requeued").0);
}

#[test]
fn a_lost_cancel_answer_keeps_the_debt_until_the_run_is_requeued() {
    let (world, victim, fix) = waiting_fix();
    world.code_host.lose_cancel_answer();
    world.run(fix);
    assert!(
        world
            .record(victim)
            .contains(&"ci.cancelled_for_fix".to_string())
    );
    assert!(!world.record(victim).contains(&"ci.requeued".to_string()));
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    // A fresh conductor represents a restarted pass.
    world.run(victim);
    assert_eq!(
        world.code_host.run_acts(),
        vec![
            ("cancel", RunAttempt { run: 7, attempt: 1 }),
            ("rerun", RunAttempt { run: 7, attempt: 1 })
        ]
    );
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
}

#[test]
fn a_lost_rerun_answer_is_reconciled_on_the_next_pass() {
    let (world, victim, fix) = waiting_fix();
    world.run(fix);
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    world.code_host.lose_rerun_answer();
    world.run(victim);
    assert!(!world.record(victim).contains(&"ci.requeued".to_string()));
    world.run(victim);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    assert_eq!(
        world.code_host.run_acts(),
        vec![
            ("cancel", RunAttempt { run: 7, attempt: 1 }),
            ("rerun", RunAttempt { run: 7, attempt: 1 })
        ]
    );
}

#[test]
fn an_uncancelled_run_that_passed_needs_no_rerun() {
    let (world, victim, fix) = waiting_fix();
    world
        .store
        .append_event(
            victim,
            "ci.cancelled_for_fix",
            &serde_json::json!({"run": 7, "attempt": 1, "for": fix.to_string()}),
        )
        .unwrap();
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    world
        .code_host
        .put_commit_run("c1", commit_run(7, "completed", Some("success")));
    world.run(victim);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    assert!(world.code_host.run_acts().is_empty());
}

#[test]
fn a_rerun_already_accepted_before_restart_is_not_requested_again() {
    let (world, victim, fix) = waiting_fix();
    world
        .store
        .append_event(
            victim,
            "ci.cancelled_for_fix",
            &serde_json::json!({"run": 7, "attempt": 1, "for": fix.to_string()}),
        )
        .unwrap();
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    let mut advanced = commit_run(7, "completed", Some("success"));
    advanced.run.attempt = 2;
    world.code_host.put_commit_run("c1", advanced);
    world.run(victim);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    assert!(
        world.code_host.run_acts().is_empty(),
        "an already accepted rerun must not be requested again: {:?}",
        world.code_host.run_acts()
    );
}

#[test]
fn an_event_written_without_an_attempt_is_still_requeued() {
    let (world, victim, fix) = waiting_fix();
    // The record from before `attempt` was written; the fix no longer
    // fixes a red main, so nothing holds the requeue back.
    world
        .store
        .append_event(
            victim,
            "ci.cancelled_for_fix",
            &serde_json::json!({"run": 7, "for": fix.to_string()}),
        )
        .unwrap();
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    world.run(victim);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    assert_eq!(world.code_host.run_acts().len(), 1);
    assert_eq!(world.code_host.run_acts()[0].0, "rerun");
    assert_eq!(world.code_host.run_acts()[0].1.run, 7);
}

#[test]
fn an_old_cancelled_run_is_not_requeued_after_the_pr_head_moves() {
    let (world, victim, fix) = waiting_fix();
    world.run(fix);
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    // GitHub has moved on, regardless of what the ticket's previous push said.
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c-new"), CheckState::Pending, 1),
        )
        .unwrap();
    world.run(victim);
    assert!(
        !world
            .code_host
            .run_acts()
            .iter()
            .any(|(act, _)| *act == "rerun")
    );
    let events = world.store.events(victim).unwrap();
    let ended = events
        .iter()
        .find(|event| event.name == "ci.requeued")
        .unwrap();
    assert_eq!(ended.payload["reason"], "run is not on the PR head");
}

#[test]
fn cancelled_run_dependency_failure_does_not_merge_main() {
    let world = World::new();
    let victim = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(victim);
    let mut failed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    failed.checks[0].run = Some(RunAttempt {
        run: 17,
        attempt: 1,
    });
    failed.checks[0].conclusion = Some("failure".into());
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world
        .code_host
        .put_commit_run("c1", commit_run(17, "completed", Some("cancelled")));
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert!(matches!(world.run(victim).outcome, Outcome::Wait { .. }));
    assert!(!world.record(victim).contains(&"wait_ci.rerun".to_string()));
    // The cancelled run has its one rerun, which is no flake rerun.
    assert_eq!(world.code_host.reruns(), vec![sha("c1")]);
    assert!(
        !world
            .record(victim)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );
    assert!(!world.record(victim).contains(&"parked".to_string()));
}

#[test]
fn cancelled_for_fix_then_moved_head_and_queued_run_never_parks() {
    let (world, victim, fix) = waiting_fix();
    world.run(fix);
    world.git.set_head(sha("c1"));
    let mut failed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    failed.checks[0].run = Some(RunAttempt { run: 7, attempt: 1 });
    failed.checks[0].conclusion = Some("failure".into());
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert!(matches!(world.run(victim).outcome, Outcome::Wait { .. }));
    assert!(!world.record(victim).contains(&"wait_ci.rerun".to_string()));
    assert!(world.code_host.reruns().is_empty());
    assert!(
        !world
            .record(victim)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );
    // The head moves independently, and its workflow has not started a job.
    world
        .store
        .append_event(victim, "push.done", &serde_json::json!({"commit":"c-new"}))
        .unwrap();
    world.git.set_head(sha("c-new"));
    let mut queued = FakeCodeHost::snapshot_at(&sha("c-new"), CheckState::Pending, 1);
    queued.checks.clear();
    world.code_host.set_pr(PrNumber(1), queued).unwrap();
    world
        .code_host
        .put_commit_run("c-new", commit_run(18, "pending", None));
    world
        .store
        .set_fixes_main(fix, false, "surveyor", None)
        .unwrap();
    world.clock.advance(CI_START + Duration::from_secs(90));
    assert!(matches!(world.run(victim).outcome, Outcome::Wait { .. }));
    assert!(
        !world
            .code_host
            .run_acts()
            .iter()
            .any(|(act, _)| *act == "rerun")
    );
    let names = world.record(victim);
    assert!(
        names
            .iter()
            .filter(|name| name.as_str() == "wait_ci.merged_main_before_rerun")
            .count()
            <= 1
    );
    assert!(!names.contains(&"parked".to_string()));
}

#[test]
fn queued_workflow_without_checks_prevents_ci_missing() {
    for status in ["pending", "queued", "waiting", "requested"] {
        let world = World::new();
        let victim = world.ticket(TicketKind::Task, &[]);
        world.code_host.open_with(CheckState::Pending);
        world.run(victim);
        let mut snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
        snapshot.checks.clear();
        world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
        world
            .code_host
            .put_commit_run("c1", commit_run(17, status, None));
        world.clock.advance(CI_START + Duration::from_secs(90));
        assert!(
            matches!(world.run(victim).outcome, Outcome::Wait { .. }),
            "{status}"
        );
        assert!(
            !world.record(victim).contains(&"parked".to_string()),
            "{status}"
        );
    }
}
