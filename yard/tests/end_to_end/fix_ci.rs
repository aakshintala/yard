use super::*;
use yard::StoreConfig;
use yard::ports::job_runner::UNSENT_CHECK_LOG;

// ci-throughput.md, section 3: a CI failure that stands after wait_ci's
// rerun starts a fix_ci job at once, with only the new failures, a rerun for
// a suspected flake and `limit = {alert=3, park=5, reason="ci_failed"}`.

const FLAKY: &str = "widgets::holds_three";

/// The PR at `head` with each check in `failed` failed on attempt `attempt`
/// of Actions run 1.
fn failing(head: &str, failed: &[&str], attempt: u32) -> yard::ports::github::PrSnapshot {
    let mut snapshot = FakeCodeHost::snapshot_at(&sha(head), CheckState::Failed, attempt);
    let check = snapshot.checks[0].clone();
    snapshot.checks = failed
        .iter()
        .map(|name| yard::ports::github::Check {
            name: name.to_string(),
            ..check.clone()
        })
        .collect();
    snapshot
}

/// A ticket whose PR at `c1` failed `ci`, was rerun by wait_ci, and failed
/// `ci` again.
pub(super) fn failed_after_rerun(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "c1", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    assert_eq!(world.run(ticket).outcome, rerun);
    let reads = world.code_host.commit_run_reads("c1");
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "c1", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    assert_eq!(world.code_host.commit_run_reads("c1"), reads + 1);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 2))
        .unwrap();
    ticket
}

fn flake() -> JobOutput {
    JobOutput::Flake {
        what: format!("{FLAKY} passed 20 local runs"),
    }
}

fn payloads(world: &World, ticket: TicketId, name: &str) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    let named = events.into_iter().filter(|e| e.name == name);
    named.map(|e| e.payload).collect()
}

/// The commits of the ticket's `wait_ci.rerun` events, oldest first.
fn reruns(world: &World, ticket: TicketId) -> Vec<String> {
    let reruns = payloads(world, ticket, "wait_ci.rerun");
    reruns
        .iter()
        .map(|p| p["commit"].as_str().unwrap().to_string())
        .collect()
}

fn named_times(record: &[String], name: &str) -> usize {
    record.iter().filter(|seen| *seen == name).count()
}

#[test]
fn a_fix_ci_brief_bounds_a_large_log_without_losing_its_assertion() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let log = format!(
        "{}\nthread 'ui_tests::drawing' panicked: golden drawing differs\n{}\ntest ui_tests::drawing ... FAILED\n",
        "ordinary output\n".repeat(34_000),
        "ordinary output\n".repeat(34_000),
    );
    world.code_host.add_failed_log(&sha("c1"), "ci", &log);
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("golden drawing differs"));
    assert!(brief.len() < 120_000, "brief has {} bytes", brief.len());
    assert!(brief.contains(UNSENT_CHECK_LOG), "{brief}");
    assert!(fixes[0].lane.ci_log.as_ref().unwrap().contains(&log));
}

#[test]
fn a_fix_ci_brief_lists_every_mutant_of_six_shards() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let noise = "ordinary output\n".repeat(20_000);
    for shard in 0..6 {
        let log = format!("{noise}MISSED   src/a.rs:{shard}:1: replace f\n{noise}");
        world.code_host.add_failed_log(&sha("c1"), "ci", &log);
    }
    world.run(ticket);
    let brief = &jobs_of(&world, JobKind::Fix)[0].brief;
    for shard in 0..6 {
        assert!(brief.contains(&format!("src/a.rs:{shard}:1: replace f")));
    }
    assert!(brief.len() < 120_000, "brief has {} bytes", brief.len());
}

#[test]
fn a_fix_ci_brief_keeps_an_early_nextest_assertion() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let log = format!(
        "        FAIL [   0.010s] app ui_tests::drawing\n\n--- STDOUT: app ui_tests::drawing ---\nthread 'ui_tests::drawing' panicked at app/src/ui_tests/support.rs:1:1:\ngolden drawing differs\n{}",
        "later output\n".repeat(201)
    );
    world.code_host.add_failed_log(&sha("c1"), "ci", &log);

    world.run(ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("later output"));
    assert!(
        fixes[0].brief.contains("golden drawing differs"),
        "assertion missing from fix_ci brief"
    );
}

#[test]
fn a_fix_ci_job_receives_the_failed_job_log_before_its_run_ends() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", 1, "ci", "test widgets::count ... FAILED");

    world.run(ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("test widgets::count ... FAILED"), "{brief}");
}

#[test]
fn an_unlisted_failed_job_waits_for_its_log_or_its_run_to_end() {
    for becomes_readable in [true, false] {
        let world = World::new();
        let ticket = failed_after_rerun(&world);
        world.code_host.set_run_going(&sha("c1"), 1);
        assert_eq!(
            world.run(ticket).outcome,
            Outcome::Wait {
                step: Step::Fix,
                on: Wait::FailedRunNotDone,
            }
        );
        assert!(jobs_of(&world, JobKind::Fix).is_empty());
        if becomes_readable {
            world
                .code_host
                .add_unfinished_log(&sha("c1"), "CI", 1, "ci", "failure details");
        } else {
            world.code_host.end_run(&sha("c1"), 1);
        }
        world.run(ticket);
        let fixes = jobs_of(&world, JobKind::Fix);
        assert_eq!(fixes.len(), 1);
        let expected = if becomes_readable {
            "failure details"
        } else {
            "GitHub gave no log"
        };
        assert!(fixes[0].brief.contains(expected), "{}", fixes[0].brief);
    }
}

#[test]
fn an_unlisted_failed_job_waits_even_when_another_log_is_readable() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci", "lint"], 2))
        .unwrap();
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", 1, "ci", "ci failed");
    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            on: Wait::FailedRunNotDone,
        }
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", 1, "lint", "lint failed");
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("ci failed"));
    assert!(fixes[0].brief.contains("lint failed"));
}

#[test]
fn whitespace_only_log_waits_until_the_run_ends() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", 1, "ci", " \n ");
    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            on: Wait::FailedRunNotDone,
        }
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    world.code_host.end_run(&sha("c1"), 1);
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("GitHub no longer has this log"));
}

#[test]
fn an_unreadable_log_waits_until_it_is_readable() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", 1, "ci", "");

    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            on: Wait::FailedRunNotDone,
        }
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    world
        .code_host
        .set_failed_log(&sha("c1"), "ci", "failure details");
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("failure details"));
}

#[test]
fn an_unreadable_log_on_a_finished_run_is_named_missing() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", 1, "ci", "");
    world.run(ticket);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    world.code_host.end_run(&sha("c1"), 1);
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("GitHub no longer has this log"));
}

