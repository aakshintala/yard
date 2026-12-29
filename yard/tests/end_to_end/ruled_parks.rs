//! t-912: a ruling always reaches a model job. A check park whose failure
//! no record holds, released with a ruling, starts the job that made the
//! head, with the ruling in its brief; so does a placement at that job's
//! node followed by the ruled unpark.

use super::*;
use yard::ports::job_runner::{Blocked, BlockedKind};

// The other ruled park, `too_big`, and the split that avoids it.
#[path = "split.rs"]
mod split;

/// The check fails, the build repairs it, and the check fails again: the
/// ticket parks `job_failed` at the check with no failure recorded.
fn parked_after_its_repair_failed(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.conductor("lane-a").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Check, ParkReason::JobFailed)
    );
    ticket
}

#[test]
fn a_placement_at_build_then_a_ruled_unpark_starts_a_build_job_with_the_ruling() {
    let world = World::new();
    let ticket = parked_after_its_repair_failed(&world);
    let builds = jobs_of(&world, JobKind::Build).len();
    let checks = jobs_of(&world, JobKind::Check).len();
    world
        .store
        .place_ticket(ticket, "build", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    unpark_ruling(&world, ticket, "t912 placed ruling");

    world.run(ticket);

    let built = jobs_of(&world, JobKind::Build);
    assert_eq!(built.len(), builds + 1, "{:?}", world.record(ticket));
    assert!(
        built[builds].brief.contains("t912 placed ruling"),
        "{}",
        built[builds].brief
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    // The build ran before any check of the same head: the next check is
    // the one on the build's commit.
    let record = world.record(ticket);
    let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.repaired", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Check).len(), checks + 1);
}

/// A fix made the head and its check failed again after the repair: a
/// placement at `build` followed by a ruled unpark still sends the build
/// job, not the fix the head came from, and it is the first job started.
#[test]
fn a_placement_at_build_on_a_fix_made_head_starts_a_build_job_first() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.conductor("lane-a").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Check, ParkReason::JobFailed)
    );
    let started = world.jobs.started().len();
    let builds = jobs_of(&world, JobKind::Build).len();
    world
        .store
        .place_ticket(ticket, "build", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    unpark_ruling(&world, ticket, "t912 fix head ruling");

    world.run(ticket);

    let first = &world.jobs.started()[started];
    assert_eq!(first.kind, JobKind::Build, "{:?}", world.record(ticket));
    assert!(
        first.brief.contains("t912 fix head ruling"),
        "{}",
        first.brief
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), builds + 1);
}

/// t-1237: a ticket placed at `fix` by a decision, with no finding open,
/// runs a fix job that ends with free evidence and changes no file. The
/// evidence is recorded with `fix.done`, reaches the PR body, and the verify
/// is told the placing decision and the evidence.
#[test]
fn a_fix_placed_with_no_findings_carries_its_free_evidence_to_the_pr_and_the_verify() {
    let world = World::new();
    let ticket = parked_after_its_repair_failed(&world);
    world
        .store
        .place_ticket(ticket, "fix", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    unpark_ruling(&world, ticket, "t1237 give 20-run counts");
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
            let fix = world
                .store
                .jobs(ticket)
                .unwrap()
                .into_iter()
                .rfind(|job| job.kind == JobKind::Fix)
                .unwrap();
            let form = serde_json::json!({
                "changed": "- counted", "evidence": "t1237 20 runs: 20 passed",
            });
            world
                .store
                .insert_handoff(fix.id, ticket, "fix", "done", &form)
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let _ = conductor.run(ticket);

    let events = world.store.events(ticket).unwrap();
    let done = events.iter().position(|e| e.name == "fix.done").unwrap();
    let evidence = events
        .iter()
        .position(|e| e.name == "fix.evidence")
        .unwrap();
    assert_eq!(evidence + 1, done, "{:?}", world.record(ticket));
    assert_eq!(events[evidence].payload["text"], "t1237 20 runs: 20 passed");
    assert!(
        world
            .code_host
            .bodies()
            .iter()
            .any(|(_, body)| body.contains("## Evidence") && body.contains("t1237 20 runs")),
        "{:?}",
        world.code_host.bodies()
    );
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    for part in [
        "## No finding was sent",
        "decision D-1-1",
        "t1237 20 runs: 20 passed",
    ] {
        assert!(verify.brief.contains(part), "{part}: {}", verify.brief);
    }
}

/// How the failed check's repair ends.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Repair {
    Stopped,
    StoppedSucceeded,
    Failed,
    Blocked,
}

