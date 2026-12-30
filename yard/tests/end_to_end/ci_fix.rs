//! Yardd's own CI fix round after a failed rerun (repos.md,
//! `rerun_failed_checks`; t-847, D-847-1).

use crate::StoreConfig;
use super::*;

const TEST: &str = "widget::holds_three";

/// A log of `lines` numbered lines that ends with the libtest failure of
/// [`TEST`].
fn long_log(lines: usize) -> String {
    let mut log: String = (1..=lines).map(|n| format!("line {n}\n")).collect();
    log.push_str(&format!("test {TEST} ... FAILED\n"));
    log
}

/// A ticket whose `ci` failed on `c1` and again on the attempt its rerun
/// asked for, with `log` as the failed job's log. The pass after it is the
/// caller's.
fn failed_after_rerun(world: &World, log: &str) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(world, ticket, 1, "c1", CheckState::Pending);
    world.code_host.add_failed_log(&sha("c1"), "ci", log);
    let failed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    ticket
}

fn fixes(world: &World) -> Vec<yard::ports::job_runner::JobSpec> {
    world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect()
}

fn ci_park(report: Report) -> yard::conductor::ParkReport {
    let Outcome::Park(report) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    report
}

/// Another ticket whose CI asked a rerun of `commit` for [`TEST`].
fn failed_elsewhere(world: &World, commit: &str) -> TicketId {
    let other = world.ticket(TicketKind::Task, &[]);
    world.append(
        other,
        &Event::RerunRequested {
            checks: Vec::new(),
            commit: sha(commit),
            tests: vec![TEST.to_string()],
            runs: Vec::new(),
        },
    );
    other
}

#[test]
fn a_failed_rerun_whose_tests_fail_nowhere_else_sends_one_fix_with_the_tests_and_log_tail() {
    let world = World::new().parking_ci();
    let ticket = failed_after_rerun(&world, &long_log(250));
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let record = world.record(ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    let sent = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "ci_fix.sent")
        .expect("ci_fix.sent");
    assert_eq!(sent.payload["tests"], serde_json::json!([TEST]));
    assert_eq!(sent.payload["checks"], serde_json::json!(["ci"]));
    assert_eq!(sent.payload["commit"], "c1");

    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("## CI failed"), "{brief}");
    assert!(brief.contains("Failed checks: ci."), "{brief}");
    assert!(brief.contains(&format!("Failed tests: {TEST}.")), "{brief}");
    assert!(
        brief.contains(
            "Merge main first if it moved. Find the cause and fix the change or the test. \
             If the failure is not this change's, say so and change nothing."
        ),
        "{brief}"
    );
    // The last 200 lines of the log: its failure line and 199 before it.
    assert!(brief.contains("line 52\n"), "{brief}");
    assert!(!brief.contains("line 51\n"), "{brief}");
    assert!(
        brief.contains(&format!("test {TEST} ... FAILED")),
        "{brief}"
    );
    assert!(fixes[0].findings.is_empty());
    // After the fix the head goes on as any fix round's: checked, pushed.
    let after = record.iter().position(|name| name == "fix.done").unwrap();
    assert!(
        record[after..].contains(&"push.done".to_string()),
        "{record:?}"
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
}

/// A pipeline with no `fix_ci` job writes no `wait_ci.failed`, yet its
/// failed test is recorded for the failure groups, and a closed flake
/// ticket of the test opens again (t-1213, D-1213-1).
#[test]
fn a_pipeline_with_no_fix_ci_records_the_failed_test_for_the_failure_groups() {
    let world = World::new().parking_ci();
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: format!("Flaky test: {TEST}"),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    world.store.close_ticket(flake).unwrap();
    let ticket = failed_after_rerun(&world, &long_log(3));

    world.run(ticket);

    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().all(|event| event.name != "wait_ci.failed"));
    let noted: Vec<_> = events
        .iter()
        .filter(|event| event.name == "ci.tests_failed")
        .collect();
    assert_eq!(noted.len(), 1, "{:?}", world.record(ticket));
    assert_eq!(noted[0].payload["tests"], serde_json::json!([TEST]));
    assert_eq!(noted[0].payload["commit"], "c1");
    assert_eq!(world.store.ticket(flake).unwrap().state, TicketState::Open);

    // A second ticket failing the same test groups with it.
    let other = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .note_failed_tests(other, "c9", &[TEST.to_string()], &[])
        .unwrap();
    let posts = world
        .store
        .group_failures(REPO, 24 * 60 * 60 * 1000)
        .unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(
        posts[0].body.contains(&format!("Test: {TEST}\n")),
        "{}",
        posts[0].body
    );
}

