use super::*;

#[test]
fn a_repair_that_commits_no_merge_parks_with_the_worktree_as_it_was() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NoCommit);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report.seen.contains("the repair left uncommitted changes"),
        "{}",
        report.seen
    );
    assert!(!world.git.merging());
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c1")
    );
    assert_eq!(
        from_repair(&world, ticket),
        ["merge.repair_started", "parked"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A repair may merge a later main than the one asked for: the head is a
/// merge of the head before and a main that holds the one asked for, so it
/// is accepted, and the main it merged is the one recorded (D-399-1).
#[test]
fn a_repair_that_merges_a_newer_main_is_accepted_and_records_the_main_it_merged() {
    let world = World::publish_first();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NewerMain);

    let report = world.run(ticket);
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
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
    let events = world.store.events(ticket).unwrap();
    let started = events
        .iter()
        .find(|e| e.name == "merge.repair_started")
        .unwrap();
    assert_eq!(started.payload["main"], "main1");
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1+1");
    assert_eq!(repaired.payload["commit"], "c2");
    let head = sha("c2");
    let parents = world.git.parents(&world.worktree(ticket), &head).unwrap();
    assert_eq!(parents, [sha("c1"), sha("main1+1")]);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    // The PR body's note names the main merged, not the one asked for.
    let bodies = world.code_host.bodies();
    assert!(
        bodies[0]
            .1
            .contains("- main main1+1, conflicted in src/widget.rs"),
        "{}",
        bodies[0].1
    );

    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

/// The newer main need not still be in main's history: a main force-pushed
/// while the repair ran leaves the merged commit off it, and the repair that
/// contains the requested main is still accepted.
#[test]
fn a_repair_that_merges_a_newer_main_no_longer_in_main_is_accepted() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NewerMainOffMain);

    let report = world.run(ticket);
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
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1+1");
}

/// A repair that merges a main older than the one asked for is refused: the
/// branch would still lack the main it conflicted with.
#[test]
fn a_repair_that_merges_an_older_main_parks_with_the_worktree_as_it_was() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::OlderMain);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report.seen.starts_with(
            "merging main main1 conflicts in src/widget.rs, and the repair made no merge \
             commit: the head c2 is not a merge commit of c1 and main1 or a later main"
        ),
        "{}",
        report.seen
    );
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c1")
    );
    assert_eq!(
        from_repair(&world, ticket),
        ["merge.repair_started", "parked"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A repaired merge that fails the local check sends the lane's last build
/// back once, its own grant; a failure after that parks as the merge's
/// (D-241-1).
#[test]
fn a_repaired_merge_that_fails_the_local_check_twice_parks_as_a_merge_conflict() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report
            .seen
            .contains("the repaired merge fails the local check"),
        "{}",
        report.seen
    );
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.failed",
            "check.repaired",
            "parked"
        ]
    );
    // The fix job is the merge's; the build answers for the merged tree.
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A ruling on that park merges current main on top of the repaired merge:
/// a conflict goes to the merge repair, with the ruling and the park it
/// answers in its brief, not a rerun of the check (D-239-1).
#[test]
fn a_ruling_on_a_repaired_merge_that_fails_the_check_repairs_a_merge_of_current_main() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // The merge's own grant sends the build back once; the second failure parks.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    let park = last_park_seq(&world, ticket);
    let repaired = world.git.current_head(&world.worktree(ticket)).unwrap();
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main2"),
        paths: vec!["src/widget.rs".to_string()],
    });
    let name = unpark_ruling(&world, ticket, "merge current main and keep both changes");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 5],
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done"
        ],
        "{record:?}"
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    let repair = &fixes[1];
    assert_eq!(
        repair.conflict,
        Some(MergeConflict {
            main: sha("main2"),
            files: vec!["src/widget.rs".to_string()],
            generated: Vec::new(),
        })
    );
    assert!(
        repair
            .brief
            .contains("merge current main and keep both changes"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    // Main went on top of the earlier repaired merge: no reset.
    let events = world.store.events(ticket).unwrap();
    let second = events
        .iter()
        .rev()
        .find(|e| e.name == "merge.repaired")
        .unwrap();
    assert_ne!(second.payload["commit"], serde_json::json!(repaired.0));
    assert_eq!(second.payload["main"], "main2");
}

/// A ruling's merge of main that finds main already in the branch has
/// nothing to merge: the check repair starts on the branch as it stands, with
/// the ruling and the park it answers in its brief, as for a check-step
/// `job_failed` park (D-239-2). It is no new park and no bare rerun.
#[test]
fn a_ruling_on_a_repaired_merge_with_main_already_merged_starts_the_check_repair() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // The merge's own grant sends the build back once; the second failure parks.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    let park = last_park_seq(&world, ticket);
    world.git.set_merge_main(MergeMain::UpToDate);
    let name = unpark_ruling(&world, ticket, "merge current main");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.repaired", "{record:?}");
    // The merge's fix job is the only fix; the grant and the repair go to the
    // build that answers for the merged tree.
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(
        builds.len(),
        3,
        "the build, the grant, then the check repair"
    );
    let repair = &builds[2];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge current main"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    // The repair came before any further check: the three earlier checks (the
    // two failures and the one on the grant's rebuilt head), and the one that
    // follows the repair.
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 4);
}