/// A check fails on the build's commit and its repair ends as `end` says:
/// the ticket parks at the check.
fn parked_on_a_repair(world: &World, end: Repair) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world
        .jobs
        .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
    let repair = match end {
        Repair::Blocked => JobOutput::Blocked(Blocked {
            kind: BlockedKind::Environment,
            text: "t1463 the host is out of disk".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
        // A killed job ends failed, as one that failed on its own does.
        Repair::Stopped | Repair::StoppedSucceeded | Repair::Failed => JobOutput::None,
    };
    world.jobs.script(
        JobKind::Build,
        if end == Repair::StoppedSucceeded {
            JobState::Succeeded
        } else {
            JobState::Failed
        },
        repair,
    );
    // `yard job stop` on the second build job: the failed check's repair.
    let builds = std::cell::Cell::new(0);
    let repairing = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Build {
            builds.set(builds.get() + 1);
            repairing.set(
                matches!(end, Repair::Stopped | Repair::StoppedSucceeded) && builds.get() == 2,
            );
        }
        Ok(())
    };
    let wait = || {
        if repairing.replace(false) {
            let by = Some("admin".to_string());
            yard::cli::stop_jobs(
                &world.store,
                ticket,
                &by,
                "testing",
                Default::default(),
                None,
                &|_| Ok(yard::cli::JobStop::Stopped),
            )
            .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    let reason = match end {
        Repair::Stopped | Repair::StoppedSucceeded => ParkReason::Stopped,
        Repair::Failed => ParkReason::JobFailed,
        Repair::Blocked => ParkReason::Environment,
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Check, reason),
        "{:?}",
        world.record(ticket)
    );
    ticket
}

fn unpark(world: &World, ticket: TicketId) {
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
}

fn place_at_check(world: &World, ticket: TicketId) {
    world
        .store
        .place_ticket(ticket, "check", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
}

/// Run the ticket and return the kinds of the jobs that run starts, in order,
/// with their briefs.
fn run_from_here(world: &World, ticket: TicketId) -> Vec<(JobKind, String)> {
    let started = world.jobs.started().len();
    world.run(ticket);
    world.jobs.started()[started..]
        .iter()
        .map(|job| (job.kind, job.brief.clone()))
        .collect()
}

/// t-1463: a check fails and its repair is stopped; after the unpark, a
/// placement at `check` starts a check next, not the repair again.
#[test]
fn a_placement_at_check_after_a_stopped_repair_checks_first() {
    let world = World::new();
    let ticket = parked_on_a_repair(&world, Repair::Stopped);
    unpark_ruling(&world, ticket, "t1463 check it again");
    place_at_check(&world, ticket);

    let started = run_from_here(&world, ticket);

    assert_eq!(started[0].0, JobKind::Check, "{:?}", world.record(ticket));
}

/// t-2207: a placed check must include the edits a blocked repair left.
#[test]
fn a_placed_check_tests_the_edits_left_by_a_blocked_repair() {
    let world = World::new();
    let ticket = parked_on_a_repair(&world, Repair::Blocked);
    world.git.track_changes();
    let failed_head = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "check.failed")
        .unwrap()
        .payload["commit"]
        .clone();
    // Model the uncommitted edits left in the lane by the repair.
    world.git.touch();
    unpark(&world, ticket);
    place_at_check(&world, ticket);
    let before = world.store.events(ticket).unwrap().len();

    let started = run_from_here(&world, ticket);

    assert_eq!(started[0].0, JobKind::Check, "{:?}", world.record(ticket));
    let events = world.store.events(ticket).unwrap();
    let checked = events[before..]
        .iter()
        .find(|event| event.name == "check.done")
        .expect("the placed check must finish");
    assert_ne!(
        checked.payload["commit"], failed_head,
        "the placed check tested the failed head without the repair's edits"
    );
}

/// All unsuccessful repair outcomes take dirty work, but leave an unchanged
/// head alone when the repair left no edits.
#[test]
fn placed_checks_take_unsuccessful_repair_work_only_when_dirty() {
    for end in [
        Repair::Stopped,
        Repair::StoppedSucceeded,
        Repair::Failed,
        Repair::Blocked,
    ] {
        for dirty in [false, true] {
            let world = World::new();
            let ticket = parked_on_a_repair(&world, end);
            world.git.track_changes();
            let failed = world
                .store
                .events(ticket)
                .unwrap()
                .into_iter()
                .find(|event| event.name == "check.failed")
                .unwrap()
                .payload["commit"]
                .clone();
            if dirty {
                world.git.touch();
            }
            unpark(&world, ticket);
            place_at_check(&world, ticket);
            let before = world.store.events(ticket).unwrap().len();
            run_from_here(&world, ticket);
            let events = world.store.events(ticket).unwrap();
            let checked = events[before..]
                .iter()
                .find(|e| e.name == "check.done")
                .unwrap();
            assert_eq!(checked.payload["commit"] != failed, dirty, "{end:?}");
        }
    }
}

/// A pass lost after committing but before recording the move recovers that
/// exact head rather than committing again.
#[test]
fn placed_check_recovers_an_unrecorded_repair_commit() {
    let world = World::new();
    let ticket = parked_on_a_repair(&world, Repair::Blocked);
    world.git.track_changes();
    world.git.touch();
    unpark(&world, ticket);
    place_at_check(&world, ticket);
    let commit = world
        .git
        .commit(&world.worktree(ticket), "saved repair")
        .unwrap();
    let before = world.store.events(ticket).unwrap().len();
    run_from_here(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    let moved = events[before..]
        .iter()
        .find(|e| e.name == "worktree.moved")
        .unwrap();
    let checked = events[before..]
        .iter()
        .find(|e| e.name == "check.done")
        .unwrap();
    assert_eq!(moved.payload["commit"], commit.0);
    assert_eq!(checked.payload["commit"], commit.0);
}

/// A stopped initial author has no recorded head yet; its work must be
/// committed before the first worktree.moved event.
#[test]
fn placed_check_takes_work_from_an_unsuccessful_initial_build() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.track_changes();
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    assert!(matches!(
        world.conductor("lane-a").run(ticket).unwrap().outcome,
        Outcome::Park(_)
    ));
    world.git.touch();
    let base = world.git.current_head(&world.worktree(ticket)).unwrap();
    unpark(&world, ticket);
    place_at_check(&world, ticket);
    let before = world.store.events(ticket).unwrap().len();
    run_from_here(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    let moved = events[before..]
        .iter()
        .find(|e| e.name == "worktree.moved")
        .unwrap();
    let checked = events[before..]
        .iter()
        .find(|e| e.name == "check.done")
        .unwrap();
    assert_ne!(moved.payload["commit"], base.0);
    assert_eq!(checked.payload["commit"], moved.payload["commit"]);
}

/// Simulate a pass dying after recording the move, with another edit before
/// the next pass. The placement must not commit the new dirty tree.
#[test]
fn placed_check_does_not_commit_twice_after_a_recorded_move() {
    let world = World::new();
    let ticket = parked_on_a_repair(&world, Repair::Blocked);
    world.git.track_changes();
    world.git.touch();
    unpark(&world, ticket);
    place_at_check(&world, ticket);
    let commit = world
        .git
        .commit(&world.worktree(ticket), "saved repair")
        .unwrap();
    world
        .store
        .append_event(
            ticket,
            "worktree.moved",
            &serde_json::json!({"commit": commit.0}),
        )
        .unwrap();
    world.git.touch();
    let before = world.store.events(ticket).unwrap().len();
    run_from_here(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    assert!(!events[before..].iter().any(|e| e.name == "worktree.moved"));
    assert_eq!(
        events[before..]
            .iter()
            .find(|e| e.name == "check.done")
            .unwrap()
            .payload["commit"],
        commit.0
    );
}

/// A stopped check, rather than an author, left the dirty worktree.
#[test]
fn placed_check_does_not_commit_edits_left_by_a_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let checking = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Check {
            checking.set(true);
        }
        Ok(())
    };
    let wait = || {
        if checking.replace(false) {
            yard::cli::stop_jobs(
                &world.store,
                ticket,
                &Some("admin".to_string()),
                "testing",
                Default::default(),
                None,
                &|_| Ok(yard::cli::JobStop::Stopped),
            )
            .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(matches!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Park(_)
    ));
    world.git.track_changes();
    world.git.touch();
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    unpark(&world, ticket);
    place_at_check(&world, ticket);
    let before = world.store.events(ticket).unwrap().len();
    run_from_here(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    assert!(!events[before..].iter().any(|e| e.name == "worktree.moved"));
    assert_eq!(
        events[before..]
            .iter()
            .find(|e| e.name == "check.done")
            .unwrap()
            .payload["commit"],
        head.0
    );
}

/// A check started after placement can leave edits of its own on a retry.
#[test]
fn placed_check_does_not_commit_edits_left_by_its_first_attempt() {
    let world = World::new();
    let ticket = parked_on_a_repair(&world, Repair::Blocked);
    world.git.track_changes();
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    unpark(&world, ticket);
    place_at_check(&world, ticket);
    let checking = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Check {
            checking.set(true);
        }
        Ok(())
    };
    let wait = || {
        if checking.replace(false) {
            yard::cli::stop_jobs(
                &world.store,
                ticket,
                &Some("admin".to_string()),
                "testing",
                Default::default(),
                None,
                &|_| Ok(yard::cli::JobStop::Stopped),
            )
            .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(matches!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Park(_)
    ));
    world.git.touch();
    unpark(&world, ticket);
    let before = world.store.events(ticket).unwrap().len();
    run_from_here(&world, ticket);
    let events = world.store.events(ticket).unwrap();
    assert!(!events[before..].iter().any(|e| e.name == "worktree.moved"));
    assert_eq!(
        events[before..]
            .iter()
            .find(|e| e.name == "check.done")
            .unwrap()
            .payload["commit"],
        head.0
    );
}

/// The same after a plain unpark, and after a repair that failed or ended
/// blocked, ruled or not.
#[test]
fn a_placement_at_check_checks_first_however_the_repair_ended() {
    for (end, ruled) in [
        (Repair::Stopped, false),
        (Repair::Failed, false),
        (Repair::Failed, true),
        (Repair::Blocked, false),
        (Repair::Blocked, true),
    ] {
        let world = World::new();
        let ticket = parked_on_a_repair(&world, end);
        match ruled {
            true => {
                unpark_ruling(&world, ticket, "t1463 check it again");
            }
            false => unpark(&world, ticket),
        }
        place_at_check(&world, ticket);

        let started = run_from_here(&world, ticket);

        assert_eq!(
            started[0].0,
            JobKind::Check,
            "{end:?} {ruled}: {:?}",
            world.record(ticket)
        );
    }
}

/// The new check fails: its repair runs, and its brief carries the earlier
/// ruling.
#[test]
fn a_placed_check_that_fails_is_repaired_with_the_earlier_ruling_in_the_brief() {
    let world = World::new();
    let ticket = parked_on_a_repair(&world, Repair::Stopped);
    world.git.track_changes();
    unpark_ruling(&world, ticket, "t1463 keep the widget");
    place_at_check(&world, ticket);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let started = run_from_here(&world, ticket);

    let kinds = [started[0].0, started[1].0];
    assert_eq!(
        kinds,
        [JobKind::Check, JobKind::Build],
        "{:?}",
        world.record(ticket)
    );
    assert!(
        started[1].1.contains("t1463 keep the widget"),
        "{}",
        started[1].1
    );
}

/// Order decides: a ruled unpark after the placement starts the repair.
#[test]
fn a_ruled_unpark_after_a_placement_at_check_starts_the_repair() {
    for end in [Repair::Stopped, Repair::Failed, Repair::Blocked] {
        let world = World::new();
        let ticket = parked_on_a_repair(&world, end);
        place_at_check(&world, ticket);
        unpark_ruling(&world, ticket, "t1463 repair it");

        let started = run_from_here(&world, ticket);

        assert_eq!(
            started[0].0,
            JobKind::Build,
            "{end:?}: {:?}",
            world.record(ticket)
        );
        assert!(
            started[0].1.contains("t1463 repair it"),
            "{end:?}: {}",
            started[0].1
        );
    }
}

/// Run the ticket until its check number `nth` of this run, which `yard job
/// stop` ends with no result, and unpark it.
fn stop_check(world: &World, ticket: TicketId, nth: u32) {
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let checks = std::cell::Cell::new(0);
    let stopping = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            stopping.set(checks.get() == nth);
        }
        Ok(())
    };
    let wait = || {
        if stopping.replace(false) {
            let by = Some("admin".to_string());
            yard::cli::stop_jobs(
                &world.store,
                ticket,
                &by,
                "testing",
                Default::default(),
                None,
                &|_| Ok(yard::cli::JobStop::Stopped),
            )
            .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Stopped);
    unpark(world, ticket);
}

/// Place the ticket at `repair` under a decision holding `text`.
fn place_at_repair(world: &World, ticket: TicketId, text: &str) {
    place_at(world, ticket, "repair", text);
}

/// Place the ticket at `node` under a decision holding `text`.
pub(super) fn place_at(world: &World, ticket: TicketId, node: &str, text: &str) {
    let post = world
        .store
        .new_post(&yard::store::NewPost {
            sender: "flywheel".into(),
            addressee: Some("owner".into()),
            kind: yard::store::PostKind::Decision,
            ticket: Some(ticket),
            reply_to: None,
            body: text.into(),
        })
        .unwrap();
    let decision = world.store.mint_post_decision(&post).unwrap();
    world
        .store
        .place_ticket(ticket, node, "flywheel", &decision.name(), |_| Ok(()))
        .unwrap();
}

#[test]
fn a_placement_during_a_running_repair_starts_another_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::holds_three"], &[]),
    );
    let builds = std::cell::Cell::new(0);
    let place = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Build {
            builds.set(builds.get() + 1);
            place.set(builds.get() == 2);
        }
        Ok(())
    };
    let wait = || {
        if place.replace(false) {
            place_at_repair(&world, ticket, "t2245 new repair decision");
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    let builds = jobs_of(&world, JobKind::Build);
    assert!(builds.len() >= 3, "{:?}", world.record(ticket));
    let kinds: Vec<_> = world.jobs.started().iter().map(|job| job.kind).collect();
    assert_eq!(
        &kinds[..5],
        &[
            JobKind::Questions,
            JobKind::Build,
            JobKind::Check,
            JobKind::Build,
            JobKind::Build
        ],
        "{kinds:?}"
    );
    assert_eq!(kinds[5], JobKind::Check, "{kinds:?}");
    assert!(
        builds[2].brief.contains("t2245 new repair decision"),
        "{}",
        builds[2].brief
    );
}

/// t-1534: a head whose check was stopped has no result. A placement at
/// `repair` runs the repair next, not that check again, and buys one repair.
/// With no failed check on record the brief carries the decision alone.
#[test]
fn a_placement_at_repair_on_an_unchecked_head_starts_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    stop_check(&world, ticket, 1);
    place_at_repair(&world, ticket, "t1534 repair the widget");

    let started = run_from_here(&world, ticket);

    assert_eq!(started[0].0, JobKind::Build, "{:?}", world.record(ticket));
    let brief = &started[0].1;
    assert!(brief.contains("t1534 repair the widget"), "{brief}");
    assert!(
        brief.contains("## This head has not been checked"),
        "{brief}"
    );
    assert!(brief.contains("No failed check is on record"), "{brief}");
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds.last().unwrap().repair.as_ref().unwrap();
    assert_eq!((repair.tests.len(), repair.log.as_str()), (0, ""));
    assert_eq!(started[1].0, JobKind::Check, "{:?}", world.record(ticket));
}

