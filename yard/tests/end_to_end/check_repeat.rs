//! A failed local check no merge of main fixes goes to the repair (t-1226):
//! one that fails again on the merge of main made for it, though main moved
//! again since, and a format or lint failure on its first sighting.

use super::*;

/// The record's names before its first `check.failed`.
fn before_failure(record: &[String]) -> &[String] {
    let at = record.iter().rposition(|name| name == "check.failed");
    &record[..at.expect("a check.failed")]
}

fn merges(record: &[String]) -> usize {
    record
        .iter()
        .filter(|name| *name == "wait_ci.merged_main_before_rerun")
        .count()
}

/// rustfmt's report of a diff, as yard's local check prints it.
const FMT_DIFF: &str = "local-check: fmt: cargo fmt --check\n\
    Diff in /lane/yard/src/service/console/tests/threads.rs:2946:\n \
    }\n\
    -\n\
    local-check: fmt failed 2s\n";

/// A kept drawing made stale by main needs the branch repair, not another
/// merge and full check.
#[test]
fn a_kept_drawing_goes_to_repair_without_another_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    super::ci_verdict::main_at(&world, "main", 9, &[]);
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "main", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    let log = "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n";
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["ui::drawing"], &[]),
        log,
    );
    let mut conductor = super::ci_verdict::verdict_conductor(&world);
    let repo = conductor.repo_mut();
    // Deserialize as a real repo setting, then retain the test CI gate.
    let configured: yard::config::Repo = toml::from_str(
        "base_branch = 'main'\ncheck = 'false'\nlocal_fix_first_pattern = '(differs from)'\n",
    )
    .unwrap();
    let gate = (repo.ci_verdict, repo.ci_test_jobs.clone());
    *repo = configured;
    repo.ci_verdict = gate.0;
    repo.ci_test_jobs = gate.1;
    conductor.run(ticket).unwrap();
    assert_eq!(world.code_host.commit_run_reads("main"), 1);
    let record = world.record(ticket);
    assert_eq!(merges(&record), 0, "{record:?}");
    assert_eq!(record.iter().filter(|n| *n == "check.failed").count(), 1);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
}

/// A drawing beside an unrelated failure, a drawing main also fails, and an
/// unset pattern must each retain the ordinary merge-before-rerun path.
#[test]
fn drawings_do_not_bypass_other_failures_main_or_an_unset_setting() {
    for (set, failed, on_main, log) in [
        (
            true,
            vec!["ui::drawing", "ui::other"],
            vec![],
            "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n---- ui::other stdout ----\nassertion failed\n",
        ),
        (
            true,
            vec!["ui::drawing"],
            vec!["ui::drawing"],
            "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n",
        ),
        (
            false,
            vec!["ui::drawing"],
            vec![],
            "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n",
        ),
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
        super::ci_verdict::main_at(&world, "main", 9, &on_main);
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&failed, &[]),
            log,
        );
        let mut conductor = super::ci_verdict::verdict_conductor(&world);
        if set {
            conductor.repo_mut().local_fix_first_pattern = Some(
                yard::ports::github::TestPatterns::One("(differs from)".into()),
            );
        }
        conductor.run(ticket).unwrap();
        let record = world.record(ticket);
        assert_eq!(merges(&record), 1, "{record:?}");
    }
}

/// An incomplete main report cannot establish that the drawing passes there.
#[test]
fn a_drawing_does_not_bypass_an_incomplete_main_report() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    super::ci_verdict::main_at(&world, "main", 9, &[]);
    world.code_host.set_run_jobs(
        yard::ports::github::RunAttempt { run: 9, attempt: 1 },
        &[("test (linux)", "failure")],
    );
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["ui::drawing"], &[]),
        "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n",
    );
    let mut conductor = super::ci_verdict::verdict_conductor(&world);
    conductor.repo_mut().local_fix_first_pattern = Some(yard::ports::github::TestPatterns::One(
        "(differs from)".into(),
    ));
    conductor.run(ticket).unwrap();
    let record = world.record(ticket);
    assert_eq!(merges(&record), 1, "{record:?}");
}

