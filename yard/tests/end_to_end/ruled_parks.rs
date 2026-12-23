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
            .github
            .bodies()
            .iter()
            .any(|(_, body)| body.contains("## Evidence") && body.contains("t1237 20 runs")),
        "{:?}",
        world.github.bodies()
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
        Repair::Stopped | Repair::Failed => JobOutput::None,
    };
    world.jobs.script(JobKind::Build, JobState::Failed, repair);
    // `yard job stop` on the second build job: the failed check's repair.
    let builds = std::cell::Cell::new(0);
    let repairing = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Build {
            builds.set(builds.get() + 1);
            repairing.set(end == Repair::Stopped && builds.get() == 2);
        }
        Ok(())
    };
    let wait = || {
        if repairing.replace(false) {
            let by = Some("admin".to_string());
            yard::cli::stop_jobs(&world.store, ticket, &by, "testing", None, &|_| {
                Ok(yard::cli::JobStop::Stopped)
            })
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
        Repair::Stopped => ParkReason::Stopped,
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
            yard::cli::stop_jobs(&world.store, ticket, &by, "testing", None, &|_| {
                Ok(yard::cli::JobStop::Stopped)
            })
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
        .place_ticket(ticket, "repair", "flywheel", &decision.name(), |_| Ok(()))
        .unwrap();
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

/// t-1534: main is merged after a placement made on a head no check ran on.
/// The repair still runs next, and the build from before the placement is
/// not taken for it.
#[test]
fn a_placed_repair_runs_next_when_main_is_merged_after_the_placement() {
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
    let merged = Event::MainMergedBeforeRerun {
        commit: sha("m1"),
        failed: Vec::new(),
        check_failed: Vec::new(),
    };
    append(&world, ticket, &merged);
    world.git.set_head(sha("m1"));

    let started = run_from_here(&world, ticket);

    assert_eq!(started[0].0, JobKind::Build, "{:?}", world.record(ticket));
}