/// A `merge_conflict` park on a head no check has run on: the park of a merge
/// repair that failed, with a commit by hand since.
fn conflict_park_on_an_unchecked_head(world: &World) -> (TicketId, i64) {
    let ticket = conflicting_at_ci_wait(world);
    world.git.set_merge_main(MergeMain::UpToDate);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    let park = last_park_seq(world, ticket);
    let commit = world.git.current_head(&world.worktree(ticket)).unwrap();
    append(world, ticket, &Event::WorktreeMoved { commit });
    (ticket, park)
}

/// A `merge_conflict` park with no failed check on the head: a ruling whose
/// merge of main finds main already in the branch runs the check first, and
/// its failure starts the check repair with the ruling in its brief (P-600).
#[test]
fn a_ruling_on_a_conflict_park_with_no_failed_check_runs_the_check_then_repairs_its_failure() {
    let world = World::new();
    let (ticket, park) = conflict_park_on_an_unchecked_head(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let name = unpark_ruling(&world, ticket, "merge current main");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
    let repair = &jobs_of(&world, JobKind::Fix)[0];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge current main"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
}

/// The same park, and the check passes: no repair starts and the ticket goes
/// on to the next step.
#[test]
fn a_ruling_on_a_conflict_park_with_no_failed_check_goes_on_when_the_check_passes() {
    let world = World::new();
    let (ticket, _) = conflict_park_on_an_unchecked_head(&world);
    unpark_ruling(&world, ticket, "merge current main");

    let report = world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::StaleConflict,
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
}

/// A `merge_conflict` park on a head the local check passed on, with main
/// already in the branch.
fn conflict_park_on_a_checked_head(world: &World) -> TicketId {
    let ticket = conflicting_at_ci_wait(world);
    world.git.set_merge_main(MergeMain::UpToDate);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(jobs_of(world, JobKind::Check).len(), 1);
    ticket
}

/// The head's check passed: a ruling does not park again. The check runs
/// again first, and a pass goes on to the next step (D-239-4, D-244-1).
#[test]
fn a_ruling_on_a_conflict_park_whose_head_passed_the_check_reruns_the_check() {
    let world = World::new();
    let ticket = conflict_park_on_a_checked_head(&world);
    unpark_ruling(&world, ticket, "merge current main");

    let report = world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    // GitHub still reads the PR as conflicting: waited on, not parked on.
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::StaleConflict,
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
}

/// The same park, and the rerun check fails: the check repair starts with the
/// ruling and the park in its brief (D-239-4, D-244-1).
#[test]
fn a_ruling_on_a_conflict_park_whose_head_passed_the_check_repairs_a_failed_rerun() {
    let world = World::new();
    let ticket = conflict_park_on_a_checked_head(&world);
    let park = last_park_seq(&world, ticket);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let name = unpark_ruling(&world, ticket, "merge current main");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2, "the build, then its check repair");
    let repair = &builds[1];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge current main"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
}