#[test]
fn a_ci_failure_starts_fix_ci_at_once_with_only_the_new_failures() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    // `lint` fails on a red main too; `test` is the ticket's own.
    world.code_host.set_main_red("m-red", &["lint"]);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["lint", "test"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "lint", "lint: unused import");
    world
        .code_host
        .add_failed_log(&sha("c1"), "test", "test widgets::count ... FAILED");
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["lint", "test"], 2))
        .unwrap();

    world.run(ticket);

    let record = world.record(ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    let failed = record.iter().position(|n| n == "wait_ci.failed").unwrap();
    assert_eq!(record[failed..failed + 2], ["wait_ci.failed", "fix.done"]);
    let failure = &payloads(&world, ticket, "wait_ci.failed")[0];
    assert_eq!(failure["checks"], serde_json::json!(["test"]));
    assert_eq!(failure["commit"], "c1");
    assert_eq!(failure["rerun_failed"], false);
    // No `ci_verdict` here: the failure groups read the test from `tests`
    // (t-1213), `lint`'s forgiven failure left out.
    assert_eq!(failure["tests"], serde_json::json!(["widgets::count"]));
    assert_eq!(payloads(&world, ticket, "fix.done")[0]["node"], "fix_ci");

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("fix_ci round 1"), "{brief}");
    assert!(brief.contains("- `test`"), "{brief}");
    assert!(brief.contains("widgets::count ... FAILED"), "{brief}");
    assert!(!brief.contains("`lint`"), "{brief}");
    assert!(!brief.contains("unused import"), "{brief}");
    // Round 1 carries no earlier handoffs and no cause-first rule.
    assert!(!brief.contains("earlier fix_ci rounds"), "{brief}");
    assert!(!brief.contains("Before any change"), "{brief}");
    // One rerun only: wait_ci's own.
    assert_eq!(world.code_host.reruns(), [sha("c1")]);
}

/// A test that fails its rerun too, with a closed flake ticket of its own,
/// opens that ticket again as the fix job starts (t-1213, D-1213-1).
#[test]
fn build_failed_log_does_not_reopen_or_group_the_test() {
    let world = World::new();
    let flake = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Flaky test: widgets::count".to_string(),
            body: String::new(),
            kind: TicketKind::Bug,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    world
        .store
        .append_event(
            flake,
            "merge.done",
            &serde_json::json!({"pr":42,"commit":"fix-commit"}),
        )
        .unwrap();
    world.store.close_ticket(flake).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 1))
        .unwrap();
    world.code_host.add_failed_log(
        &sha("c1"),
        "test",
        "error: could not compile widget\ntest widgets::count ... FAILED",
    );
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 2))
        .unwrap();
    world.run(ticket);
    let failures = payloads(&world, ticket, "wait_ci.failed");
    assert_eq!(failures.len(), 1);
    assert_eq!(
        failures[0]["build_failed"],
        serde_json::json!(["widgets::count"])
    );
    assert_eq!(
        world.store.ticket(flake).unwrap().state,
        TicketState::Closed
    );
    assert!(payloads(&world, flake, "flake.sighted").is_empty());
    let other = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .append_event(other, "wait_ci.failed", &failures[0])
        .unwrap();
    assert!(
        world
            .store
            .group_failures(REPO, 24 * 60 * 60 * 1000)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_test_failing_its_rerun_reopens_its_closed_flake_ticket() {
    let world = World::new();
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: "Flaky test: widgets::count".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    world.store.close_ticket(flake).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "test", "test widgets::count ... FAILED");
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 2))
        .unwrap();

    world.run(ticket);

    assert_eq!(payloads(&world, ticket, "wait_ci.failed").len(), 1);
    assert_eq!(world.store.ticket(flake).unwrap().state, TicketState::Open);
    let reopened = payloads(&world, flake, "ticket.reopened");
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened[0]["test"], "widgets::count");
    assert_eq!(reopened[0]["on"], ticket.to_string());
}

/// A gate that fails its rerun too still fails CI and gets the fix, and
/// reopens no closed flake ticket of its own or of the summary's.
#[test]
fn a_listed_gate_that_keeps_failing_fails_ci_and_reopens_nothing() {
    let world = World::new();
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: "Flaky test: job:CI/CI".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    world.store.close_ticket(flake).unwrap();
    let gated = |repo: &mut yard::config::Repo| repo.gate_jobs = vec!["CI/CI".to_string()];
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run_with(ticket, gated);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["CI"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log_in(&sha("c1"), "CI", 1, "CI", "the gate says no");
    world.run_with(ticket, gated);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["CI"], 2))
        .unwrap();

    world.run_with(ticket, gated);

    assert_eq!(payloads(&world, ticket, "wait_ci.failed").len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(
        world.store.ticket(flake).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_passed_rerun_on_a_head_lacking_the_flake_fix_does_not_reopen_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.set_failed_tests(&sha("c1"), &[FLAKY]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: format!("Flaky test: {FLAKY}"),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    world
        .store
        .append_event(
            flake,
            "merge.done",
            &serde_json::json!({"pr":42,"commit":"fix-commit"}),
        )
        .unwrap();
    world.store.close_ticket(flake).unwrap();
    world.run(ticket);
    assert_eq!(
        world.store.ticket(flake).unwrap().state,
        TicketState::Closed
    );
    assert_eq!(sightings(&world, ticket).len(), 1);
    assert_eq!(
        payloads(&world, flake, "flake.sighted")[0]["lacks_fix"],
        true
    );
    assert!(payloads(&world, ticket, "flake.filed").is_empty());
}

#[test]
fn an_owed_flake_rerun_already_green_goes_on() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world
        .code_host
        .answer_next_rerun(yard::ports::github::Rerun::NotYet);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            ..
        }
    ));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 3),
        )
        .unwrap();
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

#[test]
fn an_unavailable_flake_rerun_waits_for_pending_then_parks_a_failed_check() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world
        .code_host
        .answer_next_rerun(yard::ports::github::Rerun::NotYet);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            ..
        }
    ));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 3),
        )
        .unwrap();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            ..
        }
    ));
    let mut failed = failing("c1", &["external/status"], 3);
    failed.checks[0].run = None;
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected ci_failed park")
    };
    assert_eq!(park.reason, ParkReason::CiFailed);
    assert!(park.seen.contains("external/status"), "{}", park.seen);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(payloads(&world, ticket, "fix_ci.flake").len(), 1);
}

#[test]
fn an_owed_flake_with_only_a_failed_status_parks_without_a_new_fix() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world
        .code_host
        .answer_next_rerun(yard::ports::github::Rerun::NotYet);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            ..
        }
    ));
    let mut failed = failing("c1", &["external/status"], 3);
    failed.checks[0].run = None;
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected ci_failed park")
    };
    assert_eq!(park.reason, ParkReason::CiFailed);
    assert!(park.seen.contains("external/status"));
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