#[test]
fn the_rounds_head_failing_ci_again_parks_ci_failed_with_no_second_round() {
    let world = World::new().parking_ci();
    let ticket = failed_after_rerun(&world, &long_log(3));
    world.run(ticket);
    assert_eq!(fixes(&world).len(), 1);
    assert_eq!(world.git.pushed().last(), Some(&sha("c2")));

    // The round's head fails, and fails its rerun too.
    world
        .code_host
        .add_failed_log(&sha("c2"), "ci", &long_log(3));
    let failed = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 1);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.run(ticket);
    let failed = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let report = ci_park(world.run(ticket));
    assert_eq!(report.seen, "failed checks after a rerun: ci");
    assert_eq!(fixes(&world).len(), 1);
    let record = world.record(ticket);
    let sent = record.iter().filter(|name| *name == "ci_fix.sent").count();
    assert_eq!(sent, 1, "{record:?}");
}

#[test]
fn a_failure_in_another_repo_does_not_stop_the_fix() {
    let world = World::new().parking_ci();
    let other = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "other-repo".to_string(),
            title: "Other repo failure".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    world.append(
        other,
        &Event::RerunRequested {
            checks: Vec::new(),
            commit: sha("z1"),
            tests: vec![TEST.to_string()],
            runs: Vec::new(),
        },
    );
    let ticket = failed_after_rerun(&world, &long_log(3));
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(fixes(&world).len(), 1);
}

#[test]
fn unread_history_waits_then_distinguishes_related_and_unrelated_failures() {
    for related in [false, true] {
        let world = World::new().parking_ci();
        let other = failed_elsewhere(&world, "z1");
        let ticket = failed_after_rerun(&world, &long_log(3));
        if related {
            world.git.add_commit("z1", "c1");
        }
        world.git.fail_ancestry_reads(1);
        let first = world.run(ticket);
        assert!(
            matches!(
                first.outcome,
                Outcome::Wait {
                    on: Wait::CiHistoryRead,
                    ..
                }
            ),
            "{first:?}"
        );
        assert!(fixes(&world).is_empty());
        let next = world.run(ticket);
        if related {
            assert!(!matches!(next.outcome, Outcome::Park(_)), "{next:?}");
            assert_eq!(fixes(&world).len(), 1);
        } else {
            assert_eq!(
                ci_park(next).seen,
                format!("shared failure: {TEST} also on {other}")
            );
            assert!(fixes(&world).is_empty());
        }
    }
}

#[test]
fn availability_and_lost_claim_errors_do_not_park_as_unread_history() {
    let errors = [
        PortError::HostDown {
            host: "worker".into(),
        },
        PortError::NoTools {
            host: "worker".into(),
        },
        PortError::RateLimited {
            port: "git",
            wait: Duration::from_secs(7),
            message: "held".into(),
            held_by: yard::ports::HeldBy::Port,
        },
        PortError::ClaimLost {
            port: "git",
            message: "claim lost".into(),
        },
        PortError::LockLost { port: "git" },
    ];
    for error in errors {
        let world = World::new().parking_ci();
        failed_elsewhere(&world, "z1");
        let ticket = failed_after_rerun(&world, &long_log(3));
        world.git.ancestry_error(Some(error.clone()));
        for _ in 0..3 {
            let result = world.conductor("lane-a").run(ticket);
            match &error {
                PortError::HostDown { .. } => assert!(matches!(
                    result.unwrap().outcome,
                    Outcome::Wait {
                        on: Wait::HostDown(_),
                        ..
                    }
                )),
                PortError::NoTools { .. } => assert!(matches!(
                    result.unwrap().outcome,
                    Outcome::Wait {
                        on: Wait::NoTools(_),
                        ..
                    }
                )),
                PortError::RateLimited { .. } => assert!(matches!(
                    result.unwrap().outcome,
                    Outcome::Wait {
                        on: Wait::Held(_, _),
                        ..
                    }
                )),
                PortError::ClaimLost { .. } | PortError::LockLost { .. } => assert!(
                    matches!(result, Err(ConductorError::Port(ref actual)) if actual == &error)
                ),
                _ => unreachable!(),
            }
            assert!(
                !world
                    .record(ticket)
                    .contains(&"ci.history_read".to_string())
            );
            assert!(fixes(&world).is_empty());
        }
    }
}