/// A missing declared job or an unaccounted failed run is not a clear main.
#[test]
fn a_drawing_does_not_bypass_missing_main_jobs_or_unaccounted_runs() {
    use yard::ports::github::{CommitRun, RunAttempt};

    for case in ["missing", "skipped", "failed_run"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
        super::ci_verdict::main_at(&world, "main", 9, &[]);
        match case {
            "missing" => world
                .code_host
                .set_run_jobs(RunAttempt { run: 9, attempt: 1 }, &[]),
            "skipped" => world.code_host.set_run_jobs(
                RunAttempt { run: 9, attempt: 1 },
                &[("test (linux)", "skipped")],
            ),
            _ => world.code_host.put_commit_run(
                "main",
                CommitRun {
                    workflow: "other".into(),
                    run: RunAttempt {
                        run: 10,
                        attempt: 1,
                    },
                    event: "push".into(),
                    status: "completed".into(),
                    conclusion: Some("failure".into()),
                },
            ),
        }
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["ui::drawing"], &[]),
            "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n",
        );
        let mut conductor = super::ci_verdict::verdict_conductor(&world);
        conductor.repo_mut().local_fix_first_pattern = Some(
            yard::ports::github::TestPatterns::One("(differs from)".into()),
        );
        conductor.run(ticket).unwrap();
        let record = world.record(ticket);
        assert_eq!(merges(&record), 1, "{case}: {record:?}");
    }
}

