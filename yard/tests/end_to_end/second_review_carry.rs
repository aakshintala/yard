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

/// t-1158: a merge waiting on the role's second review posts once to that
/// role, which starts its activation.
#[test]
fn a_second_review_due_posts_once_to_the_role() {
    let world = second_review_world(&[("b-1", "b")]);
    let conductor = second_review_conductor(&world);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    drive_with(&world, &conductor, ticket);
    drive_with(&world, &conductor, ticket);

    let posts: Vec<_> = world
        .store
        .posts_since(yard::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.addressee == "surveyor")
        .collect();
    assert_eq!(posts.len(), 1, "{posts:?}");
}

/// The posts `yardd` wrote to `surveyor`, oldest first.
fn surveyor_posts(world: &World) -> Vec<yard::store::Post> {
    world
        .store
        .posts_since(yard::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.addressee == "surveyor" && post.sender == "yardd")
        .collect()
}

/// t-1158: a head that changes a workflow waits on the role's approval and
/// posts exactly one alert to the role, naming the ticket, the head, the
/// file and the `yard approve` line; a new head that needs approval posts
/// a second and resolves the first; approving that head resolves it, which
/// settles the activation it started.
#[test]
fn a_gated_head_replaced_by_an_ungated_one_resolves_its_alert() {
    let world = second_review_world(&[("b-1", "b")]);
    let conductor = second_review_conductor(&world);
    world.git.set_changed_paths(&[".github/workflows/ci.yml"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    drive_with(&world, &conductor, ticket);
    drive_with(&world, &conductor, ticket);
    let head = pushed_head(&world, ticket);
    let posts = surveyor_posts(&world);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(world.store.topic(posts[0].id).unwrap().open);

    // The new head no longer touches a named path.
    conflict_on(&world, &head);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.git.set_branch_diff(&sha(&head), "the first diff\n");
    world.git.set_branch_diff(&sha("m1"), "another diff\n");
    world.git.set_changed_paths(&["src/lib.rs"]);
    drive_with(&world, &conductor, ticket);
    drive_with(&world, &conductor, ticket);
    assert_eq!(pushed_head(&world, ticket), "m1");
    assert!(!world.store.topic(posts[0].id).unwrap().open);
}

#[test]
fn a_second_review_posts_once_per_head_and_approval_resolves_it() {
    let world = second_review_world(&[("b-1", "b")]);
    let conductor = second_review_conductor(&world);
    world.git.set_changed_paths(&[".github/workflows/ci.yml"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        assert!(matches!(
            drive_with(&world, &conductor, ticket),
            Outcome::Wait {
                on: Wait::SecondReview(_),
                ..
            }
        ));
    }
    let head = pushed_head(&world, ticket);
    let posts = surveyor_posts(&world);
    assert_eq!(posts.len(), 1, "{posts:?}");
    let first = &posts[0];
    assert_eq!(first.kind, yard::store::PostKind::Alert);
    assert_eq!(first.ticket, Some(ticket));
    assert_eq!(first.reply_to, None);
    assert!(first.body.contains(&format!("{ticket}")), "{}", first.body);
    assert!(
        first.body.contains(".github/workflows/ci.yml"),
        "{}",
        first.body
    );
    assert!(
        first
            .body
            .contains(&format!("yard approve {ticket} --head {head}")),
        "{}",
        first.body
    );
    assert!(world.store.topic(first.id).unwrap().open);

    // A merge of main whose diff differs is a new head that needs approval.
    conflict_on(&world, &head);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.git.set_branch_diff(&sha(&head), "the first diff\n");
    world.git.set_branch_diff(&sha("m1"), "another diff\n");
    drive_with(&world, &conductor, ticket);
    drive_with(&world, &conductor, ticket);
    assert_eq!(pushed_head(&world, ticket), "m1");
    let posts = surveyor_posts(&world);
    let alerts: Vec<_> = posts
        .iter()
        .filter(|post| post.kind == yard::store::PostKind::Alert)
        .collect();
    assert_eq!(alerts.len(), 2, "{posts:?}");
    assert!(alerts[1].body.contains("--head m1"), "{}", alerts[1].body);
    assert!(!world.store.topic(alerts[0].id).unwrap().open);
    assert!(world.store.topic(alerts[1].id).unwrap().open);

    approve(&world, ticket, "surveyor", "m1");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert!(!world.store.topic(alerts[1].id).unwrap().open);
    assert_eq!(
        surveyor_posts(&world)
            .iter()
            .filter(|p| p.kind == yard::store::PostKind::Alert)
            .count(),
        2
    );
}