#[test]
fn persistent_unread_history_parks_on_the_third_pass() {
    let world = World::new().parking_ci();
    failed_elsewhere(&world, "z1");
    let ticket = failed_after_rerun(&world, &long_log(3));
    world.git.fail_ancestry_reads(3);
    for _ in 0..2 {
        let report = world.run(ticket);
        assert!(
            matches!(
                report.outcome,
                Outcome::Wait {
                    on: Wait::CiHistoryRead,
                    ..
                }
            ),
            "{report:?}"
        );
        assert!(fixes(&world).is_empty());
    }
    let report = ci_park(world.run(ticket));
    assert!(report.seen.contains("history read failed"), "{report:?}");
    assert!(fixes(&world).is_empty());
}

#[test]
fn a_pass_without_a_history_failure_breaks_the_streak() {
    let world = World::new().parking_ci();
    failed_elsewhere(&world, "z1");
    let ticket = failed_after_rerun(&world, &long_log(3));
    world.git.fail_ancestry_reads(3);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::CiHistoryRead,
            ..
        }
    ));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 2),
        )
        .unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2),
        )
        .unwrap();
    for _ in 0..2 {
        let report = world.run(ticket);
        assert!(
            matches!(
                report.outcome,
                Outcome::Wait {
                    on: Wait::CiHistoryRead,
                    ..
                }
            ),
            "{report:?}"
        );
    }
    assert!(fixes(&world).is_empty());
}

#[test]
fn branch_walk_over_500_commits_still_uses_the_ancestry_fallback() {
    let world = World::new().parking_ci();
    failed_elsewhere(&world, "z1");
    let ticket = failed_after_rerun(&world, &long_log(3));
    world.git.add_commit("z1", "c1");
    let mut parent = "c1".to_string();
    for n in 0..500 {
        let next = format!("long{n}");
        world.git.add_commit(&parent, &next);
        parent = next;
    }
    world.git.add_commit(&parent, "base");
    let report = world.run(ticket);
    assert!(
        !matches!(
            report.outcome,
            Outcome::Park(_)
                | Outcome::Wait {
                    on: Wait::CiHistoryRead,
                    ..
                }
        ),
        "{report:?}"
    );
    assert_eq!(fixes(&world).len(), 1);
}

#[test]
fn a_test_that_failed_on_an_unrelated_head_within_six_hours_parks_with_the_shared_list() {
    let world = World::new().parking_ci();
    let a = failed_elsewhere(&world, "z1");
    let b = failed_elsewhere(&world, "z2");
    world.clock.advance(Duration::from_secs(5 * 60 * 60));
    let ticket = failed_after_rerun(&world, &long_log(3));
    let report = ci_park(world.run(ticket));
    assert_eq!(
        report.seen,
        format!("shared failure: {TEST} also on {a}, {b}")
    );
    assert!(fixes(&world).is_empty());
    assert!(!world.record(ticket).contains(&"ci_fix.sent".to_string()));
}

/// A failure older than six hours, or on a head that holds this branch's
/// commits, is not shared.
#[test]
fn an_old_failure_or_one_on_a_related_head_is_not_shared() {
    let world = World::new().parking_ci();
    failed_elsewhere(&world, "z1");
    world.clock.advance(Duration::from_secs(7 * 60 * 60));
    // A ticket built on this branch failed it on `c1`, a commit of ours.
    failed_elsewhere(&world, "c1");
    let ticket = failed_after_rerun(&world, &long_log(3));
    world.run(ticket);
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
    assert_eq!(fixes(&world).len(), 1);
}