#[test]
fn an_owed_flake_with_a_missing_verdict_report_parks_on_yard_ci() {
    use yard::ports::github::{CommitRun, RunAttempt};
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world
        .code_host
        .answer_next_rerun(yard::ports::github::Rerun::NotYet);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            ..
        }
    ));
    super::ci_verdict::main_at(&world, "main", 9, &[]);
    let run = RunAttempt { run: 1, attempt: 3 };
    world.code_host.put_commit_run(
        "c1",
        CommitRun {
            workflow: "yard".into(),
            run,
            event: "pull_request".into(),
            status: "completed".into(),
            conclusion: Some("success".into()),
        },
    );
    world
        .code_host
        .set_run_jobs(run, &[("test (linux)", "success")]);
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 3),
        )
        .unwrap();
    let Outcome::Park(park) = super::ci_verdict::verdict_conductor(&world)
        .run(ticket)
        .unwrap()
        .outcome
    else {
        panic!("expected ci_failed park");
    };
    assert_eq!(park.reason, ParkReason::CiFailed);
    assert!(park.seen.contains("yard/ci"), "{}", park.seen);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

#[test]
fn an_unavailable_flake_rerun_then_a_failed_actions_run_starts_a_new_fix() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world
        .code_host
        .answer_next_rerun(yard::ports::github::Rerun::NotYet);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::Fix,
            ..
        }
    ));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 3),
        )
        .unwrap();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            ..
        }
    ));
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 3))
        .unwrap();
    world.run(ticket);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
}

#[test]
fn a_suspected_flake_reruns_once_and_a_pass_records_flake_seen() {
    let world = World::new();
    world.code_host.set_failed_tests(&sha("c1"), &[FLAKY]);
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "c1", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();

    let outcome = world.run(ticket).outcome;
    let reads = world.code_host.commit_run_reads("c1");
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "c1", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    assert_eq!(world.code_host.commit_run_reads("c1"), reads + 1);
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::Rerun
        }
    );
    let record = world.record(ticket);
    let failed = record.iter().position(|n| n == "wait_ci.failed").unwrap();
    assert_eq!(
        record[failed..],
        [
            "wait_ci.failed",
            "fix_ci.flake",
            "fix_ci.rerun_asked",
            "wait_ci.rerun"
        ]
    );
    // wait_ci's rerun, then the flake's: two on the same commit (the fake
    // GitHub lists a commit once).
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
    let suspected = &payloads(&world, ticket, "fix_ci.flake")[0];
    assert_eq!(suspected["commit"], "c1");

    // The rerun passes: the flake is seen and the ticket goes on.
    let snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 3);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    assert_eq!(drive(&world, ticket), Outcome::Done);
    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["test"], FLAKY);
    assert_eq!(seen[0]["source"], "ci");
    let record = world.record(ticket);
    assert_eq!(named_times(&record, "wait_ci.rerun"), 2);
    assert_eq!(named_times(&record, "fix.done"), 0);
    // The blocked round counts.
    let report = world.store.rounds_report(Timestamp(0)).unwrap();
    assert_eq!(report.fix_ci_rounds, 1);
}

#[test]
fn repeated_fix_ci_suspicions_keep_the_build_failed_exclusion() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 1))
        .unwrap();
    world.code_host.add_failed_log(
        &sha("c1"),
        "ci",
        "error: could not compile widget\ntest widgets::count ... FAILED",
    );
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 2))
        .unwrap();
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 3))
        .unwrap();
    world.run(ticket);
    let failures = payloads(&world, ticket, "wait_ci.failed");
    assert!(failures.len() >= 3, "{failures:?}");
    for failure in failures {
        assert_eq!(
            failure["build_failed"],
            serde_json::json!(["widgets::count"])
        );
    }
}

#[test]
fn a_second_failure_after_the_flake_rerun_counts_the_round_and_starts_the_next() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 3))
        .unwrap();

    world.run(ticket);

    let record = world.record(ticket);
    let failed = record.iter().position(|n| n == "wait_ci.failed").unwrap();
    assert_eq!(
        record[failed..failed + 6],
        [
            "wait_ci.failed",
            "fix_ci.flake",
            "fix_ci.rerun_asked",
            "wait_ci.rerun",
            "wait_ci.failed",
            "fix.done"
        ]
    );
    // No third rerun: the flake's was the one.
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
    let failures = payloads(&world, ticket, "wait_ci.failed");
    assert_eq!(failures[1]["rerun_failed"], true);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    let brief = &fixes[1].brief;
    assert!(brief.contains("fix_ci round 2"), "{brief}");
    assert!(brief.contains("the rerun failed too"), "{brief}");
}

#[test]
fn the_fix_ci_limit_alerts_at_round_3_and_parks_ci_failed_at_round_5() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    // Every round suspects a flake; the commit is rerun for the first only,
    // so each later suspicion stands as the next round's failure.
    for _ in 0..5 {
        world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    }
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 3))
        .unwrap();

    let mut alerts = Vec::new();
    let report = loop {
        let report = world.run(ticket);
        alerts.extend(report.alerts.clone());
        if matches!(report.outcome, Outcome::Park(_)) {
            break report;
        }
        assert!(alerts.len() < 10, "{:?}", report.outcome);
    };
    let Outcome::Park(park) = report.outcome else {
        unreachable!()
    };
    assert_eq!(park.reason, ParkReason::CiFailed);
    // Rounds 3 and 4 alert, and round 5 with its park.
    assert_eq!(alerts, [3, 4, 5], "{:?}", world.record(ticket));
    let record = world.record(ticket);
    assert_eq!(named_times(&record, "fix_ci.flake"), 4, "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 4);
    // From round 3 the brief asks for the cause before any change, and
    // from round 2 it carries the earlier rounds' handoffs.
    let fixes = jobs_of(&world, JobKind::Fix);
    assert!(!fixes[1].brief.contains("Before any change"));
    assert!(
        fixes[2].brief.contains("Before any change"),
        "{}",
        fixes[2].brief
    );
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
}

#[test]
fn two_fix_ci_jobs_ended_blocked_with_an_unpark_between_count_two_rounds() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    for _ in 0..2 {
        world.jobs.script(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::Blocked(Blocked {
                kind: BlockedKind::Environment,
                text: "the host killed the build".to_string(),
                command: None,
                cwd: None,
                refused: None,
                reading: None,
            }),
        );
    }
    for _ in 0..2 {
        let Outcome::Park(park) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(park.reason, ParkReason::Environment);
        world
            .store
            .append_event(ticket, "unparked", &serde_json::json!({"by": "switchyard"}))
            .unwrap();
    }
    let record = world.record(ticket);
    assert_eq!(named_times(&record, "fix_ci.blocked"), 2, "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
    let events = world.store.events(ticket).unwrap();
    let events: Vec<_> = events
        .iter()
        .map(|row| yard::conductor::Event::from_row(row).unwrap())
        .collect();
    assert_eq!(yard::conductor::Facts::fold(&events).fix_ci_rounds, 2);
}

