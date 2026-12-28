use super::*;

#[test]
fn a_failed_check_that_is_not_an_actions_job_merges_main_that_moved_before_parking() {
    let world = World::new().parking_ci();
    let ticket = ci_failed_after_main_moved(&world);
    let mut failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    failed.checks[0].run = None;
    world.code_host.set_pr(PrNumber(1), failed).unwrap();

    let report = world.run(ticket);

    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);

    // With main in the branch, a failure on the merge parks. It is another
    // check than the one that failed before the merge: a repeat of that one
    // would go to the fix as a repeat (t-1104).
    let mut failed = FakeCodeHost::snapshot(&sha("m1"), CheckState::Failed);
    failed.checks[0].run = None;
    failed.checks[0].name = "lint".to_string();
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(
        report.seen,
        "failed checks that are not GitHub Actions jobs and cannot be rerun: lint"
    );
    assert!(world.code_host.reruns().is_empty());
}

#[test]
fn a_failure_after_a_rerun_merges_main_that_moved_meanwhile_instead_of_parking() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Failed);
    let snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let report = world.run(ticket);

    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert_eq!(world.code_host.reruns(), [sha("c1")]);
}

/// A conflict merging main in `src/widget.rs` against main commit `main<n>`.
pub(super) fn conflict_against(world: &World, n: u32) {
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha(&format!("main{n}")),
        paths: vec!["src/widget.rs".to_string()],
    });
}

/// How many times `name` is in the ticket's record.
pub(super) fn times(world: &World, ticket: TicketId, name: &str) -> usize {
    world
        .record(ticket)
        .iter()
        .filter(|seen| *seen == name)
        .count()
}

/// CI ran, so GitHub saw no conflict; main moved again and conflicts. The
/// merge is left in progress for the merge repair, as at the CI wait, each
/// time it conflicts before a rerun.
#[test]
fn a_conflict_merging_main_after_a_ci_failure_is_repaired_every_time() {
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    for n in 1..=3 {
        conflict_against(&world, n);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert_eq!(times(&world, ticket, "merge.repaired"), n as usize);
        assert!(!world.git.merging());
        // CI fails on the repaired merge, and main moves on again.
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        assert_eq!(world.git.pushed().last(), Some(&head));
        // Each head fails a different check: the same one again after a
        // repaired merge is a repeat, which goes to the fix (t-1104).
        let mut failed = FakeCodeHost::snapshot(&head, CheckState::Failed);
        failed.checks[0].name = format!("ci-{n}");
        world.code_host.set_pr(PrNumber(1), failed).unwrap();
    }
    assert_eq!(times(&world, ticket, "merge.repair_started"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 3);
    assert!(world.code_host.reruns().is_empty());
    // The third repair is reported to a role: the news first, the title last
    // and whole (console-api.md, "First line").
    let reports: Vec<_> = world
        .store
        .posts_after(0)
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == PostKind::Post && post.ticket == Some(ticket))
        .collect();
    let [report] = &reports[..] else {
        panic!("one report: {reports:?}");
    };
    let title = world.store.ticket(ticket).unwrap().title;
    assert_eq!(
        report.body.lines().next(),
        Some(format!("{ticket} has had 3 conflicts with main repaired").as_str())
    );
    assert!(
        report.body.ends_with(&format!("\n\nTicket: {title}")),
        "{}",
        report.body
    );
}

