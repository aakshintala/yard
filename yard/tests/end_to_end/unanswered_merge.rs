//! A merge call that got no answer may still land: the PR's head moves by an
//! empty commit before any work on its branch (code-hosts.md section 1, "An
//! answer that never comes"; t-1847).

use super::*;

/// A ticket whose first merge call, at `c1`, got no answer: its PR is open.
fn unanswered(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.time_out_next_merge(PrState::Open, 0);
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Merge,
                on: Wait::RateLimited(_)
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(merge_events(world, ticket), ["merge.sent"]);
    ticket
}

/// The events of the merge call and of the head's move, and every event of a
/// commit made or work begun after the first merge call.
fn merge_events(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    let names = events.into_iter().map(|event| event.name);
    names
        .skip_while(|name| name != "merge.sent")
        .filter(|name| {
            name.starts_with("merge.")
                || name.starts_with("wait_ci.merged_main")
                || name.starts_with("wait_ci.rerun")
                || name == "main.merged"
                || name.starts_with("check.")
                || name.starts_with("build.done")
                || name.starts_with("fix.")
        })
        .collect()
}

fn stale(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    )
}

/// PR 1 at `head`, in `state`; its merge commit when merged.
fn pr_in(world: &World, head: &str, state: PrState) {
    let mut snapshot = FakeCodeHost::snapshot(&sha(head), CheckState::Passed);
    snapshot.merge_commit = (state == PrState::Merged).then(|| sha("late"));
    snapshot.state = state;
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
}

