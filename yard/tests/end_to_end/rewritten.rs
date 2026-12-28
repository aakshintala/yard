//! t-639: `yard adopt --rewritten` takes a branch whose history was
//! rewritten after review, a head that does not descend from the last
//! pushed commit, as a new, unreviewed head.

use super::*;

/// `yard adopt` on `ticket` as flywheel, with `--rewritten` when `rewritten`:
/// the names of the rows it appended.
pub(super) fn adopt_as(
    world: &World,
    ticket: TicketId,
    rewritten: bool,
) -> Result<Vec<String>, ConductorError> {
    let rows = yard::conductor::adopt(
        &world.store,
        &world.git,
        &world.code_host,
        ticket,
        "flywheel",
        "repaired the lane by hand",
        rewritten,
    )?;
    Ok(rows.into_iter().map(|row| row.name).collect())
}

/// The payload of the ticket's last `head.adopted`.
fn adopted(world: &World, ticket: TicketId) -> serde_json::Value {
    let events = world.store.events(ticket).unwrap();
    let row = events.iter().rev().find(|e| e.name == "head.adopted");
    row.unwrap().payload.clone()
}

#[test]
fn a_rebased_branch_is_adopted_with_rewritten_and_both_reviews_run_on_it_again() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // A role rebases the branch: r1 replaces c1 and does not descend from it.
    let rebased = sha("r1");
    world.git.set_head(rebased.clone());
    let pending = FakeCodeHost::snapshot(&rebased, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);

    // Without the flag the rewrite is refused; with it, it is adopted.
    let before = world.record(ticket);
    assert!(adopt_as(&world, ticket, false).is_err());
    assert_eq!(world.record(ticket), before);
    world.git.leave_unchanged_for(2);
    assert_eq!(
        adopt_as(&world, ticket, true).unwrap(),
        ["head.adopted", "unparked"]
    );
    let payload = adopted(&world, ticket);
    assert_eq!(payload["from"], "c1");
    assert_eq!(payload["commit"], "r1");
    assert_eq!(payload["rewritten"], true);
    assert_eq!(payload["abandoned"], "c1");

    // r1 is new and unreviewed: the check, the CI wait and both reviews run
    // on it, and nothing is pushed over it.
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    let green = FakeCodeHost::snapshot(&rebased, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    let events = world.store.events(ticket).unwrap();
    let after = events
        .iter()
        .rposition(|e| e.name == "head.adopted")
        .unwrap();
    let steps = [
        "head.adopted",
        "unparked",
        "check.done",
        "wait_ci.done",
        "review.done",
        "merge.done",
    ];
    let names: Vec<&str> = events[after..]
        .iter()
        .map(|e| e.name.as_str())
        .filter(|name| steps.contains(name))
        .collect();
    assert_eq!(
        names,
        [
            "head.adopted",
            "unparked",
            "check.done",
            "wait_ci.done",
            "review.done",
            "review.done",
            "merge.done"
        ]
    );
    let reviews: Vec<_> = events[after..]
        .iter()
        .filter(|e| e.name == "review.done")
        .collect();
    assert_eq!(reviews.len(), 2);
    for review in reviews {
        assert_eq!(review.payload["commit"], "r1");
    }
    assert!(!world.git.pushed().contains(&rebased));
}

#[test]
fn a_rewritten_branch_pushed_from_another_clone_resets_the_worktree_to_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // A role rebases the branch in its own clone and pushes r1: GitHub shows
    // it, the lane's worktree is still at the pushed c1.
    let rebased = sha("r1");
    let pending = FakeCodeHost::snapshot(&rebased, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    let worktree = world.git.worktree(REPO, ticket).unwrap();

    // Without the flag the worktree is left where it is.
    let before = world.record(ticket);
    assert!(adopt_as(&world, ticket, false).is_err());
    assert_eq!(world.record(ticket), before);
    assert_eq!(world.git.current_head(&worktree).unwrap(), sha("c1"));

    world.git.leave_unchanged_for(3);
    assert_eq!(
        adopt_as(&world, ticket, true).unwrap(),
        ["head.adopted", "unparked"]
    );
    assert_eq!(world.git.current_head(&worktree).unwrap(), rebased);
    let payload = adopted(&world, ticket);
    assert_eq!(payload["commit"], "r1");
    assert_eq!(payload["rewritten"], true);
}