#[test]
fn a_commit_by_hand_while_ci_is_failed_is_moved_not_taken_for_the_merge_and_gets_no_repair() {
    let world = World::new();
    let output = local_failure(&[], &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let ticket = ci_failed_after_main_moved(&world);
    // Main is in the branch already; someone commits in the worktree.
    world.git.set_merge_main(MergeMain::UpToDate);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.commit(&worktree, "by hand").unwrap();

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert!(record.contains(&"worktree.moved".to_string()), "{record:?}");
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    // The failure is recorded for a ruling to repair (t-711), and the ticket
    // parks on it with no repair job.
    assert!(
        record.ends_with(&["check.failed".to_string(), "parked".to_string()]),
        "{record:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(world.code_host.reruns().is_empty());
}

#[test]
fn a_merge_of_main_a_pass_died_before_recording_is_recorded_before_green_ci_is_trusted() {
    let world = World::publish_first();
    let ticket = ci_failed_after_main_moved(&world);
    // The pass merged main and died before recording it; the failed check
    // then turned green on the old head.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.merge_main(&worktree).unwrap();
    let green = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();

    world.run(ticket);

    let record = world.record(ticket);
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun")
        .expect("the merge is recorded");
    assert!(!record[..merged].contains(&"wait_ci.done".to_string()));
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(!record.contains(&"review.done".to_string()));
}

#[test]
fn a_check_failed_on_a_merge_before_a_rerun_sends_the_fix_the_findings_it_was_sent() {
    let world = World::publish_first();
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The fix is merged with main at the merge step, after the verify
    // closed its finding; CI then fails on that merge while main has moved on.
    let (ticket, _) = conflicting_at_merge(&world, MergeMain::Merged(sha("m1")));
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let failed = FakeCodeHost::snapshot(&sha("m1"), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    let output = local_failure(&[], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    world.run(ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2, "{:?}", world.record(ticket));
    assert!(fixes[1].repair.is_some());
    // The same finding, though the verify has closed it since.
    assert_eq!(fixes[1].findings.len(), 1);
    assert_eq!(fixes[1].findings[0].id, fixes[0].findings[0].id);
    assert_eq!(fixes[1].findings[0].body, finding);
}

#[test]
fn a_test_that_passes_on_rerun_is_recorded_and_its_second_sighting_files_one_flake_ticket() {
    let world = World::new();
    let flaky = "widgets::holds_three";
    let flake_tickets = || {
        let tickets = world.store.list_tickets().unwrap();
        let flakes = tickets
            .into_iter()
            .filter(|t| t.title.starts_with("Flaky test"));
        flakes.collect::<Vec<_>>()
    };
    // Three tickets each see the test fail, then pass on a rerun.
    for (n, commit) in [(1, "c1"), (2, "c2"), (3, "c3")] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.set_failed_tests(&sha(commit), &[flaky]);
        rerun_then(&world, ticket, n, commit, CheckState::Passed);
        assert_eq!(world.run(ticket), done());
        let record = world.record(ticket);
        let at = record
            .iter()
            .position(|name| name == "wait_ci.rerun")
            .unwrap();
        let expected: &[&str] = match n {
            1 => &["wait_ci.rerun", "flake.seen", "wait_ci.done"],
            2 => &["wait_ci.rerun", "flake.filed", "flake.seen", "wait_ci.done"],
            _ => &["wait_ci.rerun", "flake.seen", "wait_ci.done"],
        };
        assert_eq!(record[at..at + expected.len()], *expected, "ticket {n}");
        assert_eq!(flake_tickets().len(), usize::from(n > 1));
    }
    let filed = &flake_tickets()[0];
    assert_eq!(filed.title, format!("Flaky test: {flaky}"));
    assert_eq!(filed.kind, TicketKind::Bug);
    assert_eq!(filed.state, TicketState::Open);
}

/// A rerun's tests are sighted on the commit it ran on, and only there: CI
/// green first time on a later fix commit sights nothing.
#[test]
fn ci_green_on_a_fix_after_a_rerun_sights_no_flake() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .code_host
        .set_failed_tests(&sha("c1"), &["widgets::holds_three"]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);
    // The rerun passes, the review finds something, the fix pushes c2.
    world.run(ticket);
    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().any(|e| e.name == "fix.done"));
    let seen: Vec<_> = events
        .iter()
        .filter(|e| e.name == "flake.seen")
        .map(|e| e.payload["commit"].clone())
        .collect();
    assert_eq!(seen, ["c1"]);
}

/// GitHub accepted the rerun and the pass died before `wait_ci.rerun`. The
/// next read is green on attempt 2: the rerun is recorded then, and the test
/// it named is sighted.
#[test]
fn a_rerun_whose_event_was_lost_still_records_the_flake_sighting() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let flaky = "widgets::holds_three";
    world.code_host.set_failed_tests(&sha("c1"), &[flaky]);
    world.code_host.open_with(CheckState::Failed);
    world.code_host.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert!(!world.record(ticket).contains(&"wait_ci.rerun".to_string()));
    assert_eq!(world.code_host.reruns(), [sha("c1")]);

    let green = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "wait_ci.rerun")
        .unwrap();
    assert_eq!(
        record[at..at + 3],
        ["wait_ci.rerun", "flake.seen", "wait_ci.done"]
    );
    assert_eq!(world.code_host.reruns(), [sha("c1")]);
}