/// CI failed on PR 1 at `head`.
fn ci_failed_on(world: &World, head: &str) {
    let failed = FakeCodeHost::snapshot(&sha(head), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
}

/// The empty commit is pushed and GitHub still shows the old head: a merge of
/// main is due, and has not begun.
fn moving(world: &World) -> TicketId {
    let ticket = unanswered(world);
    conflict_on(world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let jobs = world.job_kinds();
    let outcome = world.run(ticket).outcome;
    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    assert_eq!(
        merge_events(world, ticket),
        ["merge.sent", "merge.head_moving"]
    );
    assert_eq!(world.job_kinds(), jobs);
    ticket
}

#[test]
fn a_merge_with_a_clear_answer_pushes_no_empty_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    assert_eq!(merge_events(&world, ticket), ["merge.sent", "merge.done"]);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// Sending the same merge again adds nothing to the branch.
#[test]
fn the_same_merge_is_sent_again_with_no_empty_commit() {
    let world = World::new();
    let ticket = unanswered(&world);
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        merge_events(&world, ticket),
        ["merge.sent", "merge.sent", "merge.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A clear refusal settles its request: work due after it needs no move.
#[test]
fn a_refused_merge_is_settled_and_moves_no_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.refuse_workflow_merges(true);
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    world.code_host.refuse_workflow_merges(false);
    unpark(&world, ticket);
    conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let outcome = drive_with(&world, &world.conductor("lane-a"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    let events = merge_events(&world, ticket);
    assert_eq!(events[..2], ["merge.sent", "merge.answered"]);
}

/// Table row "Open at the new head", for a merge of main: it starts on the
/// empty commit, and the new head is checked, waits on CI and is reviewed.
#[test]
fn a_merge_of_main_starts_once_the_pr_is_open_at_the_empty_commit() {
    let world = World::new();
    let ticket = moving(&world);
    conflict_on(&world, "c2");
    let outcome = world.run(ticket).outcome;
    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("m1")]);

    let outcome = drive_with(&world, &world.conductor("lane-a"), ticket);

    assert_eq!(outcome, Outcome::Done);
    let events = merge_events(&world, ticket);
    assert_eq!(
        events[..3],
        ["merge.sent", "merge.head_moving", "merge.head_moved"]
    );
    assert_eq!(events.last().unwrap(), "merge.done");
}

/// The new head is a head like any other: its own local check and review run
/// though nothing else is due on it.
#[test]
fn the_moved_head_is_checked_and_reviewed_before_it_merges() {
    let world = World::new();
    let ticket = moving(&world);
    let before = world.job_kinds().len();

    let outcome = drive_with(&world, &world.conductor("lane-a"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    let after = &world.job_kinds()[before..];
    assert!(after.contains(&JobKind::Check), "{after:?}");
    assert!(after.contains(&JobKind::Review), "{after:?}");
    assert!(!after.contains(&JobKind::Build), "{after:?}");
}

/// Table row "Merged", before the push and after it: the merge is recorded
/// and nothing starts.
#[test]
fn a_late_merge_is_recorded_and_starts_nothing() {
    let world = World::new();
    let ticket = unanswered(&world);
    let jobs = world.job_kinds();
    pr_in(&world, "c1", PrState::Merged);
    assert_eq!(world.run(ticket), done());
    assert_eq!(merge_events(&world, ticket), ["merge.sent", "merge.done"]);
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(world.job_kinds(), jobs);

    let world = World::new();
    let ticket = moving(&world);
    let jobs = world.job_kinds();
    pr_in(&world, "c1", PrState::Merged);
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        merge_events(&world, ticket),
        ["merge.sent", "merge.head_moving", "merge.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    assert_eq!(world.job_kinds(), jobs);
}

/// A PR closed while its head moves parks as any closed PR does.
#[test]
fn a_pr_closed_while_its_head_moves_parks_and_starts_nothing() {
    let world = World::new();
    let ticket = moving(&world);
    let jobs = world.job_kinds();
    pr_in(&world, "c2", PrState::Closed);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::PrClosed);
    assert_eq!(world.job_kinds(), jobs);
}

/// Table row "No answer, or still the old head, or the push failed": nothing
/// starts, the next pass tries again, and one empty commit is made in all.
#[test]
fn a_head_that_could_not_be_moved_starts_nothing_and_is_tried_again() {
    let world = World::new();
    let ticket = unanswered(&world);
    let jobs = world.job_kinds();
    conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let waits = ["merge.sent", "merge.head_moving"];

    world.git.fail_next_push();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(merge_events(&world, ticket), waits);

    // Pushed, and GitHub shows the old head for two passes.
    for _ in 0..2 {
        let outcome = world.run(ticket).outcome;
        assert!(stale(&outcome), "{outcome:?}");
        assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
        assert_eq!(merge_events(&world, ticket), waits);
    }

    world.code_host.fail_next_reads(u32::MAX);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    world.code_host.fail_next_reads(0);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    assert_eq!(merge_events(&world, ticket), waits);
    assert_eq!(world.job_kinds(), jobs);

    let outcome = drive_with(&world, &world.conductor("lane-a"), ticket);
    assert_eq!(outcome, Outcome::Done);
}

/// Someone else's push to the branch is not built on.
#[test]
fn a_branch_at_another_commit_parks_head_moved() {
    let world = World::new();
    let ticket = unanswered(&world);
    conflict_on(&world, "c1");
    world.git.set_remote_head(Some("theirs"));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A merge repair waits for the move.
#[test]
fn a_merge_repair_starts_once_the_head_has_moved() {
    let world = World::new();
    let ticket = unanswered(&world);
    conflict_on(&world, "c1");
    conflict_against(&world, 1);
    let outcome = world.run(ticket).outcome;
    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(
        merge_events(&world, ticket),
        ["merge.sent", "merge.head_moving"]
    );

    conflict_on(&world, "c2");
    world.run(ticket);

    // The new head's own local check comes between.
    let events = merge_events(&world, ticket);
    let at = |name: &str| events.iter().position(|event| event == name);
    let (moved, repair) = (at("merge.head_moved"), at("merge.repair_started"));
    assert!(moved.is_some() && moved < repair, "{events:?}");
}

/// A CI failure, whose rerun and fix may both add commits, waits for the
/// move; the fix starts on the new head.
#[test]
fn a_ci_fix_starts_once_the_head_has_moved() {
    let world = World::new();
    let ticket = unanswered(&world);
    let jobs = world.job_kinds();
    ci_failed_on(&world, "c1");
    let outcome = world.run(ticket).outcome;
    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(world.job_kinds(), jobs);
    assert!(world.code_host.reruns().is_empty());

    // The failure is on the new head too, before and after its rerun.
    ci_failed_on(&world, "c2");
    world.run(ticket);
    assert_eq!(world.code_host.reruns(), [sha("c2")]);
    let again = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    world.run(ticket);
    let started = &world.job_kinds()[jobs.len()..];
    assert!(
        started.contains(&JobKind::Fix) || started.contains(&JobKind::Build),
        "{started:?}"
    );
    assert_eq!(world.git.pushed()[..2], [sha("c1"), sha("c2")]);
}

/// Main has moved past the head: the merge check's merge of main, clean or
/// not, waits for the head to move. With main still in the head the check
/// runs, and the repair its failure leads to waits too.
#[test]
fn a_merge_check_that_finds_work_moves_the_head_before_it() {
    for case in ["passes", "fails", "conflicts"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.time_out_next_merge(PrState::Open, 0);
        merge_checked(&world).run(ticket).unwrap();
        assert_eq!(merge_events(&world, ticket), ["merge.sent"]);
        let builds = jobs_of(&world, JobKind::Build).len();
        world.git.set_merge_main(MergeMain::Merged(sha("m1")));
        let mut checks = jobs_of(&world, JobKind::Check).len();
        match case {
            "conflicts" => conflict_against(&world, 1),
            "fails" => {
                world.code_host.queue_base_heads(&["c0"]);
                world
                    .jobs
                    .script(JobKind::Check, JobState::Failed, local_failure(&["a"], &[]));
                checks += 1;
            }
            _ => {}
        }

        let outcome = merge_checked(&world).run(ticket).unwrap().outcome;

        assert!(stale(&outcome), "{case}: {outcome:?}");
        assert_eq!(
            merge_events(&world, ticket),
            ["merge.sent", "merge.head_moving"],
            "{case}"
        );
        assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
        assert_eq!(jobs_of(&world, JobKind::Build).len(), builds);
        assert_eq!(jobs_of(&world, JobKind::Check).len(), checks, "{case}");

        world.git.set_merge_main(MergeMain::UpToDate);
        let outcome = drive_with(&world, &merge_checked(&world), ticket);
        assert_eq!(outcome, Outcome::Done, "{case}");
    }
}

/// With main already in the head, the merge check starts no merge of main:
/// the same merge is checked and sent again with no empty commit.
#[test]
fn a_merge_checked_head_that_holds_main_is_sent_again_with_no_empty_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.time_out_next_merge(PrState::Open, 0);
    merge_checked(&world).run(ticket).unwrap();
    world.code_host.queue_base_heads(&["c0", "c0"]);

    let outcome = merge_checked(&world).run(ticket).unwrap().outcome;

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(
        merge_events(&world, ticket),
        ["merge.sent", "merge.sent", "merge.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// The pass dies inside the merge call, yardd starts again and another lane
/// takes the ticket: it knows of the request, and moves the head first. It
/// dies once more after the push, and a third holder finishes the move with
/// the same empty commit.
#[test]
fn after_a_restart_the_next_holder_moves_the_head_first() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .code_host
        .before_next_merge(|| panic!("yardd dies inside the merge call"));
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| world.run(ticket)));
    assert!(died.is_err());
    assert_eq!(merge_events(&world, ticket), ["merge.sent"]);
    restart_yardd(&world);
    world.clock.advance(LEASE * 2);
    conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let outcome = world.conductor("lane-b").run(ticket).unwrap().outcome;
    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    restart_yardd(&world);
    world.clock.advance(LEASE * 2);
    conflict_on(&world, "c2");
    let outcome = world.conductor("lane-c").run(ticket).unwrap().outcome;
    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("m1")]);
    assert_eq!(
        merge_events(&world, ticket)[..3],
        ["merge.sent", "merge.head_moving", "merge.head_moved"]
    );
}

/// The refusal of a second request says nothing of the first, which may
/// still land: the head moves before the merge of main.
#[test]
fn a_later_requests_answer_does_not_settle_an_earlier_one() {
    let world = World::new();
    let ticket = unanswered(&world);
    world.code_host.refuse_workflow_merges(true);
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let sent = ["merge.sent", "merge.sent", "merge.answered"];
    assert_eq!(merge_events(&world, ticket), sent);
    world.code_host.refuse_workflow_merges(false);
    unpark(&world, ticket);
    conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let outcome = world.run(ticket).outcome;

    assert!(stale(&outcome), "{outcome:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    assert_eq!(merge_events(&world, ticket)[3], "merge.head_moving");
}
