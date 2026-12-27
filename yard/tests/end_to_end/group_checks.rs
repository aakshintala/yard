//! A group's failed check: it goes to the group's one fix with the open
//! findings, or to a check-only fix that is no round (pipeline.md section 1,
//! "Groups"; t-1738).

use super::group::{GROUPED, at, fails_the_check, finds, grouped_world, world_of};
use super::*;
use yard::conductor::ParkReport;
use yard::ports::job_runner::{JobSpec, check_log_line};

const TEST: &str = "widgets::holds_three";
const FINDING: &str = "The widget drops its fourth item.";
/// A line only the failed check's log holds.
const DIAGNOSTIC: &str = "assertion failed: the shelf holds 2 widgets, not 3";

/// The next check fails `failed`, of which main fails `on_main`.
fn check_fails(world: &World, failed: &[&str], on_main: &[&str]) {
    let output = local_failure(failed, on_main);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
}

/// The next check fails [`TEST`], with [`DIAGNOSTIC`] in its log.
fn check_fails_with_a_log(world: &World) {
    let output = local_failure(&[TEST], &[]);
    let log = format!("{DIAGNOSTIC}\n");
    (world.jobs).script_text(JobKind::Check, JobState::Failed, output, &log);
}

/// The fix is handed the log its brief names, for a runner on another host
/// to send (t-2292).
fn assert_names_its_log(fix: &JobSpec) {
    let log = fix.check_log.as_deref().expect("a check log");
    let text = std::fs::read_to_string(log).unwrap();
    assert!(text.contains(DIAGNOSTIC), "{text}");
    let line = check_log_line(log);
    assert!(fix.brief.contains(&line), "{}", fix.brief);
}

/// The next check passes.
fn check_passes(world: &World) {
    (world.jobs).script(JobKind::Check, JobState::Succeeded, JobOutput::None);
}

/// Run the ticket, with `started` called with each job's kind and which of
/// that kind it is, from 1, as it starts.
fn run_hooked(world: &World, ticket: TicketId, started: &dyn Fn(JobKind, usize)) -> Outcome {
    let started = |kind| {
        started(kind, jobs_of(world, kind).len());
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
    conductor.run(ticket).unwrap().outcome
}

fn park_of(outcome: Outcome) -> ParkReport {
    match outcome {
        Outcome::Park(report) => report,
        other => panic!("not parked: {other:?}"),
    }
}

/// `report` is the stop of check-only fixes, naming the failed test.
#[track_caller]
fn assert_check_fixes_stop(report: &ParkReport) {
    assert_eq!(
        (report.step, report.reason),
        (Step::Check, ParkReason::JobFailed)
    );
    assert_eq!(
        report.seen,
        "the local check still fails after 2 fixes in a row for it alone: `widgets::holds_three`"
    );
}

const MERGED: &str = "wait_ci.merged_main_before_rerun";

/// No repair job ran: the one build is the author's.
#[track_caller]
fn assert_no_repair(world: &World, ticket: TicketId) {
    assert_eq!(jobs_of(world, JobKind::Build).len(), 1);
    assert_eq!(times(world, ticket, "check.repaired"), 0);
}

#[test]
fn a_failed_check_and_the_findings_go_to_one_fix_counted_as_one_round() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    check_fails_with_a_log(&world);
    finds(&world, JobKind::Review, FINDING);
    finds(&world, JobKind::Behaviour, "The screen shows no count.");

    assert_eq!(world.run(ticket), done());

    assert_no_repair(&world, ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0].findings.len(), 2);
    let brief = &fixes[0].brief;
    assert!(
        brief.contains("Failed tests: `widgets::holds_three`."),
        "{brief}"
    );
    assert!(brief.contains(DIAGNOSTIC), "{brief}");
    assert_names_its_log(&fixes[0]);
    assert!(!brief.contains("There are no findings"), "{brief}");
    // It is round 1, and the only one.
    assert_eq!(times(&world, ticket, "fix.done"), 1);
    assert_eq!(times(&world, ticket, "check.fixed"), 0);
    let record = world.record(ticket);
    // Both reviews had ended when it started; the check ran again after it,
    // before the one push.
    let fixed = at(&record, "fix.done");
    let reviews = record[..fixed].iter().filter(|name| *name == "review.done");
    assert_eq!(reviews.count(), 2, "{record:?}");
    let after = &record[fixed..];
    assert!(at(after, "check.done") < at(after, "push.done"));
    assert!(!record[..fixed].contains(&"push.done".to_string()));
    assert_eq!(world.git.pushed(), [sha("c2")]);
}