/// Green checks never start CI work. A failed run on the commit that nobody
/// reran (an older run a later one superseded, or one that failed after the
/// PR was read) is not a lost rerun: recovering one only reads.
#[test]
fn green_checks_beside_a_failed_run_nobody_reran_rerun_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.add_failed_run(&sha("c1"), 7, true);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.rerun".to_string()), "{record:?}");
    assert!(record.contains(&"wait_ci.done".to_string()));
    assert!(world.code_host.reruns().is_empty());
}

/// The pass died after GitHub accepted the rerun. Another run on the commit
/// is on its first attempt with a failed job and has not completed, which
/// would make `rerun_failed` answer "not yet". Recovery reads only, so the
/// rerun is still recorded and its sighting kept.
#[test]
fn a_lost_rerun_is_recorded_though_another_run_is_still_failing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let flaky = "widgets::holds_three";
    world.code_host.set_failed_tests(&sha("c1"), &[flaky]);
    world.code_host.open_with(CheckState::Failed);
    world.code_host.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    world.code_host.add_failed_run(&sha("c1"), 9, false);
    let green = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    world.code_host.set_pr(PrNumber(1), green).unwrap();

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "wait_ci.rerun")
        .unwrap();
    assert_eq!(
        record[at..at + 3],
        ["wait_ci.rerun", "flake.seen", "wait_ci.done"]
    );
}

/// GitHub merged and the pass died before `merge.done`. The next pass finds
/// the PR merged and records the merge before the rest of after-merge.
#[test]
fn a_merge_whose_event_was_lost_is_recorded_and_counts_in_the_spend_median() {
    let world = World::new();
    let ticket = world.published(false);
    world.code_host.die_after_next_merge();
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert!(world.store.merged_spends(REPO).unwrap().is_empty());

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let merges = record.iter().filter(|name| *name == "merge.done").count();
    assert_eq!(merges, 1);
    assert_eq!(world.store.merged_spends(REPO).unwrap().len(), 1);
    let (_, note) = &world.code_host.comments()[0];
    assert!(note.contains("merged as merge-c1"), "{note}");
}

#[test]
fn a_rerun_that_passes_with_no_test_named_records_ci_green_and_nothing_else() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);
    assert_eq!(world.run(ticket), done());
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name.starts_with("flake."))
    );
}

pub(super) fn local_failure(failed: &[&str], failed_on_base: &[&str]) -> JobOutput {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    JobOutput::Check {
        failed: names(failed),
        failed_on_base: names(failed_on_base),
        exit: "exit 101".to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    }
}

#[test]
fn a_local_failure_the_base_shares_while_base_ci_is_green_files_one_host_ticket_and_goes_on() {
    let world = World::new();
    let host_tickets = || {
        let tickets = world.store.list_tickets().unwrap();
        tickets
            .iter()
            .filter(|t| t.title.starts_with("Host fails"))
            .count()
    };
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
        assert_eq!(world.run(ticket), done());
        assert_eq!(host_tickets(), 1);
    }
    let first = world.record(TicketId(1));
    assert_eq!(first[2..5], ["build.done", "host.filed", "check.done"]);
    assert!(
        !world
            .record(TicketId(3))
            .contains(&"host.filed".to_string())
    );
}

/// The build brief yard gave `ticket`'s first build.
fn build_brief(world: &World, ticket: TicketId) -> String {
    let builds = jobs_of(world, JobKind::Build);
    let first = builds.iter().find(|spec| spec.ticket == ticket);
    first.expect("a build").brief.clone()
}