/// The same park, unparked with no ruling: unchanged. No check runs, and
/// GitHub's conflict with main already merged parks again.
#[test]
fn a_plain_unpark_on_a_conflict_park_whose_head_passed_the_check_is_unchanged() {
    let world = World::new();
    let ticket = conflict_park_on_a_checked_head(&world);
    unpark(&world, ticket);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report
            .seen
            .contains("main is already merged into the branch"),
        "{}",
        report.seen
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

/// A plain unpark of a check repair that changed nothing reruns the check; the
/// rerun fails and parks; a ruling then starts the check repair, with the
/// ruling and that park in its brief, not a third bare check.
#[test]
fn a_ruling_after_a_plain_unpark_whose_rerun_failed_starts_the_check_repair() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("the rerun fails and parks");
    };
    let park = last_park_seq(&world, ticket);
    let name = unpark_ruling(&world, ticket, "merge origin/main into the branch");

    world.run(ticket);

    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3, "build, repair, ruled repair");
    let repair = &builds[2];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge origin/main into the branch"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `job_failed`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    let record = world.record(ticket);
    let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.repaired", "{record:?}");
}

/// A plain unpark of that park reruns the check on the repaired merge.
#[test]
fn a_plain_unpark_of_a_repaired_merge_that_fails_the_check_reruns_the_check() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // The merge's own grant sends the build back once; the second failure parks.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    unpark(&world, ticket);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

#[test]
fn a_repaired_merge_whose_failed_tests_the_base_shares_parks_whatever_base_ci_shows() {
    for base in [BaseCi::Green, BaseCi::Red, BaseCi::Pending] {
        let world = World::new();
        world.code_host.set_base(base);
        let ticket = conflicting_at_ci_wait(&world);
        conflict_in_widget(&world);
        for _ in 0..2 {
            let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
            world.jobs.script(JobKind::Check, JobState::Failed, output);
        }

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Check);
        assert_eq!(report.reason, ParkReason::MergeConflict);
        assert!(
            report
                .seen
                .contains("the repaired merge fails the local check"),
            "{}",
            report.seen
        );
        assert_eq!(
            from_repair(&world, ticket),
            [
                "merge.repair_started",
                "merge.repaired",
                "merge.resolved",
                "check.failed",
                "check.repaired",
                "parked"
            ]
        );
        assert!(
            world
                .store
                .list_tickets()
                .unwrap()
                .iter()
                .all(|t| !t.title.starts_with("Host fails"))
        );
    }
}