#[test]
fn a_check_that_is_not_an_actions_job_parks_as_today() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failed_not_actions("c1"))
        .unwrap();
    let report = ci_park(world.run(ticket));
    assert_eq!(
        report.seen,
        "failed checks that are not GitHub Actions jobs and cannot be rerun: ci"
    );
    assert!(fixes(&world).is_empty());
    assert!(world.code_host.reruns().is_empty());
    assert!(!world.record(ticket).contains(&"ci_fix.sent".to_string()));
}

/// D-847-1 (1): a failed Actions job beside a check with no log sends the
/// round with the logs there are, naming the other as having none.
#[test]
fn mixed_checks_send_the_round_and_name_the_one_with_no_log() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", "error: could not compile\n");
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    let mut other = failed_not_actions("c1").checks.remove(0);
    other.name = "buildkite".to_string();
    snapshot.checks.push(other);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.run_with(ticket, |repo| repo.rerun_failed_checks = false);
    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(
        brief.contains("buildkite: failed, no log available."),
        "{brief}"
    );
    assert!(
        brief.contains("Failed tests: no test names could be read; read the log."),
        "{brief}"
    );
    assert!(brief.contains("error: could not compile"), "{brief}");
    assert!(world.code_host.reruns().is_empty());
}

/// A world on a file, so a fix job can end through a second connection as
/// `yard job end` does, and a ticket whose CI fix round's job reports that
/// the failure is not the change's. Returns the database's path too.
fn not_this_change_world(name: &str) -> (World, TicketId, std::path::PathBuf) {
    let dir = passes_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let world = World {
        passes: dir,
        clock: clock.clone(),
        store: Store::open(&path, clock.clone()).unwrap(),
        code_host: FakeCodeHost::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
        pipelines: parking_ci_pipelines(),
    };
    let ticket = failed_after_rerun(&world, &long_log(3));
    let reason = "x".repeat(400);
    let form = serde_json::json!({
        "changed": "nothing",
        "check": "none run",
        "left_out": "none",
        "weakened": "none",
        "not_this_change": reason,
    })
    .to_string();
    world.jobs.through_tool_for(&[JobKind::Fix]);
    let hook = path.clone();
    world.jobs.on_start(JobKind::Fix, move |key| {
        Store::open(&hook, clock.clone())
            .unwrap()
            .end_job_with_form(ticket, Some(key), key, "done", &form)
            .unwrap();
    });
    world.git.leave_unchanged();
    (world, ticket, path)
}

#[test]
fn a_fix_job_that_says_the_failure_is_not_the_changes_parks() {
    let (world, ticket, _) = not_this_change_world("ci-fix");
    let report = ci_park(world.run(ticket));
    assert_eq!(report.step, Step::Fix);
    assert_eq!(
        report.seen,
        format!(
            "CI failed on ci; fix job: not this change's: {}",
            "x".repeat(300)
        )
    );
    assert_eq!(fixes(&world).len(), 1);
    assert_eq!(world.git.pushed(), [sha("c1")]);
    // The park is written in the transaction of `fix.done`: the job's report
    // is not lost to a pass that dies between them.
    let record = world.record(ticket);
    let done = record.iter().position(|name| name == "fix.done").unwrap();
    assert_eq!(record[done + 1], "parked", "{record:?}");
    assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
}

#[test]
fn a_rerun_not_yet_possible_waits_and_one_refused_sends_the_ci_fix_round_naming_the_refusal() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    world.code_host.answer_next_rerun(Rerun::NotYet);
    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::FailedRunNotDone,
        }
    );

    // A refused rerun goes on as if it had failed: yardd sends its own CI
    // fix round, whose event names the refusal (D-847-1).
    world.code_host.answer_next_rerun(Rerun::Refused(
        "403: Must have admin rights to Repository.".to_string(),
    ));
    world.run(ticket);
    let events = world.store.events(ticket).unwrap();
    let sent = events
        .iter()
        .find(|event| event.name == "ci_fix.sent")
        .expect("the CI fix round");
    assert_eq!(
        sent.payload["refused"],
        "403: Must have admin rights to Repository."
    );
    // Not retried: only one rerun was asked, and neither is recorded.
    assert!(world.code_host.reruns().is_empty());
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "wait_ci.rerun")
    );
}