/// A lane's brief names main's known failing tests, each with its ticket
/// (order.md section 4): a run failing only on a listed test goes on with no
/// park and no new ticket; one failing on a test not listed is its own, and
/// goes to the check's repair.
#[test]
fn a_brief_names_mains_known_failing_tests_and_a_run_failing_only_on_them_goes_on() {
    let world = World::new();
    let first = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(first), done());
    assert!(!build_brief(&world, first).contains("Main's known failing tests"));
    let host = TicketId(2);
    assert_eq!(
        world.store.ticket(host).unwrap().title,
        "Host fails test: widgets::tmpdir"
    );

    // Fails only on the listed test: it goes on.
    let listed = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(listed), done());
    let brief = build_brief(&world, listed);
    assert!(brief.contains("## Main's known failing tests"), "{brief}");
    assert!(brief.contains("- `widgets::tmpdir`: t-2\n"), "{brief}");
    // The brief tells the job to end done, not blocked, and to report them.
    for phrase in [
        "fails only on tests named here, by exact name",
        "do not end blocked for them",
        "end `done`, with a line in `check` naming them as main's known failures",
        "A failure of any test not named here is yours.",
    ] {
        assert!(brief.contains(phrase), "{phrase}: {brief}");
    }
    let record = world.record(listed);
    // The failed check is recorded, just before the merge it made needed.
    let failed = record.iter().position(|name| name == "check.failed");
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
    assert!(record.contains(&"check.done".to_string()), "{record:?}");
    let tickets = world.store.list_tickets().unwrap();
    assert_eq!(
        tickets
            .iter()
            .filter(|t| t.title.starts_with("Host"))
            .count(),
        1
    );

    // Fails on a test not listed, which main passes: it is the lane's own.
    let unlisted = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::mine"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world.run(unlisted);
    let brief = build_brief(&world, unlisted);
    assert!(!brief.contains("widgets::mine"), "{brief}");
    assert!(
        brief.contains("A failure of any test not named here is yours."),
        "{brief}"
    );
    let record = world.record(unlisted);
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
}

/// While main is red, the tests its head's failed CI logs name are listed
/// with the ticket marked as its fix, or none yet; a test main's latest run
/// passes, or whose host ticket closed, is not listed.
#[test]
fn mains_known_failing_tests_come_from_its_red_ci_and_leave_when_it_passes_them() {
    let log = "2026-12-01T10:00:01.1234567Z test widgets::red ... FAILED\n";
    // Red, with a fix marked.
    let world = World::new();
    let fix = world.ticket(TicketKind::Bug, &[]);
    world
        .store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    world.code_host.set_main_red("m-red", &["ci"]);
    world.code_host.add_failed_log(&sha("m-red"), "ci", log);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let brief = build_brief(&world, ticket);
    assert!(
        brief.contains(&format!("- `widgets::red`: {fix}\n")),
        "{brief}"
    );

    // Red, with no fix marked.
    let world = World::new();
    world.code_host.set_main_red("m-red", &["ci"]);
    world.code_host.add_failed_log(&sha("m-red"), "ci", log);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let brief = build_brief(&world, ticket);
    assert!(
        brief.contains("- `widgets::red`: no fix ticket yet\n"),
        "{brief}"
    );

    // Main's latest run passed it: green, the old log is not read.
    let world = World::new();
    world.code_host.add_failed_log(&sha("m-red"), "ci", log);
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    assert!(!build_brief(&world, ticket).contains("widgets::red"));

    // A host ticket closed: its test leaves the list.
    let world = World::new();
    let first = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(first), done());
    world.store.close_ticket(TicketId(2)).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    let brief = build_brief(&world, ticket);
    assert!(!brief.contains("Main's known failing tests"), "{brief}");
}

#[test]
fn a_local_failure_the_base_shares_while_base_ci_is_red_parks_with_no_repair() {
    let world = World::new();
    world.code_host.set_base(BaseCi::Red);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"check.failed".to_string()));
}

/// A local check whose first run failed `failed` and `flaky`, and whose
/// rerun passed `flaky`: succeeded when nothing failed again.
pub(super) fn rerun_check(failed: &[&str], flaky: &[&str]) -> (JobState, JobOutput) {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    let state = match failed.is_empty() {
        true => JobState::Succeeded,
        false => JobState::Failed,
    };
    let output = JobOutput::Check {
        failed: names(failed),
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        flaky: names(flaky),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    };
    (state, output)
}

/// The `flake.seen` payloads on `ticket`'s record.
pub(super) fn sightings(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    let seen = events.into_iter().filter(|e| e.name == "flake.seen");
    seen.map(|e| e.payload).collect()
}

