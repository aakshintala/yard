//! ci-throughput.md, section 2 (t-859): the default pipeline reviews before
//! its first push, so CI runs once, on a reviewed head. A merge of main at
//! the CI wait, after those reviews, follows conductor-holes.md section 4: a
//! clean merge keeps the reviews, and a repaired one gets one review of its
//! resolution before the repaired head is pushed.

use super::*;

/// The steps recorded after the first `n`.
fn after(world: &World, ticket: TicketId, n: usize) -> Vec<String> {
    world.record(ticket)[n..].to_vec()
}

#[test]
fn a_clean_merge_of_main_at_the_ci_wait_keeps_the_reviews_run_before_the_push() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let before = world.record(ticket);
    let push = before.iter().position(|name| name == "push.done").unwrap();
    assert_eq!(
        before[push - 2..push],
        ["review.done".to_string(), "review.done".to_string()]
    );
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    world.run(ticket);
    assert_eq!(
        after(&world, ticket, before.len()),
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    let green = FakeCodeHost::snapshot(&sha("m1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    // No review ran after the merge: the two before the push stand.
    assert_eq!(count(&world, JobKind::Review), 1);
    assert_eq!(count(&world, JobKind::Behaviour), 1);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
}

#[test]
fn a_conflict_at_the_ci_wait_is_repaired_and_its_resolution_reviewed_before_the_push() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    let report = world.run(ticket);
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
    // The repair is checked, its resolution read by one review, and only
    // then pushed.
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "review.done",
            "push.done"
        ]
    );
    let reviews = jobs_of(&world, JobKind::Review);
    assert_eq!(reviews.len(), 2);
    assert!(reviews[1].merge_review.is_some(), "{:?}", reviews[1]);
    assert_eq!(count(&world, JobKind::Behaviour), 1);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c2"), ReviewStatus::Approved)]
    );
}