#[test]
fn rewritten_does_not_reset_away_a_local_unpushed_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    // A clean local commit never pushed, and a PR head unrelated to it.
    world.git.set_head(sha("l1"));
    let rebased = sha("r1");
    let pending = FakeCodeHost::snapshot(&rebased, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    world.git.leave_unchanged_for(2);
    let before = world.record(ticket);
    let head = world.git.current_head(&worktree).unwrap();
    assert!(adopt_as(&world, ticket, true).is_err());
    assert_eq!(world.record(ticket), before);
    assert_eq!(world.git.current_head(&worktree).unwrap(), head);
}

#[test]
fn rewritten_on_a_head_that_descends_adopts_as_without_it() {
    let world = World::new();
    // c2 is committed on c1 in the worktree and pushed by hand.
    let (ticket, by_hand) = hand_pushed(&world, CheckState::Pending);
    world.git.leave_unchanged_for(2);
    assert_eq!(
        adopt_as(&world, ticket, true).unwrap(),
        ["head.adopted", "unparked"]
    );
    let payload = adopted(&world, ticket);
    assert_eq!(payload["commit"], by_hand.0);
    assert_eq!(payload["rewritten"], false);
    assert_eq!(payload["abandoned"], serde_json::Value::Null);
}

/// t-798: CI failed on the pushed `c1`, and a job amended it as `a1`, a head
/// that does not descend from it, with the remote branch then at `remote`.
/// The names of the rows the pass after the unpark appends, and its outcome.
fn amended(world: &World, ticket: TicketId, remote: &str) -> (Vec<String>, Outcome) {
    rerun_then(world, ticket, 1, "c1", CheckState::Pending);
    let failed = failed_not_actions("c1");
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(world.git.pushed(), [sha("c1")]);
    world.git.set_remote_head(Some(remote));
    world.git.rebuild_next_push(sha("b1"));
    world.git.set_head(sha("a1"));
    world.git.leave_unchanged();
    unpark(world, ticket);
    let before = world.record(ticket).len();
    let outcome = world.run(ticket).outcome;
    (world.record(ticket)[before..].to_vec(), outcome)
}

#[test]
fn an_amended_pushed_head_is_pushed_rebuilt_on_it_without_a_second_check() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (rows, outcome) = amended(&world, ticket, "c1");

    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(
        rows,
        ["worktree.moved", "check.done", "push.rebuilt", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("b1")]);
    let events = world.store.events(ticket).unwrap();
    let rebuilt = events.iter().find(|e| e.name == "push.rebuilt").unwrap();
    assert_eq!(rebuilt.payload["replaced"], "a1");
    assert_eq!(rebuilt.payload["remote"], "c1");
    assert_eq!(rebuilt.payload["commit"], "b1");
    let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
    assert_eq!(pushed.payload["commit"], "b1");

    // The rebuilt head holds the checked tree: the next pass checks nothing.
    let pending = FakeCodeHost::snapshot(&sha("b1"), CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let before = world.record(ticket).len();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    assert!(!world.record(ticket)[before..].contains(&"check.done".to_string()));
}

#[test]
fn a_remote_head_this_ticket_did_not_push_last_parks_head_moved_and_pushes_nothing() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // Someone else pushed x1 over c1.
    let (_, outcome) = amended(&world, ticket, "x1");

    let Outcome::Park(report) = outcome else {
        panic!("expected a park: {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    assert!(report.seen.contains("x1"), "{}", report.seen);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

#[test]
fn an_amended_head_beside_a_remote_head_with_the_same_parent_is_pushed_not_parked() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // t-894: x1, not this ticket's last push, and the amended a1 share p0:
    // the push sends b1, a merge of the two, not a park.
    world.git.set_parents("x1", &["p0"]);
    world.git.set_parents("a1", &["p0"]);
    let (rows, outcome) = amended(&world, ticket, "x1");

    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert!(rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("b1")]);
}

/// t-798: the ticket is checked and parked at the push on `a1`, an amended
/// `c1`, with the remote branch at `remote`.
fn parked_at_push(world: &World, ticket: TicketId, remote: &str) {
    rerun_then(world, ticket, 1, "c1", CheckState::Pending);
    let failed = failed_not_actions("c1");
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    world.git.set_remote_head(Some(remote));
    world.git.set_head(sha("a1"));
    world.git.leave_unchanged();
    unpark(world, ticket);
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
}