/// A fix_ci job that ends `blocked` with kind `other` parks as a failed
/// job; the round counts, and the next round's brief carries its handoff.
#[test]
fn a_fix_ci_job_blocked_other_counts_its_round_and_its_handoff_reaches_round_two() {
    let mut world = World::new();
    let dir = hermetic::temp_path("fix-ci-blocked-other");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    world.store = yard::store::Store::open(&path, world.clock.clone()).unwrap();
    let ticket = failed_after_rerun(&world);
    for note in ["tried clearing the cache", "tried pinning the toolchain"] {
        world
            .jobs
            .script(JobKind::Fix, JobState::Failed, JobOutput::None);
        let (path, clock) = (path.clone(), world.clock.clone());
        world.jobs.on_start(JobKind::Fix, move |key| {
            let form = serde_json::json!({
                "blocked": {"kind": "other", "details": "the build needs a tool nobody has"},
                "summary": note,
            });
            yard::store::Store::open(&path, clock)
                .unwrap()
                .end_job_with_form(ticket, Some(key), key, "blocked", &form.to_string())
                .unwrap();
        });
    }
    for _ in 0..2 {
        let Outcome::Park(park) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(park.reason, ParkReason::JobFailed);
        world
            .store
            .append_event(ticket, "unparked", &serde_json::json!({"by": "switchyard"}))
            .unwrap();
    }
    let blocked = payloads(&world, ticket, "fix_ci.blocked");
    let kinds: Vec<_> = blocked
        .iter()
        .map(|p| p["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["other", "other"], "{blocked:?}");
    let events = world.store.events(ticket).unwrap();
    let events: Vec<_> = events
        .iter()
        .map(|row| yard::conductor::Event::from_row(row).unwrap())
        .collect();
    assert_eq!(yard::conductor::Facts::fold(&events).fix_ci_rounds, 2);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert!(!fixes[0].brief.contains("tried clearing the cache"));
    assert!(
        fixes[1].brief.contains("tried clearing the cache"),
        "{}",
        fixes[1].brief
    );
}

/// Round 2 carries the earlier fix_ci rounds' handoffs, whole, and no
/// other job's.
#[test]
fn round_two_carries_the_earlier_fix_ci_handoffs_and_no_other_jobs() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    for _ in 0..2 {
        world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    }
    world.run(ticket);
    let jobs = world.store.jobs(ticket).unwrap();
    let first = jobs.iter().find(|job| job.kind == JobKind::Fix).unwrap();
    let other = jobs.iter().find(|job| job.kind != JobKind::Fix).unwrap();
    let handoff = |text: &str| {
        serde_json::json!({
            "changed": text,
            "rejected": format!("{text}: rejected the retry loop"),
            "traps": format!("{text}: the log hides the seed"),
        })
    };
    world
        .store
        .insert_handoff(
            first.id,
            ticket,
            "fix",
            "blocked",
            &handoff("fix_ci round one"),
        )
        .unwrap();
    world
        .store
        .insert_handoff(
            other.id,
            ticket,
            "build",
            "done",
            &handoff("the build's own"),
        )
        .unwrap();
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"], 3))
        .unwrap();
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert!(fixes.len() >= 2, "{}", fixes.len());
    assert!(!fixes[0].brief.contains("fix_ci round one"));
    // The job's own section, up to the next heading: a new session's base
    // brief carries the build's handoff for its own reasons.
    let brief = &fixes[1].brief;
    let from = brief
        .find("earlier fix_ci rounds")
        .expect("the fix_ci section");
    let rest = &brief[from..];
    let section = &rest[..rest[3..].find("\n## ").map_or(rest.len(), |at| at + 3)];
    assert!(section.contains("earlier fix_ci rounds"), "{section}");
    for part in [
        "fix_ci round one",
        "fix_ci round one: rejected the retry loop",
        "fix_ci round one: the log hides the seed",
    ] {
        assert!(section.contains(part), "{part}: {section}");
    }
    assert!(!section.contains("the build's own"), "{section}");
}

/// A suspected flake whose rerun GitHub does not take yet still counts its
/// round, and the next pass asks again with no new fix job.
#[test]
fn a_suspected_flake_whose_rerun_is_not_taken_yet_is_counted_and_asked_again() {
    use yard::ports::github::Rerun;
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.code_host.answer_next_rerun(Rerun::NotYet);
    let waiting = Outcome::Wait {
        step: Step::Fix,
        on: Wait::FailedRunNotDone,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    assert_eq!(payloads(&world, ticket, "fix_ci.flake").len(), 1);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(payloads(&world, ticket, "fix_ci.flake").len(), 1);
    // wait_ci's own rerun, then the flake's.
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
}

/// A rerun GitHub refuses parks `ci_failed` with the round counted; after
/// the unpark the rerun is asked for again, with no new fix job.
#[test]
fn a_refused_flake_rerun_parks_with_its_round_counted() {
    use yard::ports::github::Rerun;
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world
        .code_host
        .answer_next_rerun(Rerun::Refused("the run is too old".to_string()));
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.reason, ParkReason::CiFailed);
    assert_eq!(payloads(&world, ticket, "fix_ci.flake").len(), 1);
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "switchyard"}))
        .unwrap();
    world.run(ticket);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
}

/// A suspected flake in the fourth round whose rerun GitHub does not take
/// yet is asked again, not parked at the fifth-round limit (F-4212, F-4213).
#[test]
fn an_owed_flake_rerun_in_round_four_is_asked_again_not_parked() {
    use yard::ports::github::Rerun;
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    for (job, commit) in [(1, "f1"), (2, "f2"), (3, "f3")] {
        let event = serde_json::json!({
            "job": job, "commit": commit, "round": job,
            "node": "fix_ci", "findings": [], "unclaimed": [],
            "evidence_notes": [], "claims": []
        });
        world
            .store
            .append_event(ticket, "fix.done", &event)
            .unwrap();
    }
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.code_host.answer_next_rerun(Rerun::NotYet);
    let waiting = Outcome::Wait {
        step: Step::Fix,
        on: Wait::FailedRunNotDone,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    assert_eq!(payloads(&world, ticket, "fix_ci.flake").len(), 1);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// The ask is recorded before GitHub is, with the attempt each failed run
/// was on: a pass that died between GitHub taking the request and
/// `wait_ci.rerun` landing finds the run past that attempt and never sends a
/// second one (F-4114, t-994).
#[test]
fn a_flake_rerun_asked_and_not_recorded_is_not_asked_twice() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    // The first pass dies right after GitHub takes the request.
    world.code_host.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let asked = payloads(&world, ticket, "fix_ci.rerun_asked");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0]["requested"],
        serde_json::json!([{"run": 1, "attempt": 2}])
    );
    assert_eq!(reruns(&world, ticket), ["c1"]);
    // wait_ci's request, then the flake's: a real one past attempt 2.
    assert_eq!(world.code_host.reruns(), [sha("c1"), sha("c1")]);
    // A second request would take this answer and park: it is never sent.
    world
        .code_host
        .answer_next_rerun(yard::ports::github::Rerun::Refused(
            "sent twice".to_string(),
        ));
    // The replay finds the run past its recorded attempt and records it.
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(payloads(&world, ticket, "fix_ci.rerun_asked").len(), 1);
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
    let recorded = payloads(&world, ticket, "wait_ci.rerun");
    assert_eq!(
        recorded[1]["runs"],
        serde_json::json!([{"run": 1, "attempt": 3}])
    );
    assert_eq!(world.code_host.reruns(), [sha("c1"), sha("c1")]);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// A pass that died after recording its ask and before GitHub took it