#[test]
fn a_restart_while_the_retry_of_a_refused_merge_repair_runs_waits_on_the_retry() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    refused(&world, JobKind::Fix);
    let fixes = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Fix {
            fixes.set(fixes.get() + 1);
            if fixes.get() == 2 {
                return Err(died());
            }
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
    assert!(conductor.run(ticket).is_err());
    assert_eq!(retries(&world, ticket).len(), 1);
    assert!(world.git.merging());

    // The next pass waits on the retry, not on the refused first job, and
    // judges what the retry left.
    world.run(ticket);
    assert_eq!(count(&world, JobKind::Fix), 2);
    let record = from_repair(&world, ticket);
    assert!(record.contains(&"merge.repaired".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
}

#[test]
fn a_pass_that_died_while_the_merge_repair_ran_waits_on_that_job_and_starts_no_second() {
    let world = World::publish_first();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let started = |kind| match kind {
        JobKind::Fix => Err(died()),
        _ => Ok(()),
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
    assert!(conductor.run(ticket).is_err());
    assert_eq!(from_repair(&world, ticket), ["merge.repair_started"]);
    assert!(world.git.merging());

    // yardd starts again: the next pass finds the job and waits on it.
    world.run(ticket);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    let fixes: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 1);
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["job"], fixes[0].id.0);
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
}

/// A yardd whose one build slot is taken by another job, so a build or check
/// starts only by queueing in the real gate.
pub(super) struct FullHost {
    shared: yard::service::Shared,
    starts: yard::service::gate::Starts,
}

impl FullHost {
    fn new() -> FullHost {
        let shared = yard::service::Shared::new(1);
        // Another ticket's job holds the host's one job slot: a build or
        // fix job takes a job slot, not a build slot (D-178-2).
        let slots = shared.slots("test-host");
        slots.set_job_caps(Some(1), Some(1));
        let other = yard::service::gate::JobAsk {
            ticket: None,
            repo: "example/other".to_string(),
            fix: false,
        };
        slots.reserve_job("other-ticket-job", None, other);
        FullHost {
            shared,
            starts: Default::default(),
        }
    }

    /// A pass over `ticket` through the gate on this host's slots. The queue
    /// bound is short, so a start that finds the slot taken ends the pass as
    /// a wait.
    pub(super) fn run(&self, world: &World, ticket: TicketId) -> Result<Report, ConductorError> {
        let slots = self.shared.slots("test-host");
        let gate = yard::service::gate::Gated {
            jobs: &world.jobs,
            slots: &slots,
            review_slots: None,
            starts: &self.starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| yard::service::gate::Need::default(),
            store: &world.store,
            holder: "lane-a",
            lease: LEASE,
            queue: Duration::from_millis(1),
            retry: Duration::from_secs(30),
            spend_factor: yard::config::Limits::DEFAULT.spend_factor,
            paused: &|| None,
            host_check: None,
        };
        world.conductor_over("lane-a", &gate).run(ticket)
    }
}

/// yardd starts again, through the step its `main` runs: the unfinished jobs
/// the runner has no job for are ended as not started, and the slots begin
/// empty. The config names the one local host the passes run on.
pub(super) fn restart_yardd(world: &World) -> FullHost {
    let text = include_str!("../../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace("lane-host", "test-host");
    let config = yard::config::Config::parse(&text, &world.passes).unwrap();
    assert!(!config.remote("test-host"));
    let shared = yard::service::Shared::new(1);
    yard::service::reserve_at_start(&config, &world.store, &shared, &|| Ok(&world.jobs)).unwrap();
    FullHost {
        shared,
        starts: Default::default(),
    }
}

/// The jobs of `kind` on `ticket`, oldest first.
fn rows_of(world: &World, ticket: TicketId, kind: JobKind) -> Vec<yard::store::Job> {
    let rows = world.store.jobs(ticket).unwrap();
    rows.into_iter().filter(|job| job.kind == kind).collect()
}

#[test]
fn a_merge_repair_that_never_started_before_a_restart_runs_again_and_does_not_park() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    // The repair is queued in the gate behind a full slot; the runner never
    // starts it.
    let full = FullHost::new();
    let report = full.run(&world, ticket).unwrap();
    assert!(
        matches!(report.outcome, Outcome::Wait { .. }),
        "{:?}",
        report.outcome
    );
    assert_eq!(count(&world, JobKind::Fix), 0);
    assert_eq!(from_repair(&world, ticket), ["merge.repair_started"]);
    assert!(world.git.merging());
    assert_eq!(rows_of(&world, ticket, JobKind::Fix).len(), 1);

    let restarted = restart_yardd(&world);
    let ended = rows_of(&world, ticket, JobKind::Fix);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].state, Some(JobState::Failed));
    assert!(ended[0].never_started(), "{:?}", ended[0].log);

    // The next pass runs the repair, and judges the job that ran.
    restarted.run(&world, ticket).unwrap();
    assert_eq!(count(&world, JobKind::Fix), 1);
    let fixes = rows_of(&world, ticket, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    let record = from_repair(&world, ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["job"], fixes[1].id.0);
}