/// A clean wait_ci merge gets the same first repair rather than a job park.
#[test]
fn a_drawing_on_a_wait_ci_merge_is_repaired() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    super::ci_verdict::main_at(&world, "main", 9, &[]);
    yard::ports::github::main_run_cache::read(&world.code_host, REPO, "main", false, &|| {
        world.clock.monotonic()
    })
    .unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["ui::drawing"], &[]),
        "---- ui::drawing stdout ----\ncard differs from app/screens/card.txt; run with UPDATE_SCREENS=1\n",
    );
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().local_fix_first_pattern = Some(yard::ports::github::TestPatterns::One(
        "(differs from)".into(),
    ));
    conductor.run(ticket).unwrap();
    assert_eq!(world.code_host.commit_run_reads("main"), 1);
    let record = world.record(ticket);
    assert!(
        record.contains(&"wait_ci.merged_main".to_string()),
        "{record:?}"
    );
    assert!(record.contains(&"check.repaired".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
}

/// t-1194's loop: the check after a fix fails, main is merged in, the check
/// fails again on the same test, and main has moved once more. The repeat
/// goes to the repair with no second merge of main.
#[test]
fn a_failure_repeated_on_the_merge_of_a_moved_main_goes_to_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    let checks_after_fix = Cell::new(None::<u32>);
    let started = |kind| {
        match kind {
            // The fix's check and the check of the merge it gets fail the
            // same test, and main moves before each of them.
            JobKind::Fix if checks_after_fix.get().is_none() => {
                checks_after_fix.set(Some(0));
                for _ in 0..2 {
                    let output = local_failure(&["widgets::holds_three"], &[]);
                    world.jobs.script(JobKind::Check, JobState::Failed, output);
                }
            }
            JobKind::Check => {
                if let Some(seen) = checks_after_fix.get() {
                    checks_after_fix.set(Some(seen + 1));
                    if seen < 2 {
                        let main = sha(&format!("m{}", seen + 1));
                        world.git.set_merge_main(MergeMain::Merged(main));
                    }
                }
            }
            _ => {}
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

    assert_eq!(conductor.run(ticket).unwrap(), done());

    let record = world.record(ticket);
    assert_eq!(merges(before_failure(&record)), 1, "{record:?}");
    assert_eq!(
        from_ci_merge(&record, 2),
        ["wait_ci.merged_main_before_rerun", "check.failed"],
        "{record:?}"
    );
    // The merge records what failed on the head it was made onto.
    let merged = world.store.events(ticket).unwrap();
    let merged = merged
        .iter()
        .find(|event| event.name == "wait_ci.merged_main_before_rerun")
        .unwrap();
    assert_eq!(
        merged.payload["check_failed"],
        serde_json::json!(["widgets::holds_three"])
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert_eq!(
        fixes[1].repair.as_ref().unwrap().tests,
        ["widgets::holds_three"]
    );
}

/// clippy's report of a lint denied by `-D warnings`.
const CLIPPY_LINT: &str = "local-check: clippy: cargo clippy --all-targets -- -D warnings\n\
    error: this expression creates a reference which is immediately dereferenced\n  \
    --> src/widget.rs:3:9\n   \
    = help: for further information visit \
    https://rust-lang.github.io/rust-clippy/master/index.html#needless_borrow\n   \
    = note: `-D clippy::needless-borrow` implied by `-D warnings`\n\
    local-check: clippy failed 40s\n";

/// A format or lint failure is the change's own text, which neither a
/// merge of main nor a rerun changes: on a branch behind main it goes
/// straight to the repair, on its first sighting, with no merge of main
/// (P-9489). t-1199's sighting (P-9561): each check that exits 1 on one
/// writes `check.failed`, none merges main and runs again.
#[test]
fn a_format_or_lint_failure_goes_straight_to_the_repair_on_a_stale_branch() {
    for (log, failure) in [(FMT_DIFF, "format"), (CLIPPY_LINT, "lint")] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
        let output = local_failure(&[], &[]);
        world
            .jobs
            .script_text(JobKind::Check, JobState::Failed, output, log);

        assert_eq!(world.run(ticket), done(), "{failure}");

        let record = world.record(ticket);
        assert_eq!(merges(before_failure(&record)), 0, "{failure}: {record:?}");
        assert_eq!(
            from_failure(&record, 3),
            ["check.failed", "check.repaired", "check.done"],
            "{failure}"
        );
        let failed = world.store.events(ticket).unwrap();
        let failed = failed.iter().filter(|event| event.name == "check.failed");
        assert_eq!(failed.count(), 1, "{failure}");
        assert_eq!(merges(&record), 0, "{failure}: {record:?}");
        let builds = jobs_of(&world, JobKind::Build);
        assert_eq!(builds.len(), 2, "{failure}");
        assert!(builds[1].repair.as_ref().unwrap().tests.is_empty());
    }
}

/// The same failure with no format or lint in its log, a compile error
/// say, still merges main first on a stale branch (D-241-1).
#[test]
fn a_failure_naming_no_format_or_lint_still_merges_main_first() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let log = "error[E0425]: cannot find value `widget` in this scope\n";
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&[], &[]),
        log,
    );

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    // The failed check is on the record before the merge it made needed.
    let failed = record.iter().position(|name| name == "check.failed");
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
    assert_eq!(record.iter().filter(|n| *n == "check.failed").count(), 1);
    assert_eq!(
        from_ci_merge(&record, 2),
        ["wait_ci.merged_main_before_rerun", "check.done"]
    );
}

/// A run of `ticket` whose checks fail with each of `failures` in turn, as
/// `(failed, failed on the base, log)`, main having moved before each.
fn run_failing_as_main_moves(
    world: &World,
    ticket: TicketId,
    failures: &[(&[&str], &[&str], &str)],
) {
    run_failing_as_main_moves_with_conflict(world, ticket, failures, None);
}

