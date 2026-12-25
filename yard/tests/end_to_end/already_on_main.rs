//! A branch whose diff against main is empty closes `already_on_main`
//! instead of waiting on CI (t-1125; pipeline.md, "Already on main").
//!
//! Holds: The empty-diff close, before the first push and after a merge of
//! main.
//!
//! Edit it for: A case for the empty-diff close.

use super::*;

use yard::ports::git::OnMain;

/// The reason in the ticket's `close.requested` event.
fn close_reason(world: &World, ticket: TicketId) -> String {
    let events = world.store.events(ticket).unwrap();
    let close = events
        .iter()
        .find(|event| event.name == "close.requested")
        .expect("a close.requested event");
    close.payload["reason"].as_str().unwrap().to_string()
}

#[test]
fn a_branch_with_no_diff_against_main_closes_before_its_first_push() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_already_on_main(Some(OnMain {
        commit: Some(sha("main1")),
    }));

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        close_reason(&world, ticket),
        "already_on_main: the branch's diff against main is empty; main carries the change in main1"
    );
    // Nothing was pushed and no PR was opened, so nothing waits on CI.
    assert!(world.git.pushed().is_empty());
    assert!(world.code_host.opened().is_empty());
    assert!(!world.record(ticket).iter().any(|name| name == "push.done"));
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_merge_of_main_that_leaves_no_diff_closes_the_pr_unmerged_with_the_note() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.git.set_already_on_main(Some(OnMain {
        commit: Some(sha("main1")),
    }));

    assert_eq!(world.run(ticket), done());

    // The merge of main was not pushed: its head would only fail CI.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge: the branch's diff against main is empty; main carries the change in main1.";
    assert_eq!(
        world.code_host.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
    let pr = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Closed);
    assert!(!world.record(ticket).iter().any(|name| name == "merge.done"));
}

#[test]
fn an_empty_diff_with_no_main_commit_found_closes_without_naming_one() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.git.set_already_on_main(Some(OnMain { commit: None }));

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        close_reason(&world, ticket),
        "already_on_main: the branch's diff against main is empty"
    );
    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge: the branch's diff against main is empty.";
    assert_eq!(
        world.code_host.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
}

#[test]
fn a_pushed_pr_waiting_on_ci_closes_once_another_pr_lands_its_change() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    assert!(world.record(ticket).iter().any(|name| name == "push.done"));
    // Main lands the same change while the PR waits on CI.
    world.git.set_already_on_main(Some(OnMain {
        commit: Some(sha("main1")),
    }));

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        close_reason(&world, ticket),
        "already_on_main: the branch's diff against main is empty; main carries the change in main1"
    );
    assert!(!world.record(ticket).iter().any(|name| name == "merge.done"));
}