#[test]
fn a_build_that_never_started_before_a_restart_runs_again_and_does_not_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    let full = FullHost::new();
    let report = full.run(&world, ticket).unwrap();
    assert!(
        matches!(report.outcome, Outcome::Wait { .. }),
        "{:?}",
        report.outcome
    );
    assert_eq!(count(&world, JobKind::Build), 0);
    // A build held for a job slot records no job (D-178-2: it waits for a
    // job slot, not a build slot), so the restart has none to end.
    assert_eq!(rows_of(&world, ticket, JobKind::Build).len(), 0);
    let restarted = restart_yardd(&world);
    assert_eq!(rows_of(&world, ticket, JobKind::Build).len(), 0);

    assert_eq!(restarted.run(&world, ticket).unwrap(), done());
    assert_eq!(count(&world, JobKind::Build), 1);
    assert_eq!(rows_of(&world, ticket, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn a_merge_of_main_that_conflicts_three_times_gets_three_repairs_and_no_park() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    for n in 1..=3 {
        // Each conflict is against a newer main.
        conflict_against(&world, n);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert!(!world.git.merging());
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        assert_eq!(world.git.pushed().last(), Some(&head));
        conflict_on(&world, &head.0);
    }
    assert_eq!(times(&world, ticket, "merge.repair_started"), 3);
    assert_eq!(times(&world, ticket, "merge.repaired"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
    let mains: Vec<_> = jobs_of(&world, JobKind::Fix)
        .iter()
        .map(|job| job.conflict.as_ref().unwrap().main.clone())
        .collect();
    assert_eq!(mains, [sha("main1"), sha("main2"), sha("main3")]);
    // The third repair passes the threshold: a notice to the taker of a
    // conflict park, in no thread, like a stop's, listing each repair and
    // the files it touched (t-697).
    let taker = world.store.park_taker("merge_conflict", ticket).unwrap();
    let notices: Vec<_> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| {
            post.ticket == Some(ticket) && post.body.contains("conflicts with main repaired")
        })
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    let notice = &notices[0];
    assert_eq!(
        (notice.sender.as_str(), notice.addressee.as_str()),
        ("yardd", taker.as_str())
    );
    assert_eq!(notice.topic, None);
    assert!(
        world.store.topic(notice.id).is_err(),
        "a notice opens no thread"
    );
    assert!(world.store.open_topics(&taker).unwrap().is_empty());
    for (n, main) in ["main1", "main2", "main3"].iter().enumerate() {
        let line = format!("{}. main {}: src/widget.rs", n + 1, sha(main));
        assert!(notice.body.contains(&line), "{line} in {}", notice.body);
    }
}

#[test]
fn a_conflict_after_two_clean_merges_of_main_is_still_repaired() {
    let world = World::publish_first();
    let ticket = conflicting_at_ci_wait(&world);
    for (merge, head) in [("m1", "m1"), ("m2", "m2")] {
        world.git.set_merge_main(MergeMain::Merged(sha(merge)));
        world.run(ticket);
        conflict_on(&world, head);
    }
    conflict_in_widget(&world);

    world.run(ticket);
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed().len(), 4);
}

#[test]
fn three_clean_merges_of_main_in_a_row_park_nothing() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    for head in ["m1", "m2", "m3"] {
        world.git.set_merge_main(MergeMain::Merged(sha(head)));
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        conflict_on(&world, head);
    }
    assert_eq!(
        world.git.pushed(),
        [sha("c1"), sha("m1"), sha("m2"), sha("m3")]
    );
    assert_eq!(times(&world, ticket, "wait_ci.merged_main"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
}

#[test]
fn a_resolution_in_the_worktree_after_a_failed_repair_parked_is_adopted() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NoCommit);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    let before = world.record(ticket).len();
    // A lane agent merges main by hand as r1 and does not push: GitHub still
    // shows c1 conflicting, and git has nothing left to merge.
    world.git.set_merge_main(MergeMain::UpToDate);
    world.git.merge_main_by_hand(sha("r1"));

    world.run(ticket);
    assert_eq!(
        world.record(ticket)[before..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed().last(), Some(&sha("r1")));
}

/// A ticket whose one finding was fixed as c2, with GitHub showing c2 green
/// and then, once the verify starts, conflicting with main: the conflict is
/// first seen at the merge step. `merge` is what merging main then gives.
pub(super) fn conflicting_at_merge(world: &World, merge: MergeMain) -> (TicketId, Report) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(world);
    // The first pass stops at the CI wait on the fix: GitHub still shows c1.
    world.run(ticket);
    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green.clone()).unwrap();
    world.git.set_merge_main(merge);

    let started = |kind| {
        if kind == JobKind::Verify {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.code_host.set_pr(PrNumber(1), conflicting)?;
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
    (ticket, conductor.run(ticket).unwrap())
}

#[test]
fn a_pr_that_conflicts_at_the_merge_step_gets_main_merged_and_merges_with_no_new_review() {
    let world = World::publish_first();
    let (ticket, report) = conflicting_at_merge(&world, MergeMain::Merged(sha("m1")));

    // GitHub still shows c2 after the push of the merge: a wait.
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    let green = FakeCodeHost::snapshot(&sha("m1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let verified = record
        .iter()
        .position(|name| name == "verify.done")
        .unwrap();
    assert_eq!(
        record[verified..],
        [
            "verify.done",
            "wait_ci.merged_main",
            "check.done",
            "push.done",
            "wait_ci.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done",
        ]
    );
    // One review of each kind and one verify, all before the merge of main.
    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|seen| **seen == kind).count();
    assert_eq!(count(JobKind::Review), 1);
    assert_eq!(count(JobKind::Verify), 1);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("m1")]);
    assert_eq!(
        world.code_host.statuses(),
        [(sha("m1"), ReviewStatus::Approved)]
    );
}