/// leaves the run on its recorded attempt: the replay sends the request
/// again, not parks (t-994).
#[test]
fn a_flake_rerun_asked_and_not_sent_is_sent_on_replay() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.code_host.fail_before_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert_eq!(payloads(&world, ticket, "fix_ci.rerun_asked").len(), 1);
    assert_eq!(world.code_host.reruns(), [sha("c1")]);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(world.code_host.reruns(), [sha("c1"), sha("c1")]);
    assert_eq!(payloads(&world, ticket, "fix_ci.rerun_asked").len(), 1);
    let recorded = payloads(&world, ticket, "wait_ci.rerun");
    assert_eq!(
        recorded[1]["runs"],
        serde_json::json!([{"run": 1, "attempt": 3}])
    );
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// fix_ci's flake rerun on a run wait_ci already reran (attempt 2) must get a
/// real new attempt, as GitHub's `rerun-failed-jobs` makes (t-994). Today the
/// port's `rerun_failed` adds none past attempt 1, yet fix_ci records the old
/// attempt as its rerun.
#[test]
fn a_flake_rerun_past_attempt_one_gets_a_new_attempt() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(world.code_host.reruns(), [sha("c1"), sha("c1")]);
}

/// An ask recorded before it carried a baseline (no `runs`) cannot tell a
/// new attempt from wait_ci's own rerun, attempt 2 here: it parks.
#[test]
fn a_legacy_flake_rerun_ask_with_no_baseline_parks() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.code_host.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    // The ask again, as an older version wrote it: no `runs` field.
    let legacy = serde_json::json!({"commit": "c1", "declined": false});
    world
        .store
        .append_event(ticket, "fix_ci.rerun_asked", &legacy)
        .unwrap();
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    assert_eq!(reruns(&world, ticket), ["c1"]);
}

/// GitHub takes the rerun of one failed run and refuses another's: every run
/// is asked, the refusal parks `ci_failed` and the ask stays owed, so after
/// the unpark the taken run is read back, not sent again, and the refused one
/// is asked again (F-4556, F-4558).
#[test]
fn a_partly_refused_flake_rerun_parks_and_asks_the_refused_run_again() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.code_host.add_failed_run(&sha("c1"), 2, true);
    world.code_host.add_failed_run(&sha("c1"), 3, true);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.code_host.refuse_rerun_of(2, "the run is too old");
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.reason, ParkReason::CiFailed);
    // Runs 1 and 3 were taken though run 2 was refused between them; the
    // refusal did not stop run 3 from being asked.
    assert_eq!(world.code_host.reruns(), [sha("c1"), sha("c1"), sha("c1")]);
    assert_eq!(reruns(&world, ticket), ["c1"]);
    world.code_host.accept_reruns();
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "switchyard"}))
        .unwrap();
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    // Only run 2 was sent on the replay.
    assert_eq!(world.code_host.reruns().len(), 4);
    let recorded = payloads(&world, ticket, "wait_ci.rerun");
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[1]["runs"].as_array().unwrap().len(), 3);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// An ask an earlier version wrote carries `runs`, the runs past their first
/// attempt (here wait_ci's own rerun, run 1 at attempt 2), not the runs asked
/// of. It is no baseline: it parks, sends nothing and leaves the failed run
/// still on its first attempt for the next ask (F-4625).
#[test]
fn a_legacy_flake_rerun_ask_with_a_runs_list_parks_and_sends_nothing() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.code_host.add_failed_run(&sha("c1"), 2, true);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.code_host.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let sent = world.code_host.reruns().len();
    let legacy = serde_json::json!({
        "commit": "c1", "declined": false, "runs": [{"run": 1, "attempt": 2}]
    });
    world
        .store
        .append_event(ticket, "fix_ci.rerun_asked", &legacy)
        .unwrap();
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    assert_eq!(world.code_host.reruns().len(), sent);
}

/// A ticket whose PR at `c1` failed `test` on `widgets::count` while main had
/// moved: wait_ci merged main as `m1`, checked and pushed it, and CI then
/// failed on `m1` naming `failed_on_m1`, while main moved on again to `m2`.
fn failed_again_after_merge(world: &World, failed_on_m1: &str) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "test", "test widgets::count ... FAILED");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.run(ticket);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    let merges = payloads(world, ticket, "wait_ci.merged_main_before_rerun");
    assert_eq!(merges.len(), 1, "a first failure merges main once");
    assert_eq!(merges[0]["failed"], serde_json::json!(["widgets::count"]));
    world
        .code_host
        .set_pr(PrNumber(1), failing("m1", &["test"], 1))
        .unwrap();
    world.code_host.add_failed_log(
        &sha("m1"),
        "test",
        &format!("test {failed_on_m1} ... FAILED"),
    );
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    ticket
}

/// A closed flake ticket for `widgets::count` whose fix merged as
/// `fix-commit`.
fn closed_flake_with_fix(world: &World) -> TicketId {
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: "Flaky test: widgets::count".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    world
        .store
        .append_event(
            flake,
            "merge.done",
            &serde_json::json!({
                "pr": 42, "commit": "fix-commit"
            }),
        )
        .unwrap();
    world.store.close_ticket(flake).unwrap();

    flake
}