#[test]
fn a_failed_check_alone_gets_a_fix_that_is_no_round() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    check_fails_with_a_log(&world);

    assert_eq!(world.run(ticket), done());

    assert_no_repair(&world, ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].findings.is_empty());
    let brief = &fixes[0].brief;
    assert!(
        brief.contains("Failed tests: `widgets::holds_three`."),
        "{brief}"
    );
    assert!(brief.contains(DIAGNOSTIC), "{brief}");
    assert_names_its_log(&fixes[0]);
    assert!(brief.contains("There are no findings"), "{brief}");
    assert_eq!(times(&world, ticket, "fix.done"), 0);
    let record = world.record(ticket);
    let after = &record[at(&record, "check.fixed")..];
    assert!(at(after, "check.done") < at(after, "push.done"));
    assert_eq!(world.git.pushed(), [sha("c2")]);
}

#[test]
fn a_check_only_fix_keeps_its_custom_node_name() {
    let pipeline = GROUPED
        .replace("rounds_node = \"fix\"", "rounds_node = \"mend\"")
        .replace("fail = \"fix\"", "fail = \"mend\"")
        .replace("[pipeline.grouped.fix]", "[pipeline.grouped.mend]");
    let world = world_of(&pipeline);
    let ticket = world.ticket(TicketKind::Task, &[]);
    check_fails_with_a_log(&world);

    assert_eq!(world.run(ticket), done());
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(times(&world, ticket, "check.fixed"), 1);
    assert_eq!(times(&world, ticket, "parked"), 0);
    let events = world.store.events(ticket).unwrap();
    let fixed = events
        .iter()
        .find(|event| event.name == "check.fixed")
        .unwrap();
    assert_eq!(fixed.payload["node"], "mend");
}

#[test]
fn a_failed_check_alone_gets_its_fix_after_max_round() {
    let last = "limit = { park = 1, per_unpark = 1, max_round = 1, reason = \"round_limit\" }";
    let limit = "limit = { alert = 4, park = 6, reason = \"round_limit\" }";
    assert!(GROUPED.contains(limit));
    let world = world_of(&GROUPED.replace(limit, last));
    let ticket = world.ticket(TicketKind::Task, &[]);
    check_passes(&world);
    fails_the_check(&world);
    finds(&world, JobKind::Review, FINDING);
    let report = park_of(world.run(ticket).outcome);
    assert_eq!(report.reason, ParkReason::RoundLimit);
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();

    assert_eq!(world.run(ticket), done());

    // Round 1 was the last the ticket may start; the check's fix came after.
    let record = world.record(ticket);
    assert!(at(&record, "fix.done") < at(&record, "check.fixed"));
    assert_eq!(times(&world, ticket, "fix.done"), 1);
    assert_eq!(times(&world, ticket, "check.fixed"), 1);
}

#[test]
fn a_check_still_failing_after_two_fixes_for_it_alone_parks_job_failed() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        fails_the_check(&world);
    }

    let report = park_of(world.run(ticket).outcome);

    assert_check_fixes_stop(&report);
    assert_eq!(count(&world, JobKind::Fix), 2);
    assert_eq!(times(&world, ticket, "check.fixed"), 2);
    assert_no_repair(&world, ticket);
    assert!(world.git.pushed().is_empty());
}