/// t-1534: the brief carries the last failed check and the commit it ran on,
/// here one from before a merge of main.
#[test]
fn a_placed_repair_on_an_unchecked_head_is_told_of_the_last_failed_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    stop_check(&world, ticket, 2);
    place_at_repair(&world, ticket, "t1534 repair the widget");

    let started = run_from_here(&world, ticket);

    assert_eq!(started[0].0, JobKind::Build, "{:?}", world.record(ticket));
    let events = world.store.events(ticket).unwrap();
    let failed = events
        .iter()
        .find(|event| event.name == "check.failed")
        .unwrap();
    let commit = failed.payload["commit"].as_str().unwrap();
    assert_ne!(commit, "m1");
    let brief = &started[0].1;
    assert!(brief.contains("t1534 repair the widget"), "{brief}");
    assert!(
        brief.contains("## This head has not been checked"),
        "{brief}"
    );
    assert!(
        brief.contains(&format!("it ran on commit {commit}.")),
        "{brief}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds.last().unwrap().repair.as_ref().unwrap();
    assert_eq!(repair.tests, ["widgets::holds_three"]);
}

/// t-1534: a repair that dies keeps the placement.
#[test]
fn a_placed_repair_that_dies_runs_again_after_the_unpark() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    stop_check(&world, ticket, 1);
    place_at_repair(&world, ticket, "t1534 repair the widget");
    // The build of the first run is done: this is the repair's.
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let report = world.run(ticket);
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    unpark(&world, ticket);

    let started = run_from_here(&world, ticket);

    assert_eq!(started[0].0, JobKind::Build, "{:?}", world.record(ticket));
    assert_eq!(started[1].0, JobKind::Check, "{:?}", world.record(ticket));
}

