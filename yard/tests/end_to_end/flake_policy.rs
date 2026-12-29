//! A repo's `flake` and `file_flake_tickets` keys: whether a pass on rerun
//! counts as a pass, and whether a second sighting files a ticket. The two
//! are independent (D-657-1).

use super::*;
use yard::config::{FlakePolicy, Repo};

const FLAKY: &str = "widgets::holds_three";

fn fail(repo: &mut Repo) {
    repo.flake = FlakePolicy::Fail;
}

fn no_filing(repo: &mut Repo) {
    repo.file_flake_tickets = false;
}

/// The "Flaky test" tickets in the store.
fn flake_tickets(world: &World) -> Vec<String> {
    let tickets = world.store.list_tickets().unwrap();
    let flakes = tickets.into_iter().map(|t| t.title);
    flakes
        .filter(|title| title.starts_with("Flaky test"))
        .collect()
}

#[test]
fn with_flake_fail_a_local_pass_on_rerun_fails_the_check_and_goes_to_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[], &[FLAKY]);
    world.jobs.script(JobKind::Check, state, output);

    world.run_with(ticket, fail);

    let record = world.record(ticket);
    let at = record.iter().position(|name| name == "build.done").unwrap();
    assert_eq!(
        record[at..at + 3],
        ["build.done", "flake.seen", "check.failed"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds.iter().find(|job| job.repair.is_some()).unwrap();
    assert_eq!(repair.repair.as_ref().unwrap().tests, [FLAKY]);
    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["test"], FLAKY);
    assert_eq!(seen[0]["source"], "local");
}

#[test]
fn with_flake_fail_a_ci_pass_on_rerun_parks_as_a_ci_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.set_failed_tests(&sha("c1"), &[FLAKY]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);

    // Twice: the second run parks again and sights nothing more.
    for _ in 0..2 {
        let Outcome::Park(report) = world.run_with(ticket, fail).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::WaitCi);
        assert_eq!(report.reason, ParkReason::CiFailed);
        assert!(report.seen.contains(FLAKY), "{}", report.seen);
        assert!(report.seen.contains("flake = \"fail\""), "{}", report.seen);
    }

    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.done".to_string()), "{record:?}");
    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["test"], FLAKY);
    assert_eq!(seen[0]["source"], "ci");
}

#[test]
fn with_file_flake_tickets_off_sightings_are_recorded_and_nothing_is_filed() {
    let world = World::new();
    for n in [1, 2, 3] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (state, output) = rerun_check(&[], &[FLAKY]);
        world.jobs.script(JobKind::Check, state, output);
        assert_eq!(world.run_with(ticket, no_filing), done(), "ticket {n}");
        let record = world.record(ticket);
        assert!(!record.contains(&"flake.filed".to_string()), "{record:?}");
        assert_eq!(sightings(&world, ticket).len(), 1, "ticket {n}");
    }
    // CI sightings file nothing either.
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.set_failed_tests(&sha("c4"), &[FLAKY]);
    rerun_then(&world, ticket, 4, "c4", CheckState::Passed);
    assert_eq!(world.run_with(ticket, no_filing), done());
    assert_eq!(sightings(&world, ticket).len(), 1);

    assert_eq!(flake_tickets(&world), Vec::<String>::new());
}

/// D-657-1: with `flake = "fail"` a fail-then-pass is still a sighting, and
/// with tickets filed the second sighting files one as today.
#[test]
fn with_flake_fail_the_second_sighting_still_files_a_flake_ticket() {
    let world = World::new();
    for n in [1, 2] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (state, output) = rerun_check(&[], &[FLAKY]);
        world.jobs.script(JobKind::Check, state, output);
        world.run_with(ticket, fail);
        let record = world.record(ticket);
        assert!(record.contains(&"check.failed".to_string()), "{record:?}");
        assert_eq!(sightings(&world, ticket).len(), 1, "ticket {n}");
        let filed = record.contains(&"flake.filed".to_string());
        assert_eq!(filed, n == 2, "ticket {n}: {record:?}");
    }
    assert_eq!(flake_tickets(&world), [format!("Flaky test: {FLAKY}")]);
}

/// With `flake = "fail"`, a test that passed its rerun is a failed test
/// beside one that failed it too.
#[test]
fn with_flake_fail_a_mixed_rerun_repairs_the_flaky_test_with_the_failed_one() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&["widgets::broken"], &[FLAKY]);
    world.jobs.script(JobKind::Check, state, output);

    world.run_with(ticket, fail);

    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds.iter().find(|job| job.repair.is_some()).unwrap();
    let mut tests = repair.repair.as_ref().unwrap().tests.clone();
    tests.sort();
    assert_eq!(tests, ["widgets::broken", FLAKY]);
    assert_eq!(sightings(&world, ticket).len(), 1);
}