/// A fix merged after this head was made cannot have caused its CI failure.
#[test]
fn a_failure_on_a_head_older_than_the_merged_flake_fix_does_not_reopen_it() {
    let world = World::new();
    let ticket = failed_again_after_merge(&world, "widgets::count");
    let flake = closed_flake_with_fix(&world);

    world.run(ticket);

    assert_eq!(
        world.store.ticket(flake).unwrap().state,
        TicketState::Closed
    );
    assert!(payloads(&world, flake, "ticket.reopened").is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    let sighted = payloads(&world, flake, "flake.sighted");
    assert_eq!(sighted.len(), 1);
    assert_eq!(sighted[0]["commit"], "m1");
    assert_eq!(sighted[0]["lacks_fix"], true);
    assert_eq!(
        payloads(&world, ticket, "wait_ci.merged_main_before_rerun").len(),
        2
    );
}

/// A cancelled run's failure is no sighting of the flake whose fix the
/// head lacks, so the repeat goes to the fix (D-2569-1).
#[test]
fn a_cancelled_failure_on_a_head_lacking_the_flake_fix_is_no_sighting() {
    let world = World::new();
    let ticket = failed_again_after_merge(&world, "widgets::count");
    world
        .code_host
        .add_job_failure(&sha("m1"), "CI/test", &["widgets::count"], true);
    let flake = closed_flake_with_fix(&world);

    world.run(ticket);

    assert!(payloads(&world, flake, "flake.sighted").is_empty());
    assert_eq!(
        payloads(&world, ticket, "wait_ci.merged_main_before_rerun").len(),
        1
    );
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

#[test]
fn a_failure_on_a_head_containing_the_flake_fix_reopens_it() {
    let world = World::new();
    let ticket = failed_again_after_merge(&world, "widgets::count");
    // The failed head is a later descendant, not the fix commit itself.
    world.git.add_commit("m1", "fix-commit");
    let flake = closed_flake_with_fix(&world);
    world.run(ticket);
    assert_eq!(world.store.ticket(flake).unwrap().state, TicketState::Open);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// CI fails on head A with test T, wait_ci merges main into head B, and B
/// fails T again: B goes to the fix, with no second merge of main and no
/// rerun (t-1104).
#[test]
fn a_repeat_of_the_last_heads_ci_failure_goes_to_the_fix_without_merging_main_again() {
    let world = World::new();
    let ticket = failed_again_after_merge(&world, "widgets::count");

    world.run(ticket);

    let record = world.record(ticket);
    assert_eq!(
        named_times(&record, "wait_ci.merged_main_before_rerun"),
        1,
        "{record:?}"
    );
    let failed = record.iter().position(|n| n == "wait_ci.failed").unwrap();
    assert_eq!(record[failed..failed + 2], ["wait_ci.failed", "fix.done"]);
    let failure = &payloads(&world, ticket, "wait_ci.failed")[0];
    assert_eq!(failure["commit"], "m1");
    assert_eq!(failure["checks"], serde_json::json!(["test"]));
    assert_eq!(payloads(&world, ticket, "fix.done")[0]["node"], "fix_ci");
    assert!(!world.git.pushed().contains(&sha("m2")));
    assert!(world.code_host.reruns().is_empty(), "a repeat is no flake");
}

#[test]
fn a_repeated_build_failure_after_main_merge_goes_to_the_fix() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 1))
        .unwrap();
    let log = "error: could not compile widget\ntest widgets::count ... FAILED";
    world.code_host.add_failed_log(&sha("c1"), "test", log);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.run(ticket);
    let merges = payloads(&world, ticket, "wait_ci.merged_main_before_rerun");
    assert_eq!(merges.len(), 1);
    assert_eq!(merges[0]["failed"], serde_json::json!(["widgets::count"]));
    world
        .code_host
        .set_pr(PrNumber(1), failing("m1", &["test"], 1))
        .unwrap();
    world.code_host.add_failed_log(&sha("m1"), "test", log);
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.run(ticket);
    assert_eq!(
        payloads(&world, ticket, "wait_ci.merged_main_before_rerun").len(),
        1
    );
    assert_eq!(payloads(&world, ticket, "fix.done")[0]["node"], "fix_ci");
    assert!(!world.git.pushed().contains(&sha("m2")));
    assert!(world.code_host.reruns().is_empty());
}

/// A failure on the merged head that names none of the tests the head before
/// failed is a new failure: main is merged once more.
#[test]
fn a_different_ci_failure_on_the_merged_head_merges_main_again() {
    let world = World::new();
    let ticket = failed_again_after_merge(&world, "widgets::other");

    world.run(ticket);

    let record = world.record(ticket);
    assert_eq!(
        named_times(&record, "wait_ci.merged_main_before_rerun"),
        2,
        "{record:?}"
    );
    assert!(
        !record.contains(&"wait_ci.failed".to_string()),
        "{record:?}"
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1"), sha("m2")]);
    let merges = payloads(&world, ticket, "wait_ci.merged_main_before_rerun");
    assert_eq!(merges[1]["failed"], serde_json::json!(["widgets::other"]));
}

/// A first failure whose merge of main conflicts is repaired, and the repaired
/// head failing the same test again goes to the fix, with no second merge of
/// main (t-1104).
#[test]
fn a_repeat_after_a_repaired_merge_goes_to_the_fix_without_merging_main_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "test", "test widgets::count ... FAILED");
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });
    world.run(ticket);
    let started = payloads(&world, ticket, "merge.repair_started");
    assert_eq!(started[0]["failed"], serde_json::json!(["widgets::count"]));
    let repaired = payloads(&world, ticket, "merge.repaired");
    assert_eq!(repaired.len(), 1, "{:?}", world.record(ticket));
    let head = sha(repaired[0]["commit"].as_str().unwrap());
    world
        .code_host
        .set_pr(PrNumber(1), failing(&head.0, &["test"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log(&head, "test", "test widgets::count ... FAILED");
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));

    world.run(ticket);

    let record = world.record(ticket);
    assert_eq!(
        named_times(&record, "wait_ci.merged_main_before_rerun"),
        0,
        "{record:?}"
    );
    assert!(record.contains(&"wait_ci.failed".to_string()), "{record:?}");
    assert!(world.code_host.reruns().is_empty(), "a repeat is no flake");
}

/// CI fails on `widgets::count`, wait_ci merges main as `m1`, and while CI
/// runs there main conflicts with it: a repair that names no failure makes a
/// new head, whose CI then fails naming `failed_on_repaired` while main moves
/// on to `m2`. Returns the ticket and the repaired head (t-1587).
fn failed_again_after_conflict_repair(
    world: &World,
    failed_on_repaired: &str,
) -> (TicketId, CommitSha) {
    let ticket = failed_again_after_merge(world, "widgets::count");
    // CI has no result on m1 yet: GitHub shows the conflict and no checks.
    conflict_on(world, "m1");
    conflict_in_widget(world);
    world.run(ticket);
    let started = payloads(world, ticket, "merge.repair_started");
    assert_eq!(started.len(), 1, "{:?}", world.record(ticket));
    let named = started[0].get("failed").and_then(|f| f.as_array());
    assert!(named.is_none_or(|f| f.is_empty()), "{started:?}");
    let repaired = payloads(world, ticket, "merge.repaired");
    assert_eq!(repaired.len(), 1, "{:?}", world.record(ticket));
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    assert_eq!(world.git.pushed().last(), Some(&head));
    world
        .code_host
        .set_pr(PrNumber(1), failing(&head.0, &["test"], 1))
        .unwrap();
    world.code_host.add_failed_log(
        &head,
        "test",
        &format!("test {failed_on_repaired} ... FAILED"),
    );
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    (ticket, head)
}

