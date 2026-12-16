//! `[repos.<name>] close_issue` (repos.md section 2; D-654-1): the close
//! steps close a ticket's issue always, only on a merge, or never. The
//! resolution note is posted whichever it is.

use super::*;
use yard::config::CloseIssue;

/// Run `ticket` to done under `close_issue`.
fn run_under(world: &World, ticket: TicketId, close_issue: CloseIssue) {
    let mut conductor = world.conductor("lane-a");
    conductor.config.close_issue = close_issue;
    assert_eq!(conductor.run(ticket).unwrap(), done());
}

/// A published ticket that had a worktree and was asked to close.
fn abandoned(world: &World) -> TicketId {
    let ticket = world.published(false);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );
    ticket
}

#[test]
fn each_value_closes_the_issue_on_a_merge_or_leaves_it_open() {
    let cases = [
        (CloseIssue::Always, Some(IssueClose::Completed)),
        (CloseIssue::Merged, Some(IssueClose::Completed)),
        (CloseIssue::Never, None),
    ];
    for (key, want) in cases {
        let world = World::new();
        let ticket = world.published(false);
        run_under(&world, ticket, key);

        let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1, merged as merge-c1.";
        assert_eq!(
            world.github.comments(),
            [(ISSUE, note.to_string())],
            "{key:?}"
        );
        let closed: Vec<_> = want.into_iter().map(|how| (ISSUE, how)).collect();
        assert_eq!(world.github.closed_issues(), closed, "{key:?}");
        let steps = after_merge(&world, ticket);
        let recorded = steps.iter().any(|name| name == "after_merge.issue_closed");
        assert_eq!(recorded, want.is_some(), "{key:?}: {steps:?}");
        assert_eq!(steps.last().map(String::as_str), Some("after_merge.done"));
        let state = world.store.ticket(ticket).unwrap().state;
        assert_eq!(state, TicketState::Closed, "{key:?}");
    }
}

#[test]
fn each_value_closes_the_issue_on_a_close_without_a_merge_or_leaves_it_open() {
    let cases = [
        (CloseIssue::Always, Some(IssueClose::NotPlanned)),
        (CloseIssue::Merged, None),
        (CloseIssue::Never, None),
    ];
    for (key, want) in cases {
        let world = World::new();
        let ticket = abandoned(&world);
        run_under(&world, ticket, key);

        let note = "<!-- yard:resolution t-1 -->\n\nClosed without a merge.";
        assert_eq!(
            world.github.comments(),
            [(ISSUE, note.to_string())],
            "{key:?}"
        );
        let closed: Vec<_> = want.into_iter().map(|how| (ISSUE, how)).collect();
        assert_eq!(world.github.closed_issues(), closed, "{key:?}");
        let steps = after_merge(&world, ticket);
        let recorded = steps.iter().any(|name| name == "after_merge.issue_closed");
        assert_eq!(recorded, want.is_some(), "{key:?}: {steps:?}");
        assert_eq!(world.git.removed(), [world.worktree(ticket)], "{key:?}");
        let state = world.store.ticket(ticket).unwrap().state;
        assert_eq!(state, TicketState::Closed, "{key:?}");

        // A later pass does not close it either.
        run_under(&world, ticket, key);
        assert_eq!(world.github.closed_issues(), closed, "{key:?}");
    }
}
