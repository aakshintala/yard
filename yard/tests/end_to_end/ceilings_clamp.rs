//! Yard's clamp of the file-size ceilings after a merge of main (t-896;
//! pipeline.md section 5, "A merge of main changed the ceilings file"): a
//! merge whose ceilings file kept an entry above its file's size is
//! amended with the entry clamped, clean or repaired, with no model job.

use super::*;

/// At the merge step, main's clean merge into the branch is clamped: the
/// amended merge is the head recorded, checked, pushed and merged, and the
/// merge as git made it is never checked.
#[test]
fn a_clean_merge_of_main_that_is_clamped_is_the_head_that_merges() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_merge_main_after(1, MergeMain::Merged(sha("m1")));
    world.git.set_clamp();
    let conductor = merge_checked(&world);

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    let events = world.store.events(ticket).unwrap();
    let merged = events
        .iter()
        .find(|event| event.name == "wait_ci.merged_main")
        .expect("the clamped merge recorded");
    let head = merged.payload["commit"].as_str().unwrap().to_string();
    assert_ne!(head, "m1");
    assert_eq!(world.git.pushed(), [sha("c1"), sha(&head)]);
    let checked: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit)
        .collect();
    assert!(!checked.contains(&Some(sha("m1"))), "{checked:?}");
    assert!(checked.contains(&Some(sha(&head))), "{checked:?}");
    let record = world.record(ticket);
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    // No model job for the clamp: the build that made the head is the one.
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// The repair of a conflicted merge of main at the CI wait, with the
/// clamp set or not: the commit `merge.repaired` records, and the head.
fn repaired(clamp: bool) -> (CommitSha, CommitSha, Vec<CommitSha>) {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    if clamp {
        world.git.set_clamp();
    }

    let report = world.conductor("lane-a").run(ticket).unwrap();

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
    let repaired = events
        .iter()
        .find(|event| event.name == "merge.repaired")
        .expect("a merge.repaired");
    let commit = sha(repaired.payload["commit"].as_str().unwrap());
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    (commit, head, world.git.pushed())
}

/// A repaired merge that is the head is clamped too: the job's merge,
/// amended, is the repair's commit and is pushed.
#[test]
fn a_repaired_merge_of_main_is_clamped_before_it_is_recorded() {
    let (merge, _, _) = repaired(false);
    let (commit, head, pushed) = repaired(true);

    assert_ne!(commit, merge, "the job's merge was amended");
    assert_eq!(head, commit);
    assert_eq!(pushed.last(), Some(&commit), "{pushed:?}");
}
