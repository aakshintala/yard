//! A local check that fails only on file size is an ordinary failed check
//! (pipeline.md section 5, "File size never gates"; t-1051): it goes back to
//! its author, and yard raises no ceiling and records neither retired event.

use super::*;

#[test]
fn a_check_failed_only_on_file_size_is_repaired_like_any_failure_with_no_raise() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The ratchet's named test, then the log-only form: no test named.
    for failed in [&["this_tree_passes"][..], &[][..]] {
        let ticket = if failed.is_empty() {
            world.ticket(TicketKind::Task, &[])
        } else {
            ticket
        };
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, local_failure(failed, &[]));
        let builds = jobs_of(&world, JobKind::Build).len();
        let _ = world.run(ticket);

        let record = world.record(ticket);
        assert!(record.contains(&"check.failed".to_string()), "{record:?}");
        for retired in ["check.ceilings_raised", "check.file_size_only"] {
            assert!(!record.contains(&retired.to_string()), "{record:?}");
        }
        // The ticket's own build, then the repair: a model job; no check job ran a command (a raise).
        assert_eq!(jobs_of(&world, JobKind::Build).len(), builds + 2);
        assert!(
            jobs_of(&world, JobKind::Check)
                .iter()
                .all(|spec| spec.command.is_none()),
            "a check job ran a command"
        );
    }
}
