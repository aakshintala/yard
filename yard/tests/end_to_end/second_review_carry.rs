//! t-1062 (DECISION-1062-1): a second-review approval carries over a merge
//! of main that leaves the PR's diff byte-identical, and only then.

use super::*;

/// A ticket whose head touches a named path, waiting at merge for
/// `surveyor`, who then approves that head; GitHub then shows the PR
/// conflicting with main, and merging main gives `m1`. Returns the ticket
/// and the approved head.
fn approved_then_main_merged(world: &World, conductor: &Conductor<'_>) -> (TicketId, String) {
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(matches!(
        drive_with(world, conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    let head = pushed_head(world, ticket);
    approve(world, ticket, "surveyor", &head);
    conflict_on(world, &head);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    (ticket, head)
}

/// The approved head's diff and the merged head's are the same bytes: the
/// approval carries, recorded with both heads, and the ticket merges with
/// no new approval and no new review.
#[test]
fn an_approval_carries_over_a_main_merge_that_leaves_the_diff_unchanged() {
    let world = second_review_world(&[("b-1", "b")]);
    let conductor = second_review_conductor(&world);
    let (ticket, approved) = approved_then_main_merged(&world, &conductor);
    let diff = "diff --git a/crates/loop/src/reviewer/mod.rs b/crates/loop/src/reviewer/mod.rs\n";
    world.git.set_branch_diff(&sha(&approved), diff);
    world.git.set_branch_diff(&sha("m1"), diff);
    let reviews = world
        .job_kinds()
        .iter()
        .filter(|k| **k == JobKind::Review)
        .count();

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    assert_eq!(pushed_head(&world, ticket), "m1");
    let events = world.store.events(ticket).unwrap();
    let carried: Vec<_> = events
        .iter()
        .filter(|e| e.name == "second_review.carried")
        .map(|e| e.payload.clone())
        .collect();
    assert_eq!(
        carried,
        [serde_json::json!({"role": "surveyor", "from": approved, "to": "m1"})]
    );
    let approvals = events
        .iter()
        .filter(|e| e.name == "second_review.approved")
        .count();
    assert_eq!(approvals, 1);
    let after = world
        .job_kinds()
        .iter()
        .filter(|k| **k == JobKind::Review)
        .count();
    assert_eq!(after, reviews);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// A merge of main that changes the PR's diff (a conflict resolved with an
/// edit, say) carries nothing: the merge waits for a new approval of the new
/// head, and merges once it comes.
#[test]
fn a_main_merge_that_changes_the_diff_still_waits_for_a_new_approval() {
    let world = second_review_world(&[("b-1", "b")]);
    let conductor = second_review_conductor(&world);
    let (ticket, approved) = approved_then_main_merged(&world, &conductor);
    world
        .git
        .set_branch_diff(&sha(&approved), "the approved diff\n");
    world
        .git
        .set_branch_diff(&sha("m1"), "the approved diff\nand one edit\n");

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("surveyor's approval of m1"), "{why}");
    assert_eq!(pushed_head(&world, ticket), "m1");
    assert!(
        !world
            .record(ticket)
            .contains(&"second_review.carried".to_string())
    );

    approve(&world, ticket, "surveyor", "m1");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// A head after the approved one that is not a merge of main carries
/// nothing, even with the same diff.
#[test]
fn a_commit_that_is_not_a_main_merge_carries_no_approval() {
    let world = second_review_world(&[("b-1", "b")]);
    let conductor = second_review_conductor(&world);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    drive_with(&world, &conductor, ticket);
    let head = pushed_head(&world, ticket);
    approve(&world, ticket, "surveyor", "c0");
    world.git.set_branch_diff(&sha("c0"), "same\n");
    world.git.set_branch_diff(&sha(&head), "same\n");

    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    assert!(
        !world
            .record(ticket)
            .contains(&"second_review.carried".to_string())
    );
}
