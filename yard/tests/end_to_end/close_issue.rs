//! `[repos.<name>] close_issue` (repos.md section 2; D-654-1): the close
//! steps close a ticket's issue always, only on a merge, or never. The
//! resolution note is posted whichever it is.

use super::*;
use yard::config::CloseIssue;

/// Run `ticket` to done under `close_issue`.
fn run_under(world: &World, ticket: TicketId, close_issue: CloseIssue) {
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().close_issue = close_issue;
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
            world.code_host.comments(),
            [(ISSUE, note.to_string())],
            "{key:?}"
        );
        let closed: Vec<_> = want.into_iter().map(|how| (ISSUE, how)).collect();
        assert_eq!(world.code_host.closed_issues(), closed, "{key:?}");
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
            world.code_host.comments(),
            [(ISSUE, note.to_string())],
            "{key:?}"
        );
        let closed: Vec<_> = want.into_iter().map(|how| (ISSUE, how)).collect();
        assert_eq!(world.code_host.closed_issues(), closed, "{key:?}");
        let steps = after_merge(&world, ticket);
        let recorded = steps.iter().any(|name| name == "after_merge.issue_closed");
        assert_eq!(recorded, want.is_some(), "{key:?}: {steps:?}");
        assert_eq!(world.git.removed(), [world.worktree(ticket)], "{key:?}");
        let state = world.store.ticket(ticket).unwrap().state;
        assert_eq!(state, TicketState::Closed, "{key:?}");

        // A later pass does not close it either.
        run_under(&world, ticket, key);
        assert_eq!(world.code_host.closed_issues(), closed, "{key:?}");
    }
}

/// A park another pass wrote after `close.requested` leaves the close
/// pending (t-895): the ticket is still a close candidate, and the next pass
/// closes the PR and the ticket, starts no job and merges no main. With the
/// park unparked first, the pass still runs the close, not the walk.
#[test]
fn a_park_after_a_close_request_leaves_the_close_to_run_with_no_merge_of_main() {
    for unparked in [false, true] {
        let world = World::new();
        let ticket = super::verify_and_close::asked_to_close_with_an_open_pr(&world, "abandon.");
        world.append(
            ticket,
            &Event::Parked(yard::conductor::ParkReport {
                step: Step::Check,
                reason: ParkReason::MergeConflict,
                seen: String::new(),
                logs: Vec::new(),
            }),
        );
        assert_eq!(world.store.close_requested().unwrap(), [ticket]);
        if unparked {
            world.append(
                ticket,
                &Event::Unparked {
                    by: "flywheel".to_string(),
                    ruling: None,
                    findings: Vec::new(),
                    not_a_gap: false,
                    causes: Default::default(),
                    ci_job: None,
                    waive_proof: false,
                    recheck: false,
                    why: None,
                    pushed: None,
                },
            );
            assert_eq!(world.store.close_requested().unwrap(), [ticket]);
        }
        // A merge of main would conflict and park again.
        world.git.set_merge_main(MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/lib.rs".to_string()],
        });

        assert_eq!(world.run(ticket), done(), "unparked {unparked}");

        assert!(world.jobs.started().is_empty(), "unparked {unparked}");
        let record = world.record(ticket);
        assert!(
            !record.iter().any(|name| name.starts_with("merge")),
            "unparked {unparked}: {record:?}"
        );
        assert!(record.contains(&"after_merge.pr_closed".to_string()));
        assert_eq!(
            world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap().state,
            PrState::Closed
        );
        assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
        let note = "<!-- yard:resolution t-1 -->\n\nClosed without a merge.";
        assert_eq!(world.code_host.comments(), [(ISSUE, note.to_string())]);
        let state = world.store.ticket(ticket).unwrap().state;
        assert_eq!(state, TicketState::Closed, "unparked {unparked}");
    }
}
