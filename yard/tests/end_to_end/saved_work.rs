//! t-747: saved work a reroot keeps aside is laid over the worktree only at
//! a job's start (parks.md section 3), and a merge that never used it says
//! so on the ticket.

use super::*;

const UNUSED: &str = "s1";

/// The unused saves recorded on `ticket`, by commit. Each is an Activity
/// entry and never a post (console-api.md, What `yardd` posts): the test
/// fails on any post about the ticket.
fn notes_on(world: &World, ticket: TicketId) -> Vec<String> {
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    let posts: Vec<_> = posts
        .into_iter()
        .filter(|post| post.ticket == Some(ticket) && post.kind == PostKind::Post)
        .map(|post| post.body)
        .collect();
    assert_eq!(posts, Vec::<String>::new());
    world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "after_merge.save_unused")
        .map(|event| event.payload["commit"].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn a_kept_save_is_not_laid_over_by_the_steps_of_yardd_up_to_the_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));

    // A reroot at `wait_ci` kept a save: the steps of yardd's up to the merge
    // of main are not a job, and none of them lays it over.
    world.git.keep_save(sha("s1"));
    let passed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), passed).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.restored(), Vec::<CommitSha>::new());
}

#[test]
fn a_kept_save_is_laid_over_when_the_same_ticket_reaches_a_job_from_wait_ci() {
    // CI failed at `wait_ci` and main moved since: yardd merges main there.
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    // The ticket was rerooted here with a save kept. The merge of main and
    // the push after it are yardd's steps: the save stays kept.
    world.git.keep_save(sha("s1"));
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(times(&world, ticket, "wait_ci.merged_main_before_rerun"), 1);
    assert_eq!(world.git.restored(), Vec::<CommitSha>::new());
    // CI fails on the merged head, on another check than before (a repeat
    // goes to the fix: t-1104), and main moves again, now conflicting: a
    // repair job takes the same ticket from this step, and its start lays the
    // save over, once.
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let mut failed = FakeCodeHost::snapshot(&head, CheckState::Failed);
    failed.checks[0].name = "lint".to_string();
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    conflict_against(&world, 1);
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(times(&world, ticket, "merge.repair_started"), 1);
    assert_eq!(world.git.restored(), [sha("s1")]);
}

#[test]
fn a_merge_with_an_unused_save_notes_it_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_unused_save(Some(sha("s1")));
    assert_eq!(world.run(ticket), done());
    assert_eq!(notes_on(&world, ticket), [UNUSED]);
    assert_eq!(world.run(ticket), done());
    assert_eq!(notes_on(&world, ticket), [UNUSED]);
}

#[test]
fn a_merge_with_no_unused_save_notes_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    assert_eq!(notes_on(&world, ticket), Vec::<String>::new());
}

#[test]
fn a_failed_look_for_an_unused_save_keeps_the_ref_until_a_retry_reads_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_unused_save(Some(sha("s1")));
    world.git.fail_next_unused_save();
    let died = world.conductor("lane-a").run(ticket);
    assert!(matches!(died, Err(ConductorError::Port(_))), "{died:?}");
    // The ref is still there: nothing was deleted and nothing noted.
    assert_eq!(world.git.deleted_branches(), Vec::<String>::new());
    assert_eq!(notes_on(&world, ticket), Vec::<String>::new());

    assert_eq!(world.run(ticket), done());
    assert_eq!(notes_on(&world, ticket), [UNUSED]);
}

#[test]
fn an_unused_save_is_noted_once_when_the_delete_stops_before_it_is_recorded() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_unused_save(Some(sha("s1")));
    world.git.fail_next_delete_after_deleting();
    let died = world.conductor("lane-a").run(ticket);
    assert!(matches!(died, Err(ConductorError::Port(_))), "{died:?}");
    // The ref is gone, so a retry cannot read the save again: the note was
    // written before the delete.
    assert_eq!(notes_on(&world, ticket), [UNUSED]);

    assert_eq!(world.run(ticket), done());
    assert_eq!(notes_on(&world, ticket), [UNUSED]);
}