#[test]
fn a_conflict_at_the_merge_step_is_repaired_and_one_review_reads_the_resolution() {
    let world = World::publish_first();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    let (ticket, report) = conflicting_at_merge(&world, conflict);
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
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );

    let green = FakeCodeHost::snapshot(&sha("c3"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        from_repair(&world, ticket)[5..8],
        ["wait_ci.done", "review.done", "merge.done"]
    );
    // A model wrote the merge: one review of its resolution, on the review
    // brief for merges, and the code and behaviour reviews stand (D-52-1).
    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|seen| **seen == kind).count();
    assert_eq!(count(JobKind::Review), 2);
    assert_eq!(count(JobKind::Behaviour), 1);
    let reviews = jobs_of(&world, JobKind::Review);
    let section = reviews[1].merge_review.as_deref().unwrap();
    assert!(section.contains("`src/widget.rs`"), "{section}");
    assert!(section.contains("c3"), "{section}");
    // The title is in the brief, once, and not in the section.
    let title = world.store.ticket(ticket).unwrap().title;
    assert!(!section.contains(&title), "{section}");
    assert!(reviews[1].brief.contains(&title), "{}", reviews[1].brief);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("c3")]);
}

#[test]
fn a_repair_at_the_merge_step_that_leaves_markers_parks_and_a_resolution_in_the_worktree_is_adopted()
 {
    let world = World::publish_first();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    world.git.set_repair(FakeRepair::Markers);
    let (ticket, report) = conflicting_at_merge(&world, conflict);

    let Outcome::Park(report) = report.outcome else {
        panic!("expected a park, got {report:?}");
    };
    assert_eq!(report.step, Step::Merge);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(
        report.seen,
        "merging main main1 conflicts in src/widget.rs, and the repair left conflict markers \
         in src/widget.rs"
    );
    // The merge commit the job left is dropped: the worktree is at c2.
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c2")
    );
    assert!(
        !world
            .record(ticket)
            .contains(&"wait_ci.merged_main".to_string())
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    // A lane resolves the conflict in the worktree as r1 and unparks: the
    // conductor adopts r1 as the merge of main and ships it.
    world.git.set_merge_main(MergeMain::UpToDate);
    world.git.merge_main_by_hand(sha("r1"));
    let by = serde_json::json!({ "by": "lane" });
    world.store.append_event(ticket, "unparked", &by).unwrap();
    let report = world.run(ticket);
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
    let record = world.record(ticket);
    assert_eq!(
        record[record.len() - 3..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("r1")]);

    let green = FakeCodeHost::snapshot(&sha("r1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        world
            .job_kinds()
            .iter()
            .filter(|kind| **kind == JobKind::Verify)
            .count(),
        1
    );
}

#[test]
fn a_head_someone_else_pushed_parks_as_head_moved_and_the_pushed_head_resumes_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The PR opens on the pushed commit, c1, with its checks still running.
    world.code_host.open_with(CheckState::Pending);
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);

    // Someone pushes c2 to the branch, a commit on top of c1. GitHub shows it.
    let outside = world.git.commit_from_outside();
    assert_eq!(outside, sha("c2"));
    let shows = FakeCodeHost::snapshot(&outside, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), shows).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::HeadMoved);
    assert!(report.seen.contains("c2"), "{}", report.seen);
    assert!(report.seen.contains("c1"), "{}", report.seen);
    assert_eq!(world.record(ticket).last().unwrap(), "parked");

    // The conductor neither pushed nor merged over the outside commit.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert!(world.code_host.statuses().is_empty());

    // The head goes back to the pushed commit: the same ticket carries on.
    let back = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), back).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

