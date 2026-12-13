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
        &world.github,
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
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // A role rebases the branch: r1 replaces c1 and does not descend from it.
    let rebased = sha("r1");
    world.git.set_head(rebased.clone());
    let pending = FakeGitHub::snapshot(&rebased, CheckState::Pending);
    world.github.set_pr(PrNumber(1), pending).unwrap();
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
    let green = FakeGitHub::snapshot(&rebased, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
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