#[test]
fn a_local_test_that_passes_its_rerun_passes_the_check_and_its_second_sighting_files() {
    let world = World::new();
    let flaky = "widgets::holds_three";
    for n in [1, 2] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (state, output) = rerun_check(&[], &[flaky]);
        world.jobs.script(JobKind::Check, state, output);
        assert_eq!(world.run(ticket), done());
        let record = world.record(ticket);
        let at = record.iter().position(|name| name == "build.done").unwrap();
        let expected: &[&str] = match n {
            1 => &["build.done", "flake.seen", "check.done"],
            _ => &["build.done", "flake.filed", "flake.seen", "check.done"],
        };
        assert_eq!(record[at..at + expected.len()], *expected, "ticket {n}");
        let seen = &sightings(&world, ticket)[0];
        assert_eq!(seen["test"], flaky);
        assert_eq!(seen["host"], "test-host");
        assert_eq!(seen["source"], "local");
        assert!(!record.contains(&"check.failed".to_string()));
    }
    let tickets = world.store.list_tickets().unwrap();
    let filed: Vec<_> = tickets
        .iter()
        .filter(|t| t.title == format!("Flaky test: {flaky}"))
        .collect();
    assert_eq!(filed.len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

#[test]
fn a_whole_check_that_passes_its_rerun_is_sighted_as_the_repos_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[], &[]);
    world.jobs.script(JobKind::Check, state, output);

    assert_eq!(world.run(ticket), done());

    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["test"], format!("check:{REPO}"));
    assert_eq!(seen[0]["source"], "local");
}

#[test]
fn a_known_flake_that_fails_its_rerun_goes_to_repair_naming_its_ticket() {
    let world = World::new();
    let known = "widgets::holds_three";
    let earlier = world.ticket(TicketKind::Task, &[]);
    let payload = serde_json::json!({"test": known, "commit": "c0"});
    world
        .store
        .append_event(earlier, "flake.seen", &payload)
        .unwrap();
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: format!("Flaky test: {known}"),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[known], &["widgets::other"]);
    world.jobs.script(JobKind::Check, state, output);

    world.run(ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds.iter().find(|job| job.repair.is_some()).unwrap();
    assert_eq!(repair.repair.as_ref().unwrap().tests, [known]);
    let note = format!("`{known}` has an open flake ticket, {flake}, seen flaky 1 times");
    assert!(repair.brief.contains(&note), "{}", repair.brief);
    // The test that passed its rerun is sighted all the same.
    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["test"], "widgets::other");
}

/// A check that failed naming `widgets::a`, which ended as `exit`.
pub(super) fn check_ended(exit: &str) -> JobOutput {
    JobOutput::Check {
        failed: vec!["widgets::a".to_string()],
        failed_on_base: Vec::new(),
        exit: exit.to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    }
}

/// A check killed at check_timeout_secs: `failed` and `running` as its log
/// names them, `failed_on_base` as its base run does.
pub(super) fn timed_out(
    failed: &[&str],
    running: &[&str],
    failed_on_base: &[&str],
    base_timed_out: bool,
) -> JobOutput {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    JobOutput::Check {
        failed: names(failed),
        failed_on_base: names(failed_on_base),
        exit: "timeout".to_string(),
        running: names(running),
        base_timed_out,
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    }
}

/// A timed-out check on a branch lacking main's head merges main and runs
/// again, once, as any failed check does (D-241-1).
#[test]
fn a_timed_out_check_on_a_stale_branch_merges_main_and_runs_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let output = timed_out(&["worker::a"], &["worker::b"], &[], false);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    // The failed check is recorded, just before the merge it made needed.
    let failed = record.iter().position(|name| name == "check.failed");
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
    assert_eq!(
        from_ci_merge(&record, 2),
        ["wait_ci.merged_main_before_rerun", "check.done"]
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// A timed-out check on a branch holding main's head whose suspects pass on
/// main goes to the check repair, told the failed tests and the ones still
/// running at the kill.
#[test]
fn a_timed_out_check_the_base_passes_sends_the_build_back_with_both_lists() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = timed_out(&["worker::a"], &["worker::b"], &[], false);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds[1].repair.as_ref().unwrap();
    assert_eq!(repair.tests, ["worker::a"]);
    assert_eq!(
        repair.running.as_deref(),
        Some(&["worker::b".to_string()][..])
    );
}

/// A timeout that names no test has nothing to rerun on main: it goes
/// straight to the check repair, as any failure naming no test does.
#[test]
fn a_timed_out_check_naming_no_test_goes_straight_to_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        timed_out(&[], &[], &[], false),
    );

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds[1].repair.as_ref().unwrap();
    assert!(repair.tests.is_empty());
    assert_eq!(repair.running, Some(Vec::new()));
}

