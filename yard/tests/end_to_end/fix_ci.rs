use super::*;

// ci-throughput.md, section 3: a CI failure that stands after wait_ci's
// rerun starts a fix_ci job at once, with only the new failures, a rerun for
// a suspected flake and `limit = {alert=3, park=5, reason="ci_failed"}`.

const FLAKY: &str = "widgets::holds_three";

/// The PR at `head` with each check in `failed` failed on attempt `attempt`
/// of Actions run 1.
fn failing(head: &str, failed: &[&str], attempt: u32) -> yard::ports::github::PrSnapshot {
    let mut snapshot = FakeGitHub::snapshot_at(&sha(head), CheckState::Failed, attempt);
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
fn failed_after_rerun(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Failed);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    world
        .github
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
fn a_ci_failure_starts_fix_ci_at_once_with_only_the_new_failures() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    // `lint` fails on a red main too; `test` is the ticket's own.
    world.github.set_main_red("m-red", &["lint"]);
    world
        .github
        .set_pr(PrNumber(1), failing("c1", &["lint", "test"], 1))
        .unwrap();
    world
        .github
        .add_failed_log(&sha("c1"), "lint", "lint: unused import");
    world
        .github
        .add_failed_log(&sha("c1"), "test", "test widgets::count ... FAILED");
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    world
        .github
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
    assert_eq!(world.github.reruns(), [sha("c1")]);
}

#[test]
fn a_suspected_flake_reruns_once_and_a_pass_records_flake_seen() {
    let world = World::new();
    world.github.set_failed_tests(&sha("c1"), &[FLAKY]);
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());

    let outcome = world.run(ticket).outcome;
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
        ["wait_ci.failed", "fix_ci.flake", "wait_ci.rerun"]
    );
    // wait_ci's rerun, then the flake's: two on the same commit (the fake
    // GitHub lists a commit once).
    assert_eq!(reruns(&world, ticket), ["c1", "c1"]);
    let suspected = &payloads(&world, ticket, "fix_ci.flake")[0];
    assert_eq!(suspected["commit"], "c1");

    // The rerun passes: the flake is seen and the ticket goes on.
    let snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Passed, 3);
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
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
fn a_second_failure_after_the_flake_rerun_counts_the_round_and_starts_the_next() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    world.jobs.script(JobKind::Fix, JobState::Failed, flake());
    world.run(ticket);
    world
        .github
        .set_pr(PrNumber(1), failing("c1", &["ci"], 3))
        .unwrap();

    world.run(ticket);

    let record = world.record(ticket);
    let failed = record.iter().position(|n| n == "wait_ci.failed").unwrap();
    assert_eq!(
        record[failed..failed + 5],
        [
            "wait_ci.failed",
            "fix_ci.flake",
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
        .github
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
