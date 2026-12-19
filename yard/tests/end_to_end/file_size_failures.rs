//! A local check that fails only on file size is an ordinary failed check
//! (pipeline.md section 5, "File size never gates"; t-1051): it goes back to
//! its author, and yard raises no ceiling and records neither retired event.

use super::*;

const CEILING_FAIL: &str = "FAIL yard/src/a.rs: 1601 lines, past its ceiling of 1600 in \
    yard/scripts/file-size-ceilings.txt; raise the ceiling with a reason in this PR";

/// A check log of tests all ok, then `file-size.sh` as the last command.
fn log_ending_on_file_size() -> String {
    format!(
        "test result: ok. 12 passed; 0 failed; 0 ignored\n{CEILING_FAIL}\n{CEILING_FAIL}\n\
         file-size.sh: 812 files counted, 2 over 800 lines, 2 failed\n"
    )
}

/// Drives a ticket whose first check fails as scripted and asserts the
/// ordinary repair: `check.failed`, a model job, no raise, no retired event.
fn assert_repaired_not_raised(failed: &[&str], log: Option<&str>) {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(failed, &[]);
    match log {
        Some(text) => world
            .jobs
            .script_text(JobKind::Check, JobState::Failed, output, text),
        None => world.jobs.script(JobKind::Check, JobState::Failed, output),
    }
    let _ = world.run(ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
    for retired in ["check.ceilings_raised", "check.file_size_only"] {
        assert!(!record.contains(&retired.to_string()), "{record:?}");
    }
    // The ticket's own build, then the repair: a model job.
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert!(
        jobs_of(&world, JobKind::Check)
            .iter()
            .all(|spec| spec.command.is_none()),
        "a check job ran a command"
    );
}

#[test]
fn a_check_failed_only_on_the_file_size_test_is_repaired_with_no_raise() {
    assert_repaired_not_raised(&["this_tree_passes"], None);
}

#[test]
fn a_check_with_no_failed_test_whose_log_ends_on_ceiling_fails_is_repaired_with_no_raise() {
    assert_repaired_not_raised(&[], Some(&log_ending_on_file_size()));
}