/// A timeout on main too is a base failure: a base run killed at its own
/// timeout fails the tests it names, one host ticket each; one naming no
/// test files one ticket for the check timing out on main. No park.
#[test]
fn a_timed_out_check_that_times_out_on_main_too_is_a_base_failure() {
    let cases = [
        (
            timed_out(&[], &["worker::b"], &["worker::b"], true),
            "Host fails test: worker::b",
        ),
        (
            timed_out(&[], &["worker::b"], &[], true),
            "Host times out the local check on the base",
        ),
        // The base run names only some of the suspects, or another test:
        // its own named test is the host's, and the lane is not repaired.
        (
            timed_out(&["worker::a"], &["worker::b"], &["worker::a"], true),
            "Host fails test: worker::a",
        ),
        (
            timed_out(&["worker::a"], &[], &["worker::c"], true),
            "Host fails test: worker::c",
        ),
    ];
    for (output, title) in cases {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);

        assert_eq!(world.run(ticket), done());

        let record = world.record(ticket);
        // The failed check is recorded, just before the merge it made needed.
        let failed = record.iter().position(|name| name == "check.failed");
        let merged = record
            .iter()
            .position(|name| name == "wait_ci.merged_main_before_rerun");
        assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
        assert!(record.contains(&"host.filed".to_string()), "{record:?}");
        let tickets = world.store.list_tickets().unwrap();
        let filed: Vec<_> = tickets
            .iter()
            .filter(|t| t.title.starts_with("Host"))
            .collect();
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].title, title);
        assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    }
}

/// A check that times out again after its repair parks, and `seen` says it
/// timed out at how many seconds and which tests still ran.
#[test]
fn a_check_that_times_out_again_after_its_repair_parks_naming_the_hang() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = timed_out(&[], &["worker::b"], &[], false);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(
        report.seen,
        "the local check timed out again at 1800 s (check_timeout_secs) \
         after the repair; still running: `worker::b`"
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// The check run again after a repair that changed nothing and killed at its
/// timeout parks naming the hang, as well as that the repair changed nothing.
#[test]
fn a_repair_that_changes_nothing_then_a_timeout_parks_naming_the_hang() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::a"], &[]),
    );
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        timed_out(&[], &["worker::b"], &[], false),
    );
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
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

    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(
        report.seen,
        "the build job sent back to repair the failed local check changed nothing, \
         and the local check timed out again at 1800 s (check_timeout_secs) \
         after the repair; still running: `worker::b`"
    );
}

#[test]
fn a_check_that_never_ran_or_was_stopped_parks_naming_its_exit_and_starts_no_repair() {
    for exit in ["exit 127", "exit 126", "stopped", "cleanup"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended(exit));
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park on {exit}");
        };
        assert_eq!(report.reason, ParkReason::JobFailed);
        assert!(report.seen.ends_with(exit), "{}", report.seen);
        assert_eq!(jobs_of(&world, JobKind::Build).len(), 1, "{exit}");
        assert!(!world.record(ticket).contains(&"check.failed".to_string()));
    }
}

#[test]
fn a_failed_check_with_no_exit_recorded_parks_and_starts_no_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended(""));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("no exit recorded"), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"check.failed".to_string()));
}

#[test]
fn a_lost_check_runs_again_on_the_same_head_and_is_not_a_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("lost"));
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(record[2..5], ["build.done", "check.lost", "check.done"]);
    assert!(!record.contains(&"check.failed".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_check_lost_a_third_time_on_one_head_parks_and_an_unpark_allows_two_more() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended("lost"));
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(report.seen.contains("lost 3 times"), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
    // Each of the three is on the record, the one that parks too.
    let record = world.record(ticket);
    assert_eq!(record.iter().filter(|n| *n == "check.lost").count(), 3);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);

    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
        .unwrap();
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("lost"));
    assert_eq!(world.run(ticket), done());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 5);
}

/// A failed check whose runner lost its lane token in a restart had no
/// base run.
fn token_lost() -> JobOutput {
    let mut output = check_ended("exit 101");
    if let JobOutput::Check { token_lost, .. } = &mut output {
        *token_lost = true;
    }
    output
}