/// t-1534: a build from before the placement is not taken for the placed
/// repair, on a head no check ran on. Nor is it for a placement recorded
/// before `after_job` was: the jobs started up to its time are before it.
#[test]
fn a_build_from_before_the_placement_is_not_taken_for_the_placed_repair() {
    for recorded in [true, false] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let run = world.store.start_run(ticket, "test-host").unwrap();
        for kind in [JobKind::Questions, JobKind::Build] {
            let job = world.store.new_job(run, ticket, kind).unwrap();
            world
                .store
                .finish_job(job.id, JobState::Succeeded, &empty_report(&world), None)
                .unwrap();
        }
        for event in [
            Event::Claimed {
                holder: "lane-a".to_string(),
                worktree: world.worktree(ticket),
            },
            Event::QuestionsAsked {
                job: JobId(1),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
                node: None,
            },
            Event::Built {
                job: JobId(2),
                commit: sha("A"),
                node: None,
            },
        ] {
            append(&world, ticket, &event);
        }
        place_at_repair(&world, ticket, "t1534 repair the widget");
        if !recorded {
            // The same placement as an older yard recorded it.
            let events = world.store.events(ticket).unwrap();
            let placed = events.iter().rfind(|e| e.name == "ticket.placed").unwrap();
            let decision = placed.payload["decision"].as_str().unwrap().to_string();
            let placed = Event::TicketPlaced {
                node: "repair".to_string(),
                by: "flywheel".to_string(),
                decision,
                after_job: None,
            };
            append(&world, ticket, &placed);
        }
        world.git.set_head(sha("A"));
        world.clock.advance(std::time::Duration::from_secs(1));

        let started = run_from_here(&world, ticket);

        let record = world.record(ticket);
        assert_eq!(started[0].0, JobKind::Build, "{recorded}: {record:?}");
        let brief = &started[0].1;
        assert!(brief.contains("t1534 repair the widget"), "{brief}");
        assert!(!record.contains(&"check.unchanged".to_string()));
    }
}