/// A branch that diverged from another ticket's after a commit they share
/// (main-X-Y here, main-X-Z there) is related to it: the shared test is not
/// a failure on an unrelated head.
#[test]
fn a_head_that_shares_an_early_branch_commit_but_diverged_is_related() {
    let world = World::new().parking_ci();
    let ticket = failed_after_rerun(&world, &long_log(3));
    // Our pushed head c1 sits on `x`, which the other head z1 sits on too.
    world.git.add_commit("x", "c0");
    world.git.add_commit("c1", "x");
    world.git.add_commit("z1", "x");
    failed_elsewhere(&world, "z1");
    world.run(ticket);
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
    assert_eq!(fixes(&world).len(), 1);
}

/// The same failure on a head that shares nothing of ours is shared.
#[test]
fn a_head_on_its_own_commits_is_unrelated() {
    let world = World::new().parking_ci();
    let ticket = failed_after_rerun(&world, &long_log(3));
    world.git.add_commit("x", "c0");
    world.git.add_commit("c1", "x");
    world.git.add_commit("y", "c0");
    world.git.add_commit("z1", "y");
    let other = failed_elsewhere(&world, "z1");
    let report = ci_park(world.run(ticket));
    assert_eq!(
        report.seen,
        format!("shared failure: {TEST} also on {other}")
    );
    assert!(fixes(&world).is_empty());
}

/// D-847-1 (4): the round limit stops the CI fix round; the user sees that
/// brake's park with the note, and nothing is sent or recorded.
#[test]
fn the_round_limit_stops_the_ci_fix_round_with_its_note() {
    let world = World::new().parking_ci();
    let ticket = world.moved(Moved {
        rounds_before: 5,
        ..Moved::default()
    });
    rerun_then(&world, ticket, 1, "c1", CheckState::Pending);
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", &long_log(3));
    let failed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::RoundLimit);
    assert!(
        report.seen.starts_with("round 6 would start"),
        "{}",
        report.seen
    );
    assert!(
        report
            .seen
            .ends_with("(was about to send a CI fix round for ci)"),
        "{}",
        report.seen
    );
    assert!(fixes(&world).is_empty());
    assert!(!world.record(ticket).contains(&"ci_fix.sent".to_string()));
}