/// t-497, D-497-1: a check that lost its lane token in a restart runs again
/// as a new job with a fresh token, starting no repair; it is not a host
/// loss.
#[test]
fn a_check_that_lost_its_lane_token_runs_again_as_a_new_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, token_lost());
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(record[2..5], ["build.done", "check.lost", "check.done"]);
    assert!(!record.contains(&"check.failed".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// t-497, D-497-1: a receipt another ticket wrote for the tree while the
/// check ran does not answer the rerun of a check that lost its lane token:
/// the fresh job runs, so its base run can judge the failure.
#[test]
fn a_receipt_written_while_a_check_lost_its_token_does_not_answer_its_rerun() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, token_lost());
    let written = std::cell::Cell::new(false);
    let at_start = |kind| {
        if kind == JobKind::Check && !written.replace(true) {
            let _ = earlier_receipt(&world, "test-host");
        }
    };
    assert_eq!(drive_receipts(&world, ticket, &at_start), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    let checked = checks_done(&world, ticket);
    assert!(checked[0].get("receipt").is_none(), "{}", checked[0]);
}

/// t-497, D-497-1: a check that loses its lane token a second time in a row
/// on one head parks `job_failed` saying so, once, with no repair.
#[test]
fn a_check_that_lost_its_lane_token_twice_parks_job_failed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, token_lost());
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("lane token"), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let record = world.record(ticket);
    assert_eq!(record.iter().filter(|n| *n == "check.lost").count(), 1);
    assert!(!record.contains(&"check.failed".to_string()));
}

#[test]
fn a_check_that_exited_75_or_a_signal_killed_is_lost_and_runs_again_with_no_repair() {
    for exit in ["exit 75", "signal"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended(exit));
        assert_eq!(world.run(ticket), done(), "{exit}");
        let record = world.record(ticket);
        assert_eq!(record[2..5], ["build.done", "check.lost", "check.done"]);
        assert!(!record.contains(&"check.failed".to_string()), "{exit}");
        assert_eq!(jobs_of(&world, JobKind::Check).len(), 2, "{exit}");
        assert_eq!(jobs_of(&world, JobKind::Build).len(), 1, "{exit}");
    }
}

#[test]
fn a_disk_refusal_is_quoted_in_the_check_stop() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let refusal = "not started: not enough free disk";
    for _ in 0..3 {
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            check_ended("exit 75"),
            refusal,
        );
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains(refusal), "{}", report.seen);
}

#[test]
fn a_prefixed_refusal_stops_the_first_check_and_unpark_retries() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let line = "scripts/check: FAIL (exit 75): not started: disk is full";
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        check_ended("exit 75"),
        &format!("not started: earlier\n{line}\ncp: failed\n"),
    );
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park")
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(report.seen.contains(line), "{}", report.seen);
    assert!(!report.seen.contains("earlier"));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 0);
    assert_eq!(
        world
            .record(ticket)
            .iter()
            .filter(|event| *event == "check.lost")
            .count(),
        1
    );
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
        .unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn a_refusal_stop_limits_the_quoted_line_to_500_characters() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let line = format!("not started: {}", "é".repeat(600));
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        check_ended("exit 75"),
        &line,
    );
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park")
    };
    assert!(
        report
            .seen
            .contains(&line.chars().take(500).collect::<String>())
    );
    assert!(
        !report
            .seen
            .contains(&line.chars().take(501).collect::<String>())
    );
}

#[test]
fn three_lost_checks_in_a_row_of_any_kind_park_environment() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for exit in ["exit 75", "signal", "lost"] {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended(exit));
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(
        report.seen.contains("lost 3 times in a row"),
        "{}",
        report.seen
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()));
    // The loss that parks is on the record too.
    assert_eq!(record.iter().filter(|n| *n == "check.lost").count(), 3);
}

/// The check command the receipt tests' runner reports.
pub(super) const CHECK: [&str; 2] = ["cargo test", "CI=1"];

pub(super) const RECEIPT_DAYS: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// Drive `ticket` with receipts on: `CHECK` as the check command, the
/// worktree tracked, each build or fix job changing a file its commit takes,
/// and `at_start` called as each job starts.
pub(super) fn drive_receipts(
    world: &World,
    ticket: TicketId,
    at_start: &dyn Fn(JobKind),
) -> Outcome {
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
        }
        at_start(kind);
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
    drive_with(world, &conductor, ticket)
}

/// The payload of each `check.done`, oldest first.
pub(super) fn checks_done(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == "check.done")
        .map(|event| event.payload)
        .collect()
}

#[test]
fn a_fix_that_changes_no_file_is_a_new_head_and_runs_its_own_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    // The fix's commit holds the build's files: the same tree, another head.
    world.git.set_tree("c2", "tree-c1");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    let checked = checks_done(&world, ticket);
    assert_eq!(checked.len(), 2);
    assert_eq!(checked[0]["commit"], "c1");
    assert_eq!(checked[1]["commit"], "c2");
    assert!(checked[1].get("receipt").is_none(), "{}", checked[1]);
}