#[test]
fn a_failed_push_of_a_rebuild_leaves_the_branch_and_receipts_as_they_were_and_is_retried() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Pending);
    let failed = failed_not_actions("c1");
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    world.git.set_remote_head(Some("c1"));
    world.git.rebuild_next_push(sha("b1"));
    world.git.set_head(sha("a1"));
    world.git.leave_unchanged();
    world.git.fail_next_push();
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    // The pass fails at the push: nothing is recorded for it.
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let rows = world.record(ticket)[before..].to_vec();
    assert!(!rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert!(!rows.contains(&"push.done".to_string()), "{rows:?}");
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("a1")
    );

    // The next pass retries: the same tree, so the check is not run again.
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    world.run(ticket);
    let rows = world.record(ticket)[before..].to_vec();
    assert!(rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert!(!rows.iter().skip(1).any(|r| r == "check.done"), "{rows:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("b1")]);
}

#[test]
fn a_push_that_landed_without_its_event_is_recorded_and_the_branch_moved_with_receipts_kept() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    parked_at_push(&world, ticket, "x1");
    // The push put b1, a1's tree on c1, on the remote and the process
    // stopped: the branch is still at a1 and nothing was recorded.
    world.git.set_parents("b1", &["c1"]);
    world.git.set_tree("b1", "tree-a1");
    world.git.set_remote_head(Some("b1"));
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    world.run(ticket);
    let rows = world.record(ticket)[before..].to_vec();
    assert!(rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert!(!rows.contains(&"worktree.moved".to_string()), "{rows:?}");
    assert!(!rows.contains(&"check.done".to_string()), "{rows:?}");
    assert!(!rows.contains(&"review.done".to_string()), "{rows:?}");
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("b1")
    );
}

#[test]
fn unread_trees_do_not_prove_a_rebuild_and_do_not_keep_the_review() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    parked_at_push(&world, ticket, "x1");
    world.git.set_parents("b1", &["c1"]);
    world.git.set_remote_head(Some("b1"));
    world.git.unread_trees(&["a1", "b1"]);
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    let report = world.conductor("lane-a").run(ticket).unwrap();
    let Outcome::Park(report) = report.outcome else {
        panic!("unread rebuilt head must not be accepted: {report:?}");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    let rows = world.record(ticket)[before..].to_vec();
    assert!(!rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert_ne!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("b1")
    );
}

#[test]
fn a_rebuild_whose_branch_was_moved_but_event_lost_is_recorded_not_taken_for_new_work() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    parked_at_push(&world, ticket, "x1");
    world.git.set_parents("b1", &["c1"]);
    world.git.set_tree("b1", "tree-a1");
    world.git.set_remote_head(Some("b1"));
    world.git.set_head(sha("b1"));
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    world.run(ticket);
    let rows = world.record(ticket)[before..].to_vec();
    assert!(rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert!(!rows.contains(&"worktree.moved".to_string()), "{rows:?}");
    assert!(!rows.contains(&"check.done".to_string()), "{rows:?}");
}

/// t-894: a push of a sibling head landed as `m1`, parents `x1` (not this
/// ticket's last push, `c1`) and the amended `a1`, with `a1`'s tree.
fn merged_sibling(world: &World, ticket: TicketId) {
    parked_at_push(world, ticket, "x1");
    world.git.set_parents("x1", &["p0"]);
    world.git.set_parents("a1", &["p0"]);
    world.git.set_parents("m1", &["x1", "a1"]);
    world.git.set_tree("m1", "tree-a1");
    world.git.set_remote_head(Some("m1"));
}

#[test]
fn a_sibling_merge_that_landed_without_its_event_is_recorded_though_another_pushed_the_tip() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    merged_sibling(&world, ticket);
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    world.run(ticket);
    let rows = world.record(ticket)[before..].to_vec();
    assert!(rows.contains(&"push.rebuilt".to_string()), "{rows:?}");
    assert!(!rows.contains(&"worktree.moved".to_string()), "{rows:?}");
    assert!(!rows.contains(&"check.done".to_string()), "{rows:?}");
    let events = world.store.events(ticket).unwrap();
    let rebuilt = events.iter().find(|e| e.name == "push.rebuilt").unwrap();
    assert_eq!(rebuilt.payload["remote"], "x1");
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("m1")
    );
}

#[test]
fn a_sibling_merge_recorded_but_not_yet_moved_to_moves_the_branch_and_keeps_receipts() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    merged_sibling(&world, ticket);
    receipts::append(
        &world,
        ticket,
        &Event::PushRebuilt {
            replaced: sha("a1"),
            remote: sha("x1"),
            commit: sha("m1"),
        },
    );
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    world.run(ticket);
    let rows = world.record(ticket)[before..].to_vec();
    assert!(!rows.contains(&"worktree.moved".to_string()), "{rows:?}");
    assert!(!rows.contains(&"check.done".to_string()), "{rows:?}");
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("m1")
    );
}