/// A receipt a check wrote under `pass_on_rerun` does not answer the same
/// tree's check once the repo sets `flake = "fail"`.
#[test]
fn a_receipt_from_pass_on_rerun_does_not_answer_a_check_under_flake_fail() {
    let world = World::new();
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let drive = |ticket: TicketId, change: fn(&mut Repo)| {
        let started = |kind| {
            if matches!(kind, JobKind::Build | JobKind::Fix) {
                world.git.touch();
            }
            Ok(())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &started,
            wait: &|| Ok(()),
        };
        let mut conductor = Conductor {
            fresh: None,
            hosts: None,
            others: None,
            jobs: &jobs,
            ..world.conductor("lane-a")
        };
        change(conductor.repo_mut());
        conductor.run(ticket).unwrap().outcome
    };
    let _ = earlier_receipt(&world, "test-host");

    let same = world.ticket(TicketKind::Task, &[]);
    assert_eq!(drive(same, |_| {}), Outcome::Done);
    assert_eq!(
        jobs_of(&world, JobKind::Check).len(),
        0,
        "same policy: receipt"
    );

    let other = world.ticket(TicketKind::Task, &[]);
    assert_eq!(drive(other, fail), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1, "fail: no receipt");
}

/// A pass that died after recording a check job's sighting and before its
/// verdict reads the same completed check again: the sighting is not
/// counted twice, so one fail-then-pass cannot file a flake ticket.
#[test]
fn with_flake_fail_a_replayed_check_does_not_sight_its_test_twice() {
    let script = |world: &World| {
        let (state, output) = rerun_check(&[], &[FLAKY]);
        world.jobs.script(JobKind::Check, state, output);
    };
    // The first run, to learn the check job's id.
    let first = World::new();
    let ticket = first.ticket(TicketKind::Task, &[]);
    script(&first);
    first.run_with(ticket, fail);
    let events = first.store.events(ticket).unwrap();
    let failed = events.iter().find(|e| e.name == "check.failed").unwrap();
    let job = failed.payload["job"].as_i64().unwrap();

    // The same run, with the sighting already on the record.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script(&world);
    let sighted = Event::FlakeSeen {
        test: FLAKY.to_string(),
        commit: sha("c1"),
        host: "test-host".to_string(),
        source: "local".to_string(),
        job: Some(JobId(job)),
    };
    append(&world, ticket, &sighted);
    world.run_with(ticket, fail);

    let record = world.record(ticket);
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
    assert_eq!(sightings(&world, ticket).len(), 1, "{record:?}");
    assert!(!record.contains(&"flake.filed".to_string()), "{record:?}");
}

fn gated(repo: &mut Repo) {
    repo.gate_jobs = vec!["CI/CI".to_string(), "CI/Gate".to_string()];
}

/// A gate and the summary that fails with it, the gate's log naming a test,
/// are no sighting; a job not listed that names no test still is one.
#[test]
fn a_listed_gate_is_never_sighted_and_an_unlisted_job_still_files() {
    let world = World::new();
    let failed = ["job:CI/CI", "job:CI/Gate", "gate::output", "job:CI/Lint"];
    for (pr, commit) in [(1, "c1"), (2, "c2")] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.set_failed_tests(&sha(commit), &failed);
        world
            .code_host
            .add_job_failure(&sha(commit), "CI/Gate", &["gate::output"], false);
        rerun_then(&world, ticket, pr, commit, CheckState::Passed);
        assert_eq!(world.run_with(ticket, gated), done());
        let seen = sightings(&world, ticket);
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(seen[0]["test"], "job:CI/Lint");
    }
    assert_eq!(flake_tickets(&world), ["Flaky test: job:CI/Lint"]);
}

/// A cancelled run's failed job is neither a failure, under `flake =
/// "fail"` too, nor a sighting.
#[test]
fn a_cancelled_runs_job_that_passes_its_rerun_neither_fails_nor_files() {
    let world = World::new();
    for (pr, commit, recorded, reread) in [
        (1, "c1", "job:CI/CI", "widgets::cancelled"),
        (2, "c2", "widgets::cancelled", "job:CI/CI"),
    ] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.set_failed_tests(&sha(commit), &[recorded]);
        // The failed attempt's log can give a different name later.
        world
            .code_host
            .add_job_failure(&sha(commit), "CI/CI", &[reread], true);
        rerun_then(&world, ticket, pr, commit, CheckState::Passed);
        assert_eq!(world.run_with(ticket, fail), done());
        assert_eq!(sightings(&world, ticket).len(), 0);
    }
    assert_eq!(flake_tickets(&world), Vec::<String>::new());
}