fn run_failing_as_main_moves_with_conflict(
    world: &World,
    ticket: TicketId,
    failures: &[(&[&str], &[&str], &str)],
    conflict: Option<usize>,
) {
    for (failed, on_base, log) in failures {
        let output = local_failure(failed, on_base);
        world
            .jobs
            .script_text(JobKind::Check, JobState::Failed, output, log);
    }
    let seen = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Check && seen.get() < failures.len() {
            seen.set(seen.get() + 1);
            let main = sha(&format!("m{}", seen.get()));
            let merge = if conflict == Some(seen.get()) {
                MergeMain::Conflict {
                    main,
                    paths: vec!["src/widget.rs".into()],
                }
            } else {
                MergeMain::Merged(main)
            };
            world.git.set_merge_main(merge);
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
    assert_eq!(conductor.run(ticket).unwrap(), done());
}

const HERMETIC: &str = "yard/tests/restarts.rs:322: hermetic finding\n\
    repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s\n\
    repo-checks.sh: failed: scan:hermetic\n";

/// t-1496, t-1525 and t-1474's loop (t-1531): a scan that fails again on the
/// merge of a moved main goes to the repair, after that one merge.
#[test]
fn a_scan_repeated_on_the_merge_of_a_moved_main_goes_to_the_repair() {
    let contract = "contract.sh: fixtures/tickets/t-49.json: missing park.unparks\n\
        contract.sh: failed: scan:contract\n";
    let two = "repo-checks.sh: failed: scan:hermetic scan:deploy\n";
    let other = "repo-checks.sh: failed: scan:briefs scan:hermetic\n";
    let cases: [(&[&str], [&str; 2]); 3] = [
        (&["scan:hermetic"], [HERMETIC, HERMETIC]),
        (&["scan:contract"], [contract, contract]),
        // Two scans, one of which repeats.
        (&["scan:hermetic"], [two, other]),
    ];
    for (repeated, logs) in cases {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let failures = logs.map(|log| (repeated, &[][..], log));
        run_failing_as_main_moves(&world, ticket, &failures);

        let record = world.record(ticket);
        assert_eq!(merges(&record), 1, "{record:?}");
        assert_eq!(
            from_ci_merge(&record, 4),
            [
                "wait_ci.merged_main_before_rerun",
                "check.failed",
                "check.repaired",
                "check.done"
            ],
            "{record:?}"
        );
        let builds = jobs_of(&world, JobKind::Build);
        assert_eq!(builds[1].repair.as_ref().unwrap().tests, repeated);
    }
}

#[test]
fn scans_after_a_conflict_repair_repeat_only_the_same_failure() {
    for (second, log, expected_merges) in [
        ("scan:hermetic", HERMETIC, 0),
        ("scan:deploy", "repo-checks.sh: failed: scan:deploy\n", 1),
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        for (name, text) in [("scan:hermetic", HERMETIC), (second, log)] {
            world.jobs.script_text(
                JobKind::Check,
                JobState::Failed,
                local_failure(&[name], &[]),
                text,
            );
        }
        let seen = Cell::new(0);
        let started = |kind| {
            if kind == JobKind::Check && seen.get() < 2 {
                seen.set(seen.get() + 1);
                if seen.get() == 1 {
                    world.git.set_merge_main(MergeMain::Conflict {
                        main: sha("m1"),
                        paths: vec!["src/widget.rs".into()],
                    });
                } else {
                    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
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
        assert_eq!(conductor.run(ticket).unwrap(), done());
        let record = world.record(ticket);
        assert!(record.contains(&"merge.repaired".to_string()), "{record:?}");
        assert_eq!(merges(&record), expected_merges, "{record:?}");
        if expected_merges == 0 {
            let failed = record
                .iter()
                .rposition(|name| name == "check.failed")
                .unwrap();
            assert_eq!(record[failed + 1], "check.repaired", "{record:?}");
        }
        let events = world.store.events(ticket).unwrap();
        let start = events
            .iter()
            .find(|e| e.name == "merge.repair_started")
            .unwrap();
        assert_eq!(
            start.payload["check_failed"],
            serde_json::json!(["scan:hermetic"])
        );
    }
}

#[test]
fn a_scan_failed_on_a_branch_holding_mains_head_goes_straight_to_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["scan:hermetic"], &[]);
    world
        .jobs
        .script_text(JobKind::Check, JobState::Failed, output, HERMETIC);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(merges(&record), 0, "{record:?}");
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
}

#[test]
fn a_fixes_main_scan_on_an_up_to_date_first_build_gets_its_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_fixes_main(ticket, true, "surveyor", Some("main is red"))
        .unwrap();
    world.git.set_merge_main(MergeMain::UpToDate);
    world.code_host.set_main_red("m-red", &["ci"]);
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["scan:hermetic"], &["scan:hermetic"]),
        HERMETIC,
    );

    let _ = world.run(ticket);

    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2, "{:?}", world.record(ticket));
    assert_eq!(builds[1].repair.as_ref().unwrap().tests, ["scan:hermetic"]);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn a_shared_scan_does_not_exempt_a_branch_formatting_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The runner reports the whole-check rerun's surviving failures. The
    // scan fails on the base too, but the formatting diff is branch-owned.
    let log = format!("{HERMETIC}{FMT_DIFF}");
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["scan:hermetic"], &["scan:hermetic"]),
        &log,
    );

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(times(&world, ticket, "check.repaired"), 1, "{record:?}");
    assert!(!record.contains(&"host.filed".to_string()), "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
}