/// How the repair a pass died on, before `check.repaired`, was left.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Interrupted {
    Unchanged,
    Committed,
    Running,
    /// Still running, and it then fails.
    RunningFails,
    /// Still running, and it then ends blocked on a red main.
    RunningMainRed,
    /// Still running, and it then ends blocked on its host.
    RunningBlocked,
}

impl Interrupted {
    /// How the job left running ends, `None` for one that had ended.
    fn ends(self) -> Option<(JobState, JobOutput)> {
        match self {
            Interrupted::Unchanged | Interrupted::Committed => None,
            Interrupted::Running => Some((JobState::Succeeded, JobOutput::None)),
            Interrupted::RunningFails => Some((JobState::Failed, JobOutput::None)),
            Interrupted::RunningMainRed => Some((
                JobState::Failed,
                JobOutput::MainRed {
                    what: "ci fails on main".to_string(),
                },
            )),
            Interrupted::RunningBlocked => Some((
                JobState::Failed,
                JobOutput::Blocked(Blocked {
                    kind: BlockedKind::Environment,
                    text: "the disk is full".to_string(),
                    command: None,
                    cwd: None,
                    refused: None,
                    reading: None,
                }),
            )),
        }
    }
}

/// t-1534: the head's check failed and a pass died before it recorded the
/// repair. A placement at `repair` or `build` after that still buys its own
/// repair: the earlier job is not taken for it, whether it finished, left a
/// commit or still runs, and the check waits for the placed one. One that
/// still runs is waited on, and a failure of its own parks nothing.
#[test]
fn an_interrupted_repair_from_before_the_placement_is_not_taken_for_the_placed_one() {
    for (node, left) in [
        ("repair", Interrupted::Unchanged),
        ("repair", Interrupted::Committed),
        ("repair", Interrupted::Running),
        ("repair", Interrupted::RunningFails),
        ("repair", Interrupted::RunningMainRed),
        ("repair", Interrupted::RunningBlocked),
        ("build", Interrupted::RunningFails),
        ("build", Interrupted::Unchanged),
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let run = world.store.start_run(ticket, "test-host").unwrap();
        for (kind, state) in [
            (JobKind::Questions, Some(JobState::Succeeded)),
            (JobKind::Build, Some(JobState::Succeeded)),
            (JobKind::Check, Some(JobState::Failed)),
            (
                JobKind::Build,
                left.ends().is_none().then_some(JobState::Succeeded),
            ),
        ] {
            let job = world.store.new_job(run, ticket, kind).unwrap();
            if let Some(state) = state {
                world
                    .store
                    .finish_job(job.id, state, &empty_report(&world), None)
                    .unwrap();
            }
        }
        for event in [
            Event::Claimed {
                holder: "lane-a".to_string(),
                worktree: world.worktree(ticket),
            },
            Event::QuestionsAsked {
                job: JobId(1),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
                node: None,
            },
            Event::Built {
                job: JobId(2),
                commit: sha("A"),
                node: None,
            },
            Event::CheckFailed {
                job: JobId(3),
                commit: sha("A"),
                tests: vec!["widgets::holds_three".to_string()],
                running: None,
                log: "check.log".to_string(),
                named: true,
            },
        ] {
            append(&world, ticket, &event);
        }
        place_at(&world, ticket, node, "t1534 repair the widget");
        world.git.set_head(match left {
            Interrupted::Committed => sha("B"),
            _ => sha("A"),
        });
        if let Some((state, output)) = left.ends() {
            world.jobs.script(JobKind::Build, state, output);
        }
        if left == Interrupted::RunningMainRed {
            world.code_host.set_main_red("m-red", &["ci"]);
        }

        let started = run_from_here(&world, ticket);

        let record = world.record(ticket);
        let kinds: Vec<JobKind> = started.iter().map(|(kind, _)| *kind).collect();
        // The commit no record names is taken as a head no job made, so its
        // repair is a fix job.
        let expected: &[JobKind] = match left {
            Interrupted::Unchanged => &[JobKind::Build, JobKind::Check],
            Interrupted::Committed => &[JobKind::Fix, JobKind::Check],
            _ => &[JobKind::Build, JobKind::Build, JobKind::Check],
        };
        assert!(
            kinds.starts_with(expected),
            "{node} {left:?}: {kinds:?} {record:?}"
        );
        let brief = &started[expected.len() - 2].1;
        assert!(brief.contains("t1534 repair the widget"), "{brief}");
        let jobs = world.jobs.started();
        let sent = jobs.iter().rfind(|job| job.repair.is_some()).unwrap();
        let tests = &sent.repair.as_ref().unwrap().tests;
        assert_eq!(tests, &["widgets::holds_three"], "{node} {left:?}");
        // The event names the placed repair, the first job after the four.
        let events = world.store.events(ticket).unwrap();
        let repaired = events.iter().find(|e| e.name == "check.repaired").unwrap();
        assert_eq!(repaired.payload["job"], 5, "{node} {left:?}: {record:?}");
        // What the earlier job ended with is not recorded as the placed one's.
        for event in ["check.main_red", "job.retried", "parked"] {
            assert!(
                !record.contains(&event.to_string()),
                "{node} {left:?}: {record:?}"
            );
        }
    }
}