#[test]
fn an_unpark_starts_the_count_of_check_only_fixes_again() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..6 {
        fails_the_check(&world);
    }
    assert_check_fixes_stop(&park_of(world.run(ticket).outcome));

    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
    let report = park_of(world.run(ticket).outcome);

    assert_check_fixes_stop(&report);
    assert_eq!(times(&world, ticket, "check.fixed"), 4);
    // It ran the check again before any fix.
    assert_eq!(count(&world, JobKind::Check), 6);
}

#[test]
fn a_ruled_unpark_starts_the_fix_with_the_ruling() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        fails_the_check(&world);
    }
    assert_check_fixes_stop(&park_of(world.run(ticket).outcome));
    let words = "Hold three widgets, not four.";
    let ruled = yard::store::Ruled {
        kind: yard::store::DecisionKind::Role,
        ruling: words,
        doc: None,
        body: None,
        not_a_gap: false,
        proof: None,
    };
    (world.store)
        .unpark_with_ruling_rechecking(ticket, "flywheel", ruled, false, || Ok(()))
        .unwrap();

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Check), 4);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 3);
    assert!(fixes[2].brief.contains(words), "{}", fixes[2].brief);
    assert!(fixes[2].brief.contains(TEST), "{}", fixes[2].brief);
    assert_no_repair(&world, ticket);
}

#[test]
fn a_plain_unpark_after_a_fix_that_changed_nothing_checks_then_fixes() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        fails_the_check(&world);
    }
    park_of(fix_that_changes_nothing(&world, ticket));
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Check), 4);
    assert_eq!(count(&world, JobKind::Fix), 2);
}

#[test]
fn a_fix_that_is_a_round_starts_the_count_of_check_only_fixes_again() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..6 {
        fails_the_check(&world);
    }
    let outcome = run_hooked(&world, ticket, &|kind, nth| {
        if kind == JobKind::Check && nth == 3 {
            let new = JobOutput::Verify {
                quotes: Vec::new(),
                reading: None,
                open: Vec::new(),
                blocks_main: Vec::new(),
                new: vec!["src/widget.rs:12: the fix leaks the handle".to_string()],
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
                failed: Vec::new(),
            };
            (world.jobs).script(JobKind::Verify, JobState::Succeeded, new);
        }
    });

    assert_check_fixes_stop(&park_of(outcome));
    let record = world.record(ticket);
    let fixes: Vec<&str> = record
        .iter()
        .map(String::as_str)
        .filter(|name| ["check.fixed", "fix.done"].contains(name))
        .collect();
    assert_eq!(
        fixes,
        [
            "check.fixed",
            "check.fixed",
            "fix.done",
            "check.fixed",
            "check.fixed"
        ]
    );
}

#[test]
fn a_passed_check_starts_the_count_of_check_only_fixes_again() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    fails_the_check(&world);
    fails_the_check(&world);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(drive(&world, ticket), pending);
    assert_eq!(times(&world, ticket, "check.fixed"), 2);
    // Main moves and CI fails: main is merged in and checked.
    let failed = FakeCodeHost::snapshot(&sha("c3"), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    for _ in 0..3 {
        fails_the_check(&world);
    }

    let report = park_of(drive(&world, ticket));

    assert_check_fixes_stop(&report);
    assert_eq!(times(&world, ticket, "check.fixed"), 4);
}

#[test]
fn a_merge_of_main_does_not_start_the_count_again() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..4 {
        fails_the_check(&world);
    }
    // Main moves while the second check runs, after the first fix.
    let outcome = run_hooked(&world, ticket, &|kind, nth| {
        if kind == JobKind::Check && nth == 2 {
            world.git.set_merge_main(MergeMain::Merged(sha("m1")));
        }
    });

    assert_check_fixes_stop(&park_of(outcome));
    assert_eq!(times(&world, ticket, MERGED), 1);
    assert_eq!(times(&world, ticket, "check.fixed"), 2);
}