/// D-847-1 (4): the spend brake stops the CI fix round: `spend.stopped`
/// carries the note, and nothing is sent or recorded.
#[test]
fn the_spend_brake_stops_the_ci_fix_round_with_its_note() {
    let world = World::new().parking_ci();
    let spend = |id: TicketId, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        let usage = yard::ports::job_runner::Usage {
            cost_usd: Some(cost_usd),
            cost_estimated: Some(false),
            ..Default::default()
        };
        world
            .store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for _ in 0..3 {
        let merged = world.ticket(TicketKind::Task, &[]);
        spend(merged, 1.0);
        world
            .store
            .append_event(
                merged,
                "merge.done",
                &serde_json::json!({"pr": 1, "commit": "m"}),
            )
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let ticket = failed_after_rerun(&world, &long_log(3));
    spend(ticket, 1000.0);
    let _ = world.conductor("lane-a").run(ticket);
    let events = world.store.events(ticket).unwrap();
    let stop = events
        .iter()
        .find(|event| event.name == "spend.stopped")
        .expect("spend.stopped");
    assert_eq!(
        stop.payload["note"],
        "(was about to send a CI fix round for ci)"
    );
    assert!(events.iter().all(|event| event.name != "ci_fix.sent"));
    assert!(fixes(&world).is_empty());
}

/// The job's report and the park are one transaction: a park that cannot be
/// written leaves no `fix.done`, so the next pass reads the report again and
/// parks with it, instead of going on with the round over.
#[test]
fn a_park_that_cannot_be_written_rolls_back_fix_done_and_the_retry_parks_with_the_report() {
    let (world, ticket, path) = not_this_change_world("ci-fix-rollback");
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER reject_park BEFORE INSERT ON events WHEN NEW.name = 'parked'
             BEGIN SELECT RAISE(ABORT, 'injected: no park'); END;",
        )
        .unwrap();
    let failed = world.conductor("lane-a").run(ticket);
    assert!(failed.is_err(), "{failed:?}");
    let record = world.record(ticket);
    assert!(!record.contains(&"fix.done".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");

    other.execute_batch("DROP TRIGGER reject_park").unwrap();
    let report = ci_park(world.run(ticket));
    assert_eq!(
        report.seen,
        format!(
            "CI failed on ci; fix job: not this change's: {}",
            "x".repeat(300)
        )
    );
    let record = world.record(ticket);
    let done = record.iter().position(|name| name == "fix.done").unwrap();
    assert_eq!(record[done + 1], "parked", "{record:?}");
    assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
}

/// A failed check whose log GitHub no longer holds, or has no job for, is
/// named as having none beside the one whose log is there (D-847-1 (1)).
#[test]
fn a_check_whose_log_is_empty_or_missing_is_named_as_having_no_log() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", &long_log(3));
    world.code_host.add_failed_log(&sha("c1"), "lint", "  \n");
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    for name in ["lint", "docs"] {
        let mut other = snapshot.checks[0].clone();
        other.name = name.to_string();
        snapshot.checks.push(other);
    }
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.run_with(ticket, |repo| repo.rerun_failed_checks = false);
    let sent = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "ci_fix.sent")
        .expect("ci_fix.sent");
    assert_eq!(sent.payload["checks"], serde_json::json!(["ci"]));
    assert_eq!(sent.payload["no_log"], serde_json::json!(["lint", "docs"]));
    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("lint: failed, no log available."), "{brief}");
    assert!(brief.contains("docs: failed, no log available."), "{brief}");
    assert!(brief.contains(&format!("Failed tests: {TEST}.")), "{brief}");
}

/// A failed Actions job whose log is gone still gets the round, named as
/// having none; only a failure with no Actions job parks (D-847-1 (1)).
#[test]
fn an_actions_job_whose_log_is_empty_still_sends_the_round_naming_it() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world.code_host.add_failed_log(&sha("c1"), "ci", "");
    let failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.run_with(ticket, |repo| repo.rerun_failed_checks = false);
    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("ci: failed, no log available."), "{brief}");
    assert!(brief.contains("no test names could be read"), "{brief}");
}

/// The round's head that fails again parks and records its failed tests, so
/// a later ticket failing the same test on its own commits parks with the
/// shared list instead of sending a fix.
#[test]
fn a_head_that_parks_after_the_round_is_evidence_for_the_next_tickets_failure() {
    let world = World::new().parking_ci();
    let first = failed_after_rerun(&world, &long_log(3));
    let sent = world.run_with(first, |repo| repo.rerun_failed_checks = false);
    assert_eq!(fixes(&world).len(), 1, "{sent:?}");
    world
        .code_host
        .add_failed_log(&sha("c2"), "ci", &long_log(3));
    let failed = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 1);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    ci_park(world.run_with(first, |repo| repo.rerun_failed_checks = false));
    let seen = world
        .store
        .events(first)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "ci_failed.seen")
        .expect("ci_failed.seen");
    assert_eq!(seen.payload["commit"], "c2");
    assert_eq!(seen.payload["tests"], serde_json::json!([TEST]));

    // The next ticket, on commits of its own, fails the same test.
    let second = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run_with(second, |repo| repo.rerun_failed_checks = false);
    let head = world
        .store
        .events(second)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "push.done")
        .map(|event| event.payload["commit"].as_str().unwrap().to_string())
        .expect("push.done");
    // The fake chains every push onto the last; this branch is cut from main.
    world.git.add_commit(&head, "m0");
    world
        .code_host
        .add_failed_log(&sha(&head), "ci", &long_log(3));
    let failed = FakeCodeHost::snapshot_at(&sha(&head), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(2), failed).unwrap();
    let report = ci_park(world.run_with(second, |repo| repo.rerun_failed_checks = false));
    assert_eq!(
        report.seen,
        format!("shared failure: {TEST} also on {first}")
    );
}