/// A check that passed its rerun leaves its sighting before its receipt: a
/// pass that fails between the two finds no receipt to pass the check on,
/// so its sighting is not lost.
#[test]
fn a_flaky_check_leaves_no_receipt_when_its_sighting_is_not_recorded() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[], &["widgets::holds_three"]);
    world.jobs.script(JobKind::Check, state, output);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    // The claim goes while the check runs: the write that records the
    // sighting is refused.
    let started = |kind| {
        match kind {
            JobKind::Check => world.store.release_claim(ticket, "lane-a").unwrap(),
            _ => world.git.touch(),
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

    assert!(sightings(&world, ticket).is_empty());
    let command = check_key_command();
    let key = ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: "test-host".to_string(),
    };
    assert_eq!(world.store.receipt(&key, RECEIPT_DAYS).unwrap(), None);
}

#[test]
fn a_fix_that_changes_a_file_runs_the_check_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn a_changed_check_env_value_runs_the_check_again_on_the_same_tree() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world.git.set_tree("c2", "tree-c1");
    let at_start = |kind| {
        if kind == JobKind::Fix {
            world.jobs.use_check_command(Some(&["cargo test", "CI=2"]));
        }
    };
    assert_eq!(drive_receipts(&world, ticket, &at_start), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    let checked = checks_done(&world, ticket);
    assert!(checked.iter().all(|done| done.get("receipt").is_none()));
}

#[test]
fn a_failed_check_writes_no_receipt_and_its_repair_on_the_same_tree_is_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));
    world.git.set_tree("c2", "tree-c1");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    let record = world.record(ticket);
    assert!(record.contains(&"check.failed".to_string()));
    assert!(record.contains(&"check.repaired".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
}

#[test]
fn a_check_that_leaves_the_worktree_dirty_writes_no_receipt() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world.git.set_tree("c2", "tree-c1");
    let first = Cell::new(true);
    // The first check rewrites a file, as a lock file a build updates.
    let at_start = |kind| {
        if kind == JobKind::Check && first.replace(false) {
            world.git.touch();
        }
    };
    assert_eq!(drive_receipts(&world, ticket, &at_start), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

/// `ticket` as a pass left it: built at `c1`, with a check job on `c1`
/// unfinished in the store and started on the runner.
pub(super) fn with_check_left_running(world: &World, ticket: TicketId) -> yard::store::Job {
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
            commit: sha("c1"),
            node: None,
        },
    ] {
        append(world, ticket, &event);
    }
    world.git.set_head(sha("c1"));
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    world.store.set_job_commit(left.id, &sha("c1")).unwrap();
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        head: None,
        slot: None,
        builds: None,
        lane: Default::default(),
        token_limit: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let handle = world.jobs.start(&left.key, &spec).unwrap();
    world.store.set_job_handle(left.id, &handle.0).unwrap();
    left
}

#[test]
fn a_receipt_does_not_answer_a_check_of_a_worktree_with_uncommitted_changes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (job, key) = earlier_receipt(&world, "test-host");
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
            commit: sha("c1"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    world.git.set_head(sha("c1"));
    world.git.track_changes();
    world.git.touch();
    world.jobs.use_check_command(Some(&CHECK));
    assert_eq!(world.run(ticket), done());
    // HEAD names the receipted tree, but the files are not it: the check ran.
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
    // And, the worktree dirty, it left no receipt.
    let own = world
        .store
        .receipt(&key("test-host"), RECEIPT_DAYS)
        .unwrap();
    assert_eq!(own, Some(job));
}

#[test]
fn a_check_left_running_is_reattached_to_though_a_receipt_has_since_been_written() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (earlier, key) = earlier_receipt(&world, "test-host");
    let left = with_check_left_running(&world, ticket);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    assert_eq!(world.run(ticket), done());
    // The running job's result is the one processed; it is not left to run on.
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    let checked = checks_done(&world, ticket);
    assert_eq!(checked[0]["job"], left.id.0);
    assert!(checked[0].get("receipt").is_none(), "{}", checked[0]);
    // Its command is not known to be this pass's: it wrote no receipt.
    let own = world
        .store
        .receipt(&key("test-host"), RECEIPT_DAYS)
        .unwrap();
    assert_eq!(own, Some(earlier));
}