/// The same test failing again after a conflict repair between the two
/// failures goes to fix_ci, with no second merge of main (t-1587).
#[test]
fn a_repeat_after_a_conflict_repair_goes_to_fix_ci_without_merging_main_again() {
    let world = World::new();
    let (ticket, head) = failed_again_after_conflict_repair(&world, "widgets::count");

    world.run(ticket);

    let record = world.record(ticket);
    assert_eq!(
        named_times(&record, "wait_ci.merged_main_before_rerun"),
        1,
        "{record:?}"
    );
    let failed = record.iter().position(|n| n == "wait_ci.failed").unwrap();
    assert_eq!(record[failed..failed + 2], ["wait_ci.failed", "fix.done"]);
    let failure = &payloads(&world, ticket, "wait_ci.failed")[0];
    assert_eq!(failure["commit"], head.0);
    let fixes = payloads(&world, ticket, "fix.done");
    assert_eq!(fixes.last().unwrap()["node"], "fix_ci");
    assert!(!world.git.pushed().contains(&sha("m2")));
    assert!(world.code_host.reruns().is_empty(), "a repeat is no flake");
}

/// Another test failing after the conflict repair is a new failure: main is
/// merged once more and CI runs on that merge (t-1587).
#[test]
fn a_different_failure_after_a_conflict_repair_merges_main_and_reruns_ci() {
    let world = World::new();
    let (ticket, head) = failed_again_after_conflict_repair(&world, "widgets::other");

    let report = world.run(ticket);

    let record = world.record(ticket);
    let merges = payloads(&world, ticket, "wait_ci.merged_main_before_rerun");
    assert_eq!(merges.len(), 2, "{record:?}");
    assert_eq!(merges[1]["failed"], serde_json::json!(["widgets::other"]));
    assert!(
        !record.contains(&"wait_ci.failed".to_string()),
        "{record:?}"
    );
    // The push of the merge is what runs CI again, and the ticket waits on it.
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1"), head, sha("m2")]);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
}

/// A failure naming no test repeats on the same workflow's job, and is new on
/// another workflow's job of the same name.
#[test]
fn a_no_test_failure_repeats_on_the_same_workflow_job_and_not_on_another_workflows() {
    for (second, repeats) in [("CI", true), ("Release", false)] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.open_with(CheckState::Pending);
        world.run(ticket);
        world
            .code_host
            .set_pr(PrNumber(1), failing("c1", &["build"], 1))
            .unwrap();
        world
            .code_host
            .add_failed_log_in(&sha("c1"), "CI", 1, "build", "error: no test line");
        world.git.set_merge_main(MergeMain::Merged(sha("m1")));
        world.run(ticket);
        let merges = payloads(&world, ticket, "wait_ci.merged_main_before_rerun");
        assert_eq!(merges[0]["failed"], serde_json::json!(["job:CI/build"]));
        world
            .code_host
            .set_pr(PrNumber(1), failing("m1", &["build"], 1))
            .unwrap();
        world
            .code_host
            .add_failed_log_in(&sha("m1"), second, 1, "build", "error: no test line");
        world.git.set_merge_main(MergeMain::Merged(sha("m2")));

        world.run(ticket);

        let record = world.record(ticket);
        let merged = named_times(&record, "wait_ci.merged_main_before_rerun");
        assert_eq!(merged, if repeats { 1 } else { 2 }, "{second}: {record:?}");
    }
}

/// A failed-log read that errors ends the pass with no merge and no
/// identity recorded; the next pass reads the log and records the test it
/// names, not a job (t-1104).
#[test]
fn a_failed_log_read_that_errors_records_nothing_and_the_retry_names_the_test() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["test"], 1))
        .unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "test", "test widgets::count ... FAILED");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.code_host.fail_log_reads(1);

    assert!(world.conductor("lane-a").run(ticket).is_err());
    let record = world.record(ticket);
    assert_eq!(
        named_times(&record, "wait_ci.merged_main_before_rerun"),
        0,
        "{record:?}"
    );

    world.run(ticket);
    let merges = payloads(&world, ticket, "wait_ci.merged_main_before_rerun");
    assert_eq!(merges.len(), 1);
    assert_eq!(merges[0]["failed"], serde_json::json!(["widgets::count"]));
}

/// A CI fix's change is read by a scoped verify before it is pushed, as a
/// review fix's is (ci-throughput.md, section 2; t-1774).
#[test]
fn a_ci_fixs_change_is_verified_before_it_is_pushed_again() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);

    world.run(ticket);

    let record = world.record(ticket);
    let fixed = record.iter().position(|n| n == "fix.done").unwrap();
    let after = &record[fixed..];
    let verified = after.iter().position(|n| n == "verify.done");
    let pushed = after.iter().position(|n| n == "push.done");
    assert!(
        verified.is_some() && pushed.is_none_or(|pushed| verified.unwrap() < pushed),
        "{after:?}"
    );
}

/// The names in the record from the latest `fix.done` on.
fn since_the_fix(world: &World, ticket: TicketId) -> Vec<String> {
    let record = world.record(ticket);
    let fixed = record.iter().rposition(|n| n == "fix.done").unwrap();
    record[fixed..].to_vec()
}

/// A verify that found nothing open and adds `finding`.
fn verify_finds(finding: &str) -> JobOutput {
    JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: vec![finding.to_string()],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    }
}

/// The verify's order is the CI fix's: its diff from the head before the fix,
/// the failed checks and the fix job's handoff. It ends before any push, and
/// its approval takes the ticket through CI to the merge (t-1774).
#[test]
fn a_ci_fixs_verify_is_told_the_diff_the_checks_and_the_handoff_and_then_merges() {
    let mut world = World::new();
    let dir = hermetic::temp_path("fix-ci-verify");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    world.store = yard::store::Store::open(&path, world.clock.clone()).unwrap();
    let ticket = failed_after_rerun(&world);
    let clock = world.clock.clone();
    world.jobs.on_start(JobKind::Fix, move |key| {
        let form = serde_json::json!({
            "changed": "raised the widget timeout",
            "check": "the widget test passed",
            "left_out": "",
            "weakened": "none",
            "approach": "not for a reviewer",
        });
        yard::store::Store::open(&path, clock)
            .unwrap()
            .end_job_with_form(ticket, Some(key), key, "done", &form.to_string())
            .unwrap();
    });

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let after = since_the_fix(&world, ticket);
    assert_eq!(
        after[..4],
        ["fix.done", "check.done", "verify.done", "push.done"],
        "{after:?}"
    );
    assert_eq!(named_times(&after, "merge.done"), 1, "{after:?}");
    let fixed = payloads(&world, ticket, "fix.done")[0]["commit"].clone();
    let verifies = jobs_of(&world, JobKind::Verify);
    assert_eq!(verifies.len(), 1);
    let brief = &verifies[0].brief;
    for part in [
        format!("`git diff c1..{}`", fixed.as_str().unwrap()),
        "- `ci`".to_string(),
        "raised the widget timeout".to_string(),
        "## No finding was sent".to_string(),
        "weakening, skipping or deleting a test or check".to_string(),
    ] {
        assert!(brief.contains(&part), "{part}: {brief}");
    }
    assert!(!brief.contains("not for a reviewer"), "{brief}");
    assert!(!brief.contains("Judge the fix against"), "{brief}");
}