#[test]
fn a_moved_head_on_a_conflicting_pr_parks_before_main_is_merged() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let outside = world.git.commit_from_outside();
    conflict_on(&world, &outside.0);
    // Were main merged, it would push m1.
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::HeadMoved);
    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.merged_main".to_string()));
    assert!(!record.contains(&"wait_ci.rerun".to_string()));
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// Run one ticket to done with `deep_paths` as the repo's deep prefixes.
fn run_with_deep_paths(world: &World, ticket: TicketId, deep_paths: &[&str]) -> Report {
    try_run_with_deep_paths(world, ticket, deep_paths).unwrap()
}

fn try_run_with_deep_paths(
    world: &World,
    ticket: TicketId,
    deep_paths: &[&str],
) -> Result<Report, ConductorError> {
    let mut conductor = world.conductor("lane-a");
    use_pipelines(&mut conductor, Default::default());
    let repo = conductor.repo_mut();
    repo.receipt_days = 0;
    repo.deep_paths = deep_paths.iter().map(|path| path.to_string()).collect();
    conductor.run(ticket)
}

/// A ticket a `--direct`-style runner has taken to review: its jobs give no
/// review, verify or diagnose result, so the run stopped there (D-474-1).
fn direct_at_review(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.unread(&[
        JobKind::Diagnose,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Verify,
    ]);
    let stopped = world.conductor("lane-a").run(ticket);
    assert!(
        matches!(
            stopped,
            Err(ConductorError::NeedsYardd {
                step: Step::Review,
                ..
            })
        ),
        "{stopped:?}"
    );
    ticket
}

fn assert_needs_yardd_at_review(result: Result<Report, ConductorError>) {
    assert!(
        matches!(
            result,
            Err(ConductorError::NeedsYardd {
                step: Step::Review,
                ..
            })
        ),
        "{result:?}"
    );
}

#[test]
fn a_direct_run_at_review_with_a_worktree_to_reroot_leaves_the_record_as_it_is() {
    let world = World::new();
    let ticket = direct_at_review(&world);
    let before = world.store.events(ticket).unwrap();
    let started = world.jobs.started().len();
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    world.git.locate_next(Located::Rerooted {
        worktree: Worktree {
            path: "/elsewhere/worktrees/example/widgets/t-1".into(),
            branch: recorded.branch,
        },
        commit: sha("c9"),
    });

    assert_needs_yardd_at_review(world.conductor("lane-a").run(ticket));

    assert_eq!(world.store.events(ticket).unwrap(), before);
    assert_eq!(world.jobs.started().len(), started);
}

#[test]
fn a_direct_run_at_review_with_no_worktree_to_find_does_not_park() {
    let world = World::new();
    let ticket = direct_at_review(&world);
    let before = world.store.events(ticket).unwrap();
    world.git.locate_next(Located::Missing);

    assert_needs_yardd_at_review(world.conductor("lane-a").run(ticket));

    assert_eq!(world.store.events(ticket).unwrap(), before);
}

#[test]
fn a_direct_run_at_review_under_a_deep_path_does_not_raise_the_tier() {
    let world = World::new();
    let ticket = direct_at_review(&world);
    let before = world.store.events(ticket).unwrap();
    world.git.set_changed_paths(&["yard/src/store/mod.rs"]);

    assert_needs_yardd_at_review(try_run_with_deep_paths(&world, ticket, &["yard/src/store"]));

    assert_eq!(world.store.events(ticket).unwrap(), before);
}

#[test]
fn a_reroot_raises_only_for_the_branchs_deep_paths() {
    for (paths, raises) in [(vec![], false), (vec!["deep/branch"], true)] {
        let world = World::new();
        let ticket = parked_at_check(&world);
        let recorded = world.git.worktree(REPO, ticket).unwrap();
        world.git.locate_next(Located::Rerooted {
            worktree: recorded,
            commit: sha("c1"),
        });
        world.git.set_changed_paths(&paths);
        assert_eq!(run_with_deep_paths(&world, ticket, &["deep"]), done());
        let record = world.record(ticket);
        assert!(
            record.contains(&"worktree.rerooted".to_string()),
            "{record:?}"
        );
        assert_eq!(
            record.contains(&"tier.raised".to_string()),
            raises,
            "{record:?}"
        );
    }
}

