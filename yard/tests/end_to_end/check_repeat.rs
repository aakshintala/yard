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
