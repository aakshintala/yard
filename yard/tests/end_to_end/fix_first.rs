//! `fix_first_pattern` (repos.md section 2; t-1770): a failed check whose log
//! it matches goes to the fix with no merge of main and no CI rerun. The case
//! with a moved main and one failed check is in `ci_fix.rs`.

use super::close_and_reruns::ci_failed_after_main_moved;
use super::*;
use yard::ports::github::{Check, TestPatterns};

const MUTANT: &str = "src/a.rs:12:5: replace f with ()";
const TIMEOUT: &str = "TIMEOUT  src/a.rs:30:5: replace g with 0\n";

/// One `ci` check failed on `c1`, with `log`, on a pull request wait_ci has
/// seen pending; main has not moved. The pass after it is the caller's.
fn ci_failed(world: &World, log: &str) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.code_host.add_failed_log(&sha("c1"), "ci", log);
    ticket
}

/// A pass of `ticket` with the repo's `fix_first_pattern` set to the line a
/// mutation test prints for a mutant no test caught.
fn run_keyed(world: &World, ticket: TicketId) -> Report {
    world.run_with(ticket, |repo| {
        repo.fix_first_pattern = Some(TestPatterns::One("^MISSED +(.+)$".to_string()));
    })
}

/// The briefs of the jobs sent to fix a CI failure.
fn ci_fix_briefs(world: &World) -> Vec<String> {
    let started = world.jobs.started();
    let briefs = started.into_iter().map(|spec| spec.brief);
    briefs
        .filter(|brief| brief.contains("## CI failed"))
        .collect()
}

fn has(record: &[String], name: &str) -> bool {
    record.iter().any(|seen| seen == name)
}

/// Neither main nor CI was tried, and the one fix job was told the mutant.
fn assert_fixed_first(world: &World, ticket: TicketId) {
    let record = world.record(ticket);
    assert!(
        !has(&record, "wait_ci.merged_main_before_rerun"),
        "{record:?}"
    );
    assert!(!has(&record, "wait_ci.rerun"), "{record:?}");
    let briefs = ci_fix_briefs(world);
    assert_eq!(briefs.len(), 1, "{record:?}");
    assert!(briefs[0].contains(MUTANT), "{}", briefs[0]);
}