/// Run the ticket, its fixes leaving the worktree as it was.
fn fix_that_changes_nothing(world: &World, ticket: TicketId) -> Outcome {
    run_hooked(world, ticket, &|kind, _| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
        }
    })
}

#[test]
fn a_fix_that_changes_nothing_gets_one_more_check_then_parks_job_failed() {
    for with_finding in [false, true] {
        let world = grouped_world();
        let ticket = world.ticket(TicketKind::Task, &[]);
        fails_the_check(&world);
        fails_the_check(&world);
        if with_finding {
            finds(&world, JobKind::Review, FINDING);
        }

        let report = park_of(fix_that_changes_nothing(&world, ticket));

        assert_eq!(
            (report.step, report.reason),
            (Step::Check, ParkReason::JobFailed)
        );
        assert!(report.seen.contains("changed nothing"), "{}", report.seen);
        assert_eq!(count(&world, JobKind::Check), 2);
        assert_eq!(count(&world, JobKind::Fix), 1);
    }
}

#[test]
fn a_check_that_passes_after_a_fix_that_changed_nothing_goes_on() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    fails_the_check(&world);

    assert_eq!(fix_that_changes_nothing(&world, ticket), Outcome::Done);

    assert_eq!(count(&world, JobKind::Check), 2);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

#[test]
fn a_failure_main_has_too_is_named_in_the_fix_as_mains() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    check_fails(&world, &[TEST, "widgets::on_main"], &["widgets::on_main"]);
    finds(&world, JobKind::Review, FINDING);

    assert_eq!(world.run(ticket), done());

    let brief = &jobs_of(&world, JobKind::Fix)[0].brief;
    assert!(
        brief.contains("Failed tests: `widgets::holds_three`."),
        "{brief}"
    );
    assert!(
        brief.contains("not this ticket's to repair: `widgets::on_main`."),
        "{brief}"
    );
}

/// Main fails all the check does, with CI on main green: with no finding the
/// host ticket and the check recorded as done stay as they are outside a
/// group, and no fix runs.
#[test]
fn a_failure_main_has_all_of_gets_no_fix_and_goes_on() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    check_fails(&world, &["widgets::on_main"], &["widgets::on_main"]);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Fix), 0);
    let tickets = world.store.list_tickets().unwrap();
    let host = tickets.iter().filter(|t| t.title.starts_with("Host fails"));
    assert_eq!(host.count(), 1);
    assert_eq!(times(&world, ticket, "check.done"), 1);
}

#[test]
fn a_branch_behind_main_with_findings_open_gets_its_fix_and_no_merge() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    fails_the_check(&world);
    finds(&world, JobKind::Review, FINDING);

    world.run(ticket);

    let record = world.record(ticket);
    let failed = at(&record, "check.failed");
    let fixed = at(&record, "fix.done");
    assert!(
        !record[failed..fixed].contains(&MERGED.to_string()),
        "{record:?}"
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains(TEST));
    // The check compares with main although the branch lacks its head.
    assert!(
        jobs_of(&world, JobKind::Check)
            .iter()
            .all(|job| job.compare_base)
    );
}

#[test]
fn a_branch_behind_main_with_no_finding_merges_main_once_and_keeps_its_reviews() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    fails_the_check(&world);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(times(&world, ticket, MERGED), 1);
    // Main was merged only once both reviews had ended.
    let reviews = record[..at(&record, MERGED)].iter();
    assert_eq!(reviews.filter(|name| *name == "review.done").count(), 2);
    assert_eq!(count(&world, JobKind::Check), 2);
    assert_eq!(count(&world, JobKind::Review), 1);
    assert_eq!(count(&world, JobKind::Fix), 0);
}