/// What a CI fix's verify finds is fixed, and that fix is verified.
#[test]
fn a_finding_of_a_ci_fixs_verify_is_fixed_and_that_fix_verified() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let finds = verify_finds("The test it fails is now skipped.");
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, finds);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let after = since_the_fix(&world, ticket);
    assert_eq!(
        after[..3],
        ["fix.done", "check.done", "verify.done"],
        "{after:?}"
    );
    assert_eq!(named_times(&after, "verify.done"), 1, "{after:?}");
    let record = world.record(ticket);
    assert_eq!(named_times(&record, "fix.done"), 2, "{record:?}");
    assert_eq!(named_times(&record, "verify.done"), 2, "{record:?}");
    // The second verify reads the fix of the finding, not the CI fix again.
    let brief = &jobs_of(&world, JobKind::Verify)[1].brief;
    assert!(!brief.contains("CI failed and a fix job"), "{brief}");
}

/// Two CI fix rounds each have a verify of their own change, and a repair of
/// the failed check after a CI fix is in that verify's diff.
#[test]
fn each_fix_ci_round_is_verified_with_its_repair() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let failed = local_failure(&["widgets::count"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    world.run(ticket);
    let record = world.record(ticket);
    assert_eq!(
        since_the_fix(&world, ticket)[..5],
        [
            "fix.done",
            "check.failed",
            "check.repaired",
            "check.done",
            "verify.done"
        ],
        "{record:?}"
    );
    let head = |name: &str| {
        let payload = payloads(&world, ticket, name).pop().unwrap();
        payload["commit"].as_str().unwrap().to_string()
    };
    let first = head("push.done");
    assert_eq!(first, head("check.repaired"));
    let brief = &jobs_of(&world, JobKind::Verify)[0].brief;
    assert!(
        brief.contains(&format!("`git diff c1..{first}`")),
        "{brief}"
    );

    for attempt in [1, 2] {
        world
            .code_host
            .set_pr(PrNumber(1), failing(&first, &["ci"], attempt))
            .unwrap();
        world.run(ticket);
    }

    let second = head("push.done");
    assert_ne!(first, second);
    assert_eq!(named_times(&world.record(ticket), "fix.done"), 2);
    let verifies = jobs_of(&world, JobKind::Verify);
    assert_eq!(verifies.len(), 2);
    let brief = &verifies[1].brief;
    let range = format!("`git diff {first}..{second}`");
    assert!(brief.contains(&range), "{brief}");
}

/// The default pipeline pushing before it reviews, so a review fix is
/// pushed, and CI can fail on it, before its verify.
fn published_before_review() -> yard::conductor::pipeline_load::RepoPipelines {
    use yard::conductor::pipeline::Pipeline;
    static PIPELINE: std::sync::OnceLock<&'static Pipeline> = std::sync::OnceLock::new();
    let pipeline = PIPELINE.get_or_init(|| {
        let mut pipeline = Pipeline::default_pipeline().clone();
        for (from, outcome, to) in [
            ("check", "pass", "publish"),
            ("wait_ci", "pass", "code_review"),
            ("second_review", "approved", "merge"),
        ] {
            let node = pipeline.nodes.iter_mut().find(|n| n.name == from);
            let edges = &mut node.unwrap().edges;
            edges.retain(|(name, _)| name != outcome);
            edges.push((outcome.to_string(), to.to_string()));
        }
        Box::leak(Box::new(pipeline))
    });
    super::world::pipelines_of(pipeline)
}

/// A CI fix on an unverified review fix must be verified before publishing.
#[test]
fn a_waiting_review_fix_and_its_ci_fix_are_verified_before_the_ci_fix_is_pushed() {
    let mut world = World::new();
    world.pipelines = published_before_review();
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "The widget drops its fourth item.".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        },
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Passed);
    for _ in 0..6 {
        world.run(ticket);
        if world.record(ticket).iter().any(|n| n == "fix.done") {
            break;
        }
    }
    let pushed = payloads(&world, ticket, "push.done").pop().unwrap();
    let fixed = pushed["commit"].as_str().unwrap().to_string();
    for attempt in [1, 2] {
        world
            .code_host
            .set_pr(PrNumber(1), failing(&fixed, &["ci"], attempt))
            .unwrap();
        world.run(ticket);
    }
    assert_eq!(drive(&world, ticket), Outcome::Done);
    let record = world.record(ticket);
    let verify = record.iter().position(|n| n == "verify.done").unwrap();
    let push = record.iter().rposition(|n| n == "push.done").unwrap();
    let check = record.iter().rposition(|n| n == "check.done").unwrap();
    assert!(check < verify && verify < push, "{record:?}");
}

/// A CI fix that starts while a review fix still waits on its verify: one
/// verify judges both, from the review fix's base, with its finding.
#[test]
fn a_ci_fix_on_a_waiting_review_fix_is_judged_by_one_verify() {
    let mut world = World::new();
    world.pipelines = published_before_review();
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Passed);
    // The reviews find it and the fix is pushed; CI fails on that push.
    let mut outcome = world.run(ticket).outcome;
    for _ in 0..5 {
        if world.record(ticket).iter().any(|n| n == "fix.done") {
            break;
        }
        outcome = world.run(ticket).outcome;
    }
    assert!(jobs_of(&world, JobKind::Verify).is_empty(), "{outcome:?}");
    let pushed = payloads(&world, ticket, "push.done").pop().unwrap();
    let fixed = pushed["commit"].as_str().unwrap().to_string();
    for attempt in [1, 2] {
        world
            .code_host
            .set_pr(PrNumber(1), failing(&fixed, &["ci"], attempt))
            .unwrap();
        world.run(ticket);
    }
    assert_eq!(drive(&world, ticket), Outcome::Done);

    let record = world.record(ticket);
    assert_eq!(named_times(&record, "fix.done"), 2, "{record:?}");
    assert_eq!(named_times(&record, "verify.done"), 1, "{record:?}");
    let verifies = jobs_of(&world, JobKind::Verify);
    assert_eq!(verifies.len(), 1, "{record:?}");
    let sent = &verifies[0].findings;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].body.starts_with(finding), "{}", sent[0].body);
    let brief = &verifies[0].brief;
    let head = payloads(&world, ticket, "fix.done")[1]["commit"].clone();
    for part in [
        format!("`git diff c1..{}`", head.as_str().unwrap()),
        format!("`git diff {fixed}..{}`", head.as_str().unwrap()),
        "## The CI fix".to_string(),
        "on a check repair or CI fix's lines, deleted ones included".to_string(),
    ] {
        assert!(brief.contains(&part), "{part}: {brief}");
    }
}