#[test]
fn a_synthetic_verdict_failure_keeps_the_mutants_name_and_job_log() {
    use yard::ports::github::{CommitRun, RunAttempt};

    let world = World::new();
    super::ci_verdict::main_at(&world, "main", 9, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let run = RunAttempt { run: 1, attempt: 1 };
    world.code_host.put_commit_run(
        "c1",
        CommitRun {
            workflow: "yard".to_string(),
            run,
            event: "pull_request".to_string(),
            status: "completed".to_string(),
            conclusion: Some("failure".to_string()),
        },
    );
    world.code_host.set_run_jobs(run, &[("mutants", "failure")]);
    let log = format!("MISSED   {MUTANT}\nmutation diagnostic: the surviving mutant\n");
    world
        .code_host
        .add_failed_log_in(&sha("c1"), "yard", 1, "mutants", &log);
    world.git.set_merge_main(MergeMain::UpToDate);
    let mut conductor = super::ci_verdict::verdict_conductor(&world);
    conductor.repo_mut().fix_first_pattern = Some(TestPatterns::One("^MISSED +(.+)$".to_string()));

    conductor.run(ticket).unwrap();

    let briefs = ci_fix_briefs(&world);
    assert_eq!(briefs.len(), 1, "{:?}", world.record(ticket));
    assert!(briefs[0].contains(MUTANT), "{}", briefs[0]);
    assert!(
        briefs[0].contains("mutation diagnostic: the surviving mutant"),
        "{}",
        briefs[0]
    );
    assert!(briefs[0].contains("### mutants"), "{}", briefs[0]);
}

#[test]
fn a_match_is_not_rerun_where_main_has_not_moved() {
    let world = World::new().parking_ci();
    let ticket = ci_failed(&world, &format!("MISSED   {MUTANT}\n"));

    run_keyed(&world, ticket);

    assert_fixed_first(&world, ticket);
}

/// A roll-up check's own log names nothing, and does not hold the fix back.
#[test]
fn a_second_failed_check_with_no_match_changes_nothing() {
    let world = World::new().parking_ci();
    let ticket = ci_failed_after_main_moved(&world);
    let mut failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    let roll_up = Check {
        name: "CI (draft)".to_string(),
        ..failed.checks[0].clone()
    };
    failed.checks.push(roll_up);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", &format!("MISSED   {MUTANT}\n"));
    world
        .code_host
        .add_failed_log(&sha("c1"), "CI (draft)", "a needed job failed\n");

    run_keyed(&world, ticket);

    assert_fixed_first(&world, ticket);
}

/// The `fix_ci` job names the match above the logs, however far up its log
/// the line is, and the failure is recorded by that name, not the check's.
#[test]
fn the_fix_ci_job_is_told_a_match_its_log_tail_does_not_hold() {
    let world = World::new();
    let more: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    let ticket = ci_failed(&world, &format!("MISSED   {MUTANT}\n{more}"));

    run_keyed(&world, ticket);

    assert_fixed_first(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().find(|event| event.name == "wait_ci.failed");
    let failed = failed.expect("wait_ci.failed");
    assert_eq!(failed.payload["tests"], serde_json::json!([MUTANT]));
}

/// Another ticket whose CI asked a rerun of an unrelated head for `test`.
fn failed_elsewhere(world: &World, test: &str) {
    let other = world.ticket(TicketKind::Task, &[]);
    let event = Event::RerunRequested {
        checks: Vec::new(),
        commit: sha("z1"),
        tests: vec![test.to_string()],
        runs: Vec::new(),
    };
    world.append(other, &event);
}

/// `failed_test_pattern` names the mutant too, and another ticket's head
/// failed on it: the match still goes to the fix, with no park.
#[test]
fn a_match_that_failed_elsewhere_too_parks_no_shared_failure() {
    let world = World::new().parking_ci();
    failed_elsewhere(&world, MUTANT);
    let ticket = ci_failed(&world, &format!("MISSED   {MUTANT}\n"));
    let missed = TestPatterns::One("^MISSED +(.+)$".to_string());

    world.run_with(ticket, |repo| {
        repo.failed_test_pattern = Some(missed.clone());
        repo.fix_first_pattern = Some(missed.clone());
    });

    assert_fixed_first(&world, ticket);
}

#[test]
fn a_shared_failure_beside_a_match_does_not_park() {
    let world = World::new().parking_ci();
    failed_elsewhere(&world, "widget::holds_three");
    let log = format!("test widget::holds_three ... FAILED\nMISSED   {MUTANT}\n");
    let ticket = ci_failed(&world, &log);

    run_keyed(&world, ticket);

    assert_fixed_first(&world, ticket);
}

/// Main fails the matched check by name and not the other one: the fix is
/// still sent the matched check and its log.
#[test]
fn a_match_in_a_check_main_fails_too_is_still_sent_to_the_fix() {
    let world = World::new();
    let ticket = ci_failed(&world, &format!("MISSED   {MUTANT}\n"));
    let mut failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    let other = Check {
        name: "lint".to_string(),
        ..failed.checks[0].clone()
    };
    failed.checks.push(other);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "lint", "a lint failed\n");
    world.code_host.set_main_red("m-red", &["ci"]);

    run_keyed(&world, ticket);

    assert_fixed_first(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().find(|event| event.name == "wait_ci.failed");
    let failed = failed.expect("wait_ci.failed");
    assert_eq!(failed.payload["checks"], serde_json::json!(["ci", "lint"]));
}

#[test]
fn a_timeout_alone_still_merges_main_that_moved() {
    let world = World::new().parking_ci();
    let ticket = ci_failed_after_main_moved(&world);
    world.code_host.add_failed_log(&sha("c1"), "ci", TIMEOUT);

    run_keyed(&world, ticket);

    let record = world.record(ticket);
    assert!(
        has(&record, "wait_ci.merged_main_before_rerun"),
        "{record:?}"
    );
    assert!(ci_fix_briefs(&world).is_empty(), "{record:?}");
}

#[test]
fn a_timeout_alone_is_still_rerun() {
    let world = World::new().parking_ci();
    let ticket = ci_failed(&world, TIMEOUT);

    run_keyed(&world, ticket);

    let record = world.record(ticket);
    assert!(has(&record, "wait_ci.rerun"), "{record:?}");
    assert!(ci_fix_briefs(&world).is_empty(), "{record:?}");
}

#[test]
fn with_the_key_unset_a_missed_mutant_is_merged_or_rerun_as_before() {
    let moved = World::new().parking_ci();
    let ticket = ci_failed_after_main_moved(&moved);
    let log = format!("MISSED   {MUTANT}\n");
    moved.code_host.add_failed_log(&sha("c1"), "ci", &log);
    moved.run(ticket);
    let record = moved.record(ticket);
    assert!(
        has(&record, "wait_ci.merged_main_before_rerun"),
        "{record:?}"
    );
    assert!(ci_fix_briefs(&moved).is_empty(), "{record:?}");

    let still = World::new().parking_ci();
    let ticket = ci_failed(&still, &log);
    still.run(ticket);
    let record = still.record(ticket);
    assert!(has(&record, "wait_ci.rerun"), "{record:?}");
    assert!(ci_fix_briefs(&still).is_empty(), "{record:?}");
}

const SECOND: &str = "src/b.rs:7:1: replace h with 1";

fn shard_check(name: &str) -> Check {
    let failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    Check {
        name: name.to_string(),
        ..failed.checks[0].clone()
    }
}

/// `checks` failed on `c1` so far.
fn set_failed(world: &World, checks: &[&str]) {
    let mut failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    failed.checks = checks.iter().map(|name| shard_check(name)).collect();
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
}

/// The run of the snapshot's failed check.
fn run_id() -> i64 {
    shard_check("shard 0").run.unwrap().run
}

/// One shard failed with `log` in a run still going.
fn shard_failed(world: &World, moved: bool, log: &str) -> TicketId {
    let ticket = if moved {
        ci_failed_after_main_moved(world)
    } else {
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.open_with(CheckState::Pending);
        world.run(ticket);
        ticket
    };
    set_failed(world, &["shard 0"]);
    world
        .code_host
        .add_unfinished_log(&sha("c1"), "CI", run_id(), "shard 0", log);
    ticket
}

fn assert_waits(world: &World, ticket: TicketId, report: Report) {
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::FailedRunNotDone,
    };
    let record = world.record(ticket);
    assert_eq!(report.outcome, waiting, "{record:?}");
    assert!(
        !has(&record, "wait_ci.merged_main_before_rerun"),
        "{record:?}"
    );
    assert!(!has(&record, "wait_ci.rerun"), "{record:?}");
    assert!(ci_fix_briefs(world).is_empty(), "{record:?}");
}

#[test]
fn a_match_in_a_run_still_going_waits_and_the_fix_is_told_every_shard() {
    for moved in [true, false] {
        let world = World::new().parking_ci();
        let ticket = shard_failed(&world, moved, &format!("MISSED   {MUTANT}\n"));

        let report = run_keyed(&world, ticket);
        assert_waits(&world, ticket, report);

        set_failed(&world, &["shard 0", "shard 2"]);
        world.code_host.add_failed_log_in(
            &sha("c1"),
            "CI",
            run_id(),
            "shard 2",
            &format!("MISSED   {SECOND}\n"),
        );
        world.code_host.end_run(&sha("c1"), run_id());
        run_keyed(&world, ticket);

        assert_fixed_first(&world, ticket);
        let briefs = ci_fix_briefs(&world);
        assert!(briefs[0].contains(SECOND), "{}", briefs[0]);
    }
}

/// The check says failed before GitHub's job list shows the job finished.
#[test]
fn a_job_not_listed_yet_in_a_run_still_going_waits() {
    for moved in [true, false] {
        let world = World::new().parking_ci();
        let ticket = shard_failed(&world, moved, &format!("MISSED   {MUTANT}\n"));
        set_failed(&world, &["shard 0", "shard 2"]);
        // Only shard 0 is listed, and it has no match.
        world
            .code_host
            .set_failed_log(&sha("c1"), "shard 0", "TIMEOUT  a::slow\n");

        let report = run_keyed(&world, ticket);
        assert_waits(&world, ticket, report);

        world
            .code_host
            .set_failed_log(&sha("c1"), "shard 0", &format!("MISSED   {MUTANT}\n"));
        world.code_host.add_failed_log_in(
            &sha("c1"),
            "CI",
            run_id(),
            "shard 2",
            &format!("MISSED   {SECOND}\n"),
        );
        world.code_host.end_run(&sha("c1"), run_id());
        run_keyed(&world, ticket);

        assert_fixed_first(&world, ticket);
    }
}

/// GitHub refuses the log, which the adapter gives as empty.
#[test]
fn a_log_that_cannot_be_read_yet_waits_and_then_goes_to_the_fix() {
    let world = World::new().parking_ci();
    let ticket = shard_failed(&world, true, "");

    let report = run_keyed(&world, ticket);
    assert_waits(&world, ticket, report);

    // The run ends and GitHub gives the log.
    world
        .code_host
        .set_failed_log(&sha("c1"), "shard 0", &format!("MISSED   {MUTANT}\n"));
    world.code_host.end_run(&sha("c1"), run_id());
    run_keyed(&world, ticket);

    assert_fixed_first(&world, ticket);
}

#[test]
fn a_timeout_in_a_run_still_going_merges_main_at_once() {
    let world = World::new().parking_ci();
    let ticket = shard_failed(&world, true, TIMEOUT);

    run_keyed(&world, ticket);

    let record = world.record(ticket);
    assert!(
        has(&record, "wait_ci.merged_main_before_rerun"),
        "{record:?}"
    );
}

#[test]
fn with_the_key_unset_a_run_still_going_merges_main_at_once() {
    let world = World::new().parking_ci();
    let ticket = shard_failed(&world, true, &format!("MISSED   {MUTANT}\n"));

    world.run(ticket);

    let record = world.record(ticket);
    assert!(
        has(&record, "wait_ci.merged_main_before_rerun"),
        "{record:?}"
    );
}
