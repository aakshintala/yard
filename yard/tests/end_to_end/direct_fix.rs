//! Under `fix_before_full_check`, a failed own check goes to the fix with no
//! full check first (pipeline.md section 1, "Straight to the fix"; t-2768).

use super::group::{finds, grouped_world};
use super::receipts::{from_failure, jobs_of, main_moves_after_the_claim};
use super::verify_and_close::{Hooked, died};
use super::*;

const TEST: &str = "widgets::holds_three";
const RERUN_FIRST: &str = "## Run what failed first";

/// What differs from a repository with the switch on, whose CI runs all the
/// check does here, and a fix that changes nothing.
struct Pass {
    on: bool,
    covered: bool,
    fix_changes: bool,
}

const UNCHANGED: Pass = Pass {
    on: true,
    covered: true,
    fix_changes: false,
};

/// One pass of the ticket, whose `builds`th build is its fix. `after` sees
/// each job start and may end the pass there.
fn pass(
    world: &World,
    ticket: TicketId,
    settings: &Pass,
    after: &dyn Fn(JobKind) -> Result<(), PortError>,
) -> Result<Report, ConductorError> {
    let started = |kind| {
        let fix = match kind {
            JobKind::Build => jobs_of(world, kind).len() == 2,
            kind => kind == JobKind::Fix,
        };
        if fix && !settings.fix_changes {
            world.git.leave_unchanged();
        }
        after(kind)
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
    conductor.repo_mut().fix_before_full_check = settings.on;
    if settings.covered {
        conductor.repo_mut().ci_covers_check_on = vec!["test-host".to_string()];
    }
    conductor.run(ticket)
}

fn run(world: &World, settings: Pass) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(pass(world, ticket, &settings, &|_| Ok(())).unwrap(), done());
    ticket
}

/// The first check fails `failed`, and main has moved since the claim.
fn check_fails_behind_main(failed: &[&str]) -> World {
    let world = World::publish_first();
    let output = local_failure(failed, &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    world
}

#[test]
fn a_failed_check_goes_to_the_fix_with_main_merged_and_no_full_check() {
    let world = check_fails_behind_main(&[TEST]);

    let ticket = run(&world, UNCHANGED);

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 4),
        [
            "check.failed",
            "wait_ci.merged_main_before_rerun",
            "check.rerun_passed",
            "push.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert!(builds[1].brief.contains(RERUN_FIRST), "{}", builds[1].brief);
    assert_eq!(world.git.pushed(), [sha("m1")]);
}

#[test]
fn a_fix_that_changes_something_is_checked() {
    let world = check_fails_behind_main(&[TEST]);

    let ticket = run(
        &world,
        Pass {
            fix_changes: true,
            ..UNCHANGED
        },
    );

    assert_eq!(times(&world, ticket, "check.repaired"), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn with_the_switch_off_main_is_merged_and_the_check_runs_again_first() {
    let world = check_fails_behind_main(&[TEST]);

    run(
        &world,
        Pass {
            on: false,
            ..UNCHANGED
        },
    );

    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn an_unnamed_failure_that_changes_nothing_runs_the_full_check() {
    let world = check_fails_behind_main(&[]);

    let ticket = run(&world, UNCHANGED);

    assert_eq!(
        from_failure(&world.record(ticket), 5),
        [
            "check.failed",
            "wait_ci.merged_main_before_rerun",
            "check.unchanged",
            "check.direct",
            "check.done"
        ]
    );
}

#[test]
fn parts_ci_does_not_cover_run_after_a_fix_that_changes_nothing() {
    let world = check_fails_behind_main(&[TEST]);

    let ticket = run(
        &world,
        Pass {
            covered: false,
            ..UNCHANGED
        },
    );

    assert_eq!(times(&world, ticket, "check.unchanged"), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn a_conflict_with_main_still_goes_to_repair_first() {
    let world = check_fails_behind_main(&[TEST]);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    main_moves_after_the_claim(&world, conflict);

    let ticket = run(
        &world,
        Pass {
            fix_changes: true,
            ..UNCHANGED
        },
    );

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 2),
        ["check.failed", "merge.repair_started"]
    );
}

/// The conductor dies as the `dies`th job of `kind` starts, and the switch is
/// changed before the ticket is taken up again.
fn partway(kind: JobKind, dies: usize, first: bool) -> (World, TicketId) {
    let world = check_fails_behind_main(&[TEST]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let die = |started| match started == kind && jobs_of(&world, kind).len() == dies {
        true => Err(died()),
        false => Ok(()),
    };
    let before = Pass {
        on: first,
        ..UNCHANGED
    };
    pass(&world, ticket, &before, &die).unwrap_err();
    let after = Pass {
        on: !first,
        ..UNCHANGED
    };
    assert_eq!(pass(&world, ticket, &after, &|_| Ok(())).unwrap(), done());
    (world, ticket)
}

#[test]
fn a_check_started_before_the_switch_finishes_under_the_old_rule() {
    let (world, ticket) = partway(JobKind::Check, 1, false);

    assert_eq!(times(&world, ticket, "check.to_fix"), 0);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_ticket_partway_to_its_fix_goes_on_when_the_switch_is_turned_off() {
    let (world, ticket) = partway(JobKind::Build, 2, true);

    assert_eq!(times(&world, ticket, "parked"), 0);
    assert_eq!(times(&world, ticket, "check.rerun_passed"), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
}

#[test]
fn a_groups_check_only_fix_reruns_what_failed_and_no_full_check_follows() {
    let world = grouped_world();
    let output = local_failure(&[TEST], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));

    let ticket = run(&world, UNCHANGED);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains(RERUN_FIRST), "{}", fixes[0].brief);
    assert_eq!(times(&world, ticket, "check.rerun_passed"), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert_eq!(world.git.pushed(), [sha("m1")]);
}

#[test]
fn a_groups_fix_with_findings_has_main_merged_and_reruns_what_failed() {
    let world = grouped_world();
    let output = local_failure(&[TEST], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    finds(&world, JobKind::Review, "holds four");
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));

    let ticket = run(
        &world,
        Pass {
            fix_changes: true,
            ..UNCHANGED
        },
    );

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes[0].findings.len(), 1);
    assert!(fixes[0].brief.contains(RERUN_FIRST), "{}", fixes[0].brief);
    assert_eq!(times(&world, ticket, "wait_ci.merged_main_before_rerun"), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}