#[test]
fn a_failed_changed_paths_read_stops_the_step_without_a_raise() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    world.git.locate_next(Located::Rerooted {
        worktree: recorded,
        commit: sha("c1"),
    });
    world.git.set_changed_paths(&["deep/branch"]);
    world.git.fail_next_changed_paths();
    let before = world.jobs.started().len();
    let error = try_run_with_deep_paths(&world, ticket, &["deep"]).unwrap_err();
    assert!(error.to_string().contains("main fetch failed"), "{error}");
    assert_eq!(world.jobs.started().len(), before);
    let record = world.record(ticket);
    assert!(
        record.contains(&"worktree.rerooted".to_string()),
        "{record:?}"
    );
    assert!(!record.contains(&"tier.raised".to_string()), "{record:?}");
}

#[test]
fn a_diff_under_a_deep_path_raises_the_tier_once_and_its_reviews_run_deep() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_changed_paths(&["yard/src/store/mod.rs", "README.md"]);

    assert_eq!(
        run_with_deep_paths(&world, ticket, &["yard/src/store"]),
        done()
    );

    let raises: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "tier.raised")
        .collect();
    assert_eq!(raises.len(), 1);
    assert_eq!(
        raises[0].payload,
        serde_json::json!({"to": "deep", "paths": ["yard/src/store/mod.rs", "README.md"]})
    );
    let specs = world.jobs.started();
    for spec in &specs {
        if matches!(spec.kind, JobKind::Review | JobKind::Behaviour) {
            assert_eq!(spec.tier, Tier::Deep, "{}", spec.kind);
        }
    }
    assert!(specs.iter().any(|spec| spec.kind == JobKind::Behaviour));
}

#[test]
fn a_diff_outside_the_deep_paths_keeps_the_set_tier_and_records_no_raise() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_changed_paths(&["yard/src/storefront.rs"]);

    assert_eq!(
        run_with_deep_paths(&world, ticket, &["yard/src/store"]),
        done()
    );

    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "tier.raised")
    );
    assert!(
        world
            .jobs
            .started()
            .iter()
            .all(|spec| spec.tier == Tier::Normal)
    );
}

#[test]
fn a_tier_set_while_the_build_runs_is_the_tier_of_the_reviews_after_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_changed_paths(&["README.md"]);
    let set_deep = |kind: JobKind| {
        if kind == JobKind::Build {
            world
                .store
                .set_tier(ticket, Tier::Deep, "surveyor")
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &set_deep,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let mut outcome = conductor.run(ticket).unwrap().outcome;
    for _ in 0..10 {
        let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = &outcome
        else {
            break;
        };
        let green = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), green).unwrap();
        outcome = conductor.run(ticket).unwrap().outcome;
    }

    let specs = world.jobs.started();
    let build = specs
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert_eq!(build.tier, Tier::Normal);
    let reviews: Vec<_> = specs
        .iter()
        .filter(|spec| matches!(spec.kind, JobKind::Review | JobKind::Behaviour))
        .collect();
    assert!(!reviews.is_empty(), "{outcome:?}");
    for spec in reviews {
        assert_eq!(spec.tier, Tier::Deep, "{}", spec.kind);
    }
}

/// t-802: a repair whose job commits once more after its merge (a format
/// fix) is accepted and pushed, and the ticket goes on to wait_ci.
#[test]
fn a_repair_with_a_commit_after_its_merge_is_pushed_and_waits_for_ci() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let worktree = world.worktree(ticket);
    // The job's merge commit, then one single-parent commit on top of it,
    // in the repair job alone.
    let repairing = Cell::new(false);
    let started = |kind| {
        repairing.set(kind == JobKind::Fix);
        Ok(())
    };
    let wait = || {
        if repairing.replace(false) {
            world.git.changed(&worktree)?;
            let follow_up = world.git.commit_from_outside();
            world.git.set_head(follow_up);
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let report = conductor.run(ticket).unwrap();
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
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c3")]);
}
