//! t-747: saved work a reroot keeps aside is laid over the worktree only at
//! a job's start (parks.md section 3), and a merge that never used it says
//! so on the ticket.

use super::*;

const UNUSED: &str = "Saved work s1 was not used";

fn notes_on(world: &World, ticket: TicketId) -> Vec<String> {
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts
        .into_iter()
        .filter(|post| post.ticket == Some(ticket) && post.kind == PostKind::Note)
        .map(|post| post.body)
        .collect()
}

#[test]
fn a_kept_save_is_laid_over_at_the_next_job_and_not_at_yardd_steps() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));

    // A reroot at `wait_ci` kept a save: the steps up to the merge are
    // yardd's, and none of them lays it over.
    world.git.keep_save(sha("s1"));
    let passed = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), passed).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.restored(), Vec::<CommitSha>::new());

    // A job's start does.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.keep_save(sha("s1"));
    assert_eq!(world.run(ticket), done());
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