/// t-1534: a merge of main owed when the ticket was placed at repair is made
/// first. The repair starts next, on the merge, and then the check runs.
#[test]
fn a_placed_repair_starts_after_the_owed_merge_of_main() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    world.git.set_merge_main(MergeMain::UpToDate);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    place_at_repair(&world, ticket, "t1534 repair the widget");
    unpark_ruling(&world, ticket, "merge current main");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let before = world.record(ticket).len();

    let started = run_from_here(&world, ticket);

    let record = world.record(ticket);
    assert_eq!(
        record[before..before + 3],
        ["wait_ci.merged_main", "check.repaired", "check.done"],
        "{record:?}"
    );
    // No build or fix made the merge, so its repair is a fix job.
    assert_eq!(started[0].0, JobKind::Fix, "{record:?}");
    assert_eq!(started[1].0, JobKind::Check, "{record:?}");
    let brief = &started[0].1;
    assert!(brief.contains("t1534 repair the widget"), "{brief}");
    assert!(
        brief.contains("The local check has no result on m1"),
        "{brief}"
    );
}

/// t-1534: a placed repair that ends blocked on a red main waits, with no new
/// job, while main is red and while its checks run. Once main is green it is
/// merged in, if it moved, and the repair the placement still buys runs before
/// the check.
#[test]
fn a_placed_repair_blocked_on_a_red_main_runs_again_once_main_is_green() {
    for merge in [MergeMain::Merged(sha("m1")), MergeMain::UpToDate] {
        let moved = merge != MergeMain::UpToDate;
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        stop_check(&world, ticket, 1);
        place_at_repair(&world, ticket, "t1534 repair the widget");
        world.code_host.set_main_red("m-red", &["ci"]);
        let blocked = JobOutput::MainRed {
            what: "ci fails on main".to_string(),
        };
        world.jobs.script(JobKind::Build, JobState::Failed, blocked);
        let before = world.record(ticket).len();
        let waits = |what: &str| {
            let started = world.jobs.started().len();
            let outcome = world.run(ticket).outcome;
            assert!(
                matches!(&outcome, Outcome::Wait { on: Wait::MainRed(on), .. } if on == what),
                "{outcome:?}"
            );
            world.jobs.started().len() - started
        };

        assert_eq!(waits("ci"), 1, "the placed repair");
        assert_eq!(waits("ci"), 0, "main is red");
        world.code_host.set_main_red("m-new", &[]);
        world.code_host.set_base(BaseCi::Pending);
        assert_eq!(waits("the checks still running on main"), 0);
        assert_eq!(world.record(ticket)[before..], ["check.main_red"]);

        world.code_host.set_base(BaseCi::Green);
        world.git.set_merge_main(merge);
        let started = run_from_here(&world, ticket);

        let record = world.record(ticket);
        let mut expected = vec!["check.main_red"];
        expected.extend(moved.then_some("wait_ci.merged_main_before_rerun"));
        expected.extend(["check.repaired", "check.done"]);
        assert_eq!(
            record[before..before + expected.len()],
            expected,
            "{record:?}"
        );
        assert_eq!(started[0].0, JobKind::Build, "{record:?}");
        assert_eq!(started[1].0, JobKind::Check, "{record:?}");
        let brief = &started[0].1;
        assert!(brief.contains("t1534 repair the widget"), "{brief}");
    }
}