#[test]
fn a_shared_scan_does_not_exempt_formatting_after_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let log = format!("{HERMETIC}{FMT_DIFF}");
    for _ in 0..2 {
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["scan:hermetic"], &["scan:hermetic"]),
            &log,
        );
    }
    let outcome = world.run(ticket);
    assert!(
        matches!(outcome.outcome, Outcome::Park(ref report) if report.reason == ParkReason::JobFailed),
        "{outcome:?}"
    );
    let record = world.record(ticket);
    assert_eq!(times(&world, ticket, "check.repaired"), 1, "{record:?}");
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
}

/// A scan main fails too is not the branch's to repair: it goes the way of
/// any failure main has, here a host ticket while main's CI is green.
#[test]
fn a_repeated_scan_that_main_fails_too_is_not_repaired() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let scan: &[&str] = &["scan:hermetic"];
    run_failing_as_main_moves(
        &world,
        ticket,
        &[(scan, scan, HERMETIC), (scan, scan, HERMETIC)],
    );

    let record = world.record(ticket);
    assert_eq!(merges(&record), 1, "{record:?}");
    assert!(
        !record.contains(&"check.repaired".to_string()),
        "{record:?}"
    );
    assert!(record.contains(&"host.filed".to_string()), "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// A failure that names nothing goes to the repair after the third in a row;
/// a named one starts that count again.
#[test]
fn the_third_failure_in_a_row_that_names_nothing_goes_to_the_repair() {
    let unnamed: (&[&str], &[&str], &str) = (&[], &[], "something broke\n");
    let named: (&[&str], &[&str], &str) = (&["widgets::holds_three"], &[], "");
    for (failures, merged) in [
        (vec![unnamed; 3], 2),
        (vec![unnamed, unnamed, named, unnamed, unnamed, unnamed], 5),
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        run_failing_as_main_moves(&world, ticket, &failures);

        let record = world.record(ticket);
        assert_eq!(merges(&record), merged, "{record:?}");
        let failed = record.iter().filter(|name| *name == "check.failed");
        assert_eq!(failed.count(), failures.len(), "{record:?}");
        let repaired = record.iter().filter(|name| *name == "check.repaired");
        assert_eq!(repaired.count(), 1, "{record:?}");
    }
    // A conflict on the second merge counts the same as a clean merge: the
    // third unnamed failure must not spend another merge and check.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    run_failing_as_main_moves_with_conflict(&world, ticket, &[unnamed; 3], Some(2));
    let record = world.record(ticket);
    assert_eq!(merges(&record), 1, "{record:?}");
    assert_eq!(times(&world, ticket, "merge.repaired"), 1, "{record:?}");
    let last_failure = record
        .iter()
        .rposition(|name| name == "check.failed")
        .unwrap();
    assert_eq!(record[last_failure + 1], "check.repaired", "{record:?}");
}