/// A branch that merged another ticket's branch as its second parent holds
/// that branch's commits: a head built on them is related, not a shared
/// failure.
#[test]
fn a_head_on_a_branch_merged_as_a_second_parent_is_related() {
    let world = World::new().parking_ci();
    let ticket = failed_after_rerun(&world, &long_log(3));
    // c1 merges main (m1) and the unmerged branch x; z1 sits on x.
    world.git.add_commit("x", "c0");
    world.git.add_commit("c1", "m1");
    world.git.set_parents("c1", &["m1", "x"]);
    world.git.add_commit("z1", "x");
    failed_elsewhere(&world, "z1");
    world.run(ticket);
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
    assert_eq!(fixes(&world).len(), 1);
}

/// A CI failure that is a stale quarantine entry, a test renamed or deleted
/// with its entry left, goes to the fix round on its first failure, with no
/// rerun asked and no merge of main, and never groups with another ticket's
/// stale entry as one failing test (t-1252).
#[test]
fn a_stale_quarantine_entry_goes_to_the_fix_with_no_rerun_and_never_groups() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    let entry = "scripts/quarantine/app/ui::cards::tests::a_card";
    let log = format!(
        "quarantine-skips: error: {entry} names no test in the app workspace; \
         rename it to the test's new full name or delete it\n"
    );
    world.code_host.add_failed_log(&sha("c1"), "ci", &log);

    world.run(ticket);

    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.rerun".to_string()), "{record:?}");
    assert!(
        !record.iter().any(|name| name.contains("merged_main")),
        "{record:?}"
    );
    assert_eq!(fixes(&world).len(), 1, "{record:?}");
    let stale = format!("stale quarantine entry {entry}");
    let events = world.store.events(ticket).unwrap();
    let noted: Vec<_> = events
        .iter()
        .filter(|event| event.name == "ci.tests_failed")
        .collect();
    assert_eq!(noted.len(), 1, "{record:?}");
    assert_eq!(noted[0].payload["tests"], serde_json::json!([stale]));

    let other = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .note_failed_tests(other, "c9", std::slice::from_ref(&stale), &[])
        .unwrap();
    let posts = world
        .store
        .group_failures(REPO, 24 * 60 * 60 * 1000)
        .unwrap();
    assert!(posts.is_empty(), "{posts:?}");
}

/// A missed mutant is cleared only by a test the branch lacks: with its line
/// named by `fix_first_pattern`, the failure goes to the fix with no merge of
/// main, though main moved, and no rerun (t-1770).
#[test]
fn a_fix_first_match_goes_to_the_fix_with_no_merge_of_main_or_rerun() {
    let world = World::new().parking_ci();
    let ticket = ci_failed_after_main_moved(&world);
    let mutant = "src/a.rs:12:5: replace f with ()";
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", &format!("MISSED   {mutant}\n"));

    world.run_with(ticket, |repo| {
        // A table that does not load leaves the repo as it was, so the
        // assertions below say what the conductor does with the log.
        if let Ok(mut keyed) = toml::from_str::<yard::config::Repo>(
            "base_branch = \"main\"\ncheck = \"false\"\n\
             fix_first_pattern = '^MISSED +(.+)$'\n",
        ) {
            keyed.pipeline = repo.pipeline.clone();
            *repo = keyed;
        }
    });

    let record = world.record(ticket);
    assert!(
        !record.contains(&"wait_ci.merged_main_before_rerun".to_string()),
        "{record:?}"
    );
    assert!(!record.contains(&"wait_ci.rerun".to_string()), "{record:?}");
    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 1, "{record:?}");
    assert!(fixes[0].brief.contains(mutant), "{}", fixes[0].brief);
}