#[test]
fn a_red_main_is_waited_for_only_with_no_finding_open() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        check_fails(&world, &["widgets::on_main"], &["widgets::on_main"]);
    }
    finds(&world, JobKind::Review, FINDING);
    world.code_host.set_main_red("m-red", &["ci"]);

    let outcome = drive(&world, ticket);

    assert!(
        matches!(&outcome, Outcome::Wait { on: Wait::MainRed(on), .. } if on == "ci"),
        "{outcome:?}"
    );
    // The fix ran before any wait, with the finding and not main's failure.
    let record = world.record(ticket);
    assert!(at(&record, "fix.done") < at(&record, "check.main_red"));
    assert_eq!(times(&world, ticket, "check.main_red"), 1);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0].findings.len(), 1);
    assert!(!fixes[0].brief.contains("widgets::on_main"));
    assert!(!fixes[0].brief.contains("The local check failed"));

    // Main is green with its fix: merged in, checked and pushed.
    world.code_host.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(count(&world, JobKind::Fix), 1);
}

#[test]
fn a_format_failure_on_a_branch_behind_main_goes_to_a_check_only_fix_with_no_merge() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let log = "local-check: fmt: cargo fmt --check\n\
        Diff in /lane/yard/src/widgets.rs:12:\n     }\n-\n\
        local-check: fmt failed 2s\n";
    let output = local_failure(&[], &[]);
    (world.jobs).script_text(JobKind::Check, JobState::Failed, output, log);

    world.run(ticket);

    let record = world.record(ticket);
    let before = &record[..at(&record, "check.fixed")];
    assert!(!before.contains(&MERGED.to_string()), "{record:?}");
    assert_eq!(count(&world, JobKind::Fix), 1);
    assert_no_repair(&world, ticket);
}

#[test]
fn a_shared_scan_does_not_exempt_grouped_formatting() {
    for red in [false, true] {
        let world = grouped_world();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.set_base(BaseCi::Green);
        if red {
            world.code_host.set_main_red("m-red", &["ci"]);
        }
        let log = "local-check: fmt: cargo fmt --check\nDiff in /lane/yard/src/widgets.rs:12:\n-\nlocal-check: fmt failed 2s\n";
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["scan:hermetic"], &["scan:hermetic"]),
            log,
        );
        let outcome = world.run(ticket);
        assert_eq!(outcome, done());
        assert_eq!(times(&world, ticket, "check.fixed"), 1);
        assert_eq!(count(&world, JobKind::Fix), 1);
    }
}

/// The PR conflicts with main, and a merge repair resolves it.
#[test]
fn a_repaired_merge_that_fails_the_check_gets_check_only_fixes_then_job_failed() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let conflicting = PrSnapshot {
        mergeable: Mergeable::Conflicting,
        ..FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.code_host.set_pr(PrNumber(1), conflicting).unwrap();
    conflict_in_widget(&world);
    for _ in 0..3 {
        fails_the_check(&world);
    }

    let report = park_of(drive(&world, ticket));

    assert_check_fixes_stop(&report);
    assert_eq!(times(&world, ticket, "merge.repaired"), 1);
    assert_eq!(times(&world, ticket, "check.fixed"), 2);
    assert_no_repair(&world, ticket);
}

#[test]
fn a_hand_commit_that_fails_the_check_gets_a_check_only_fix() {
    let world = grouped_world();
    check_passes(&world);
    fails_the_check(&world);
    let ticket = ci_failed_after_main_moved(&world);
    world.git.set_merge_main(MergeMain::UpToDate);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.commit(&worktree, "by hand").unwrap();

    let outcome = drive(&world, ticket);

    assert!(!matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let record = world.record(ticket);
    assert!(at(&record, "worktree.moved") < at(&record, "check.fixed"));
    assert_eq!(times(&world, ticket, "check.fixed"), 1);
    assert_no_repair(&world, ticket);
}
