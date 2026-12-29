//! A completed repair must not park again for untouched copies yard wrote.
use super::*;

#[test]
fn a_repair_leaving_unchanged_yard_copies_keeps_the_work_without_parking() {
    for owned in [true, false] {
        let world = World::new();
        let ticket = conflicting_at_ci_wait(&world);
        conflict_in_widget(&world);
        let started = |kind| {
            if kind == JobKind::Fix {
                // The job resolves the original file in place, commits the
                // merge, and leaves a saved copy rather than consuming it.
                world
                    .git
                    .leave_repair_copy("src/widget.rs.yard-saved", owned);
            }
            Ok(())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &started,
            wait: &|| Ok(()),
        };
        let conductor = Conductor {
            jobs: &jobs,
            ..world.conductor("lane-a")
        };
        let report = conductor.run(ticket).unwrap();
        if owned {
            assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
            assert_eq!(times(&world, ticket, "merge.repaired"), 1);
            assert_eq!(world.git.set_aside_copies(), ["src/widget.rs.yard-saved"]);
        } else {
            let Outcome::Park(report) = report.outcome else {
                panic!("{report:?}")
            };
            assert_eq!(report.reason, ParkReason::MergeConflict);
            assert!(report.seen.contains("uncommitted changes"), "{report:?}");
            assert!(world.git.set_aside_copies().is_empty());
        }
    }
}

#[test]
fn an_invalid_repair_does_not_set_saved_work_aside() {
    for repair in [FakeRepair::Plain, FakeRepair::Markers] {
        let world = World::new();
        let ticket = conflicting_at_ci_wait(&world);
        conflict_in_widget(&world);
        world.git.set_repair(repair);
        let started = |kind| {
            if kind == JobKind::Fix {
                world
                    .git
                    .leave_repair_copy("src/widget.rs.yard-saved", true);
            }
            Ok(())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &started,
            wait: &|| Ok(()),
        };
        let conductor = Conductor {
            jobs: &jobs,
            ..world.conductor("lane-a")
        };
        let report = conductor.run(ticket).unwrap();
        assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert!(world.git.set_aside_copies().is_empty());
    }
}
