use super::*;

// FakeGit has one checkout; restore each lane's head when switching tickets.
fn checkout(world: &World, id: TicketId) {
    let events = world.store.events(id).unwrap();
    if let Some(event) = events.iter().rev().find(|event| event.name == "push.done") {
        world
            .git
            .set_head(sha(event.payload["commit"].as_str().unwrap()));
    }
}

/// Later passes and a replacement claim must not starve an earlier ticket.
#[test]
fn merge_waiters_keep_their_order_across_passes_and_claim_changes() {
    let world = World::new();
    let blocker = world.ticket(TicketKind::Task, &[]);
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let third = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    world
        .store
        .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
        .unwrap();
    for id in [first, second, third] {
        let outcome = merge_checked(&world).run(id).unwrap().outcome;
        assert!(waits_on_merge_lock(&outcome, &repo, blocker), "{outcome:?}");
    }
    world.store.release_claim(first, "lane-a").unwrap();
    world.store.claim(first, "replacement", LEASE).unwrap();
    world
        .store
        .release_merge_lock(&repo, blocker, "blocker")
        .unwrap();
    for _ in 0..3 {
        for id in [third, second] {
            checkout(&world, id);
            let outcome = merge_checked(&world).run(id).unwrap().outcome;
            assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
        }
    }
    checkout(&world, first);
    assert_eq!(
        drive_with(&world, &merge_checked_as(&world, "replacement"), first),
        Outcome::Done
    );
    checkout(&world, third);
    let outcome = merge_checked(&world).run(third).unwrap().outcome;
    assert!(waits_on_merge_lock(&outcome, &repo, second), "{outcome:?}");
    checkout(&world, second);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), second),
        Outcome::Done
    );
    checkout(&world, third);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), third),
        Outcome::Done
    );
}

/// A check that finished as its pass lost the claim must be collected before
/// the next waiter starts another merge check: otherwise finished work stalls.
#[test]
fn an_unread_merge_check_keeps_its_turn_after_the_pass_loses_its_claim() {
    let world = World::new();
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    let started = |kind| {
        if kind == JobKind::Check && world.jobs.started().last().unwrap().command.is_some() {
            assert_eq!(
                world
                    .store
                    .take_merge_lock(&repo, second, "later", MERGE_LOCK)
                    .unwrap(),
                Some(first)
            );
            world.clock.advance(LEASE);
            world.store.claim(first, "replacement", LEASE).unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        jobs: &jobs,
        ..merge_checked(&world)
    };
    let outcome = conductor.run(first).unwrap().outcome;
    assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
    let unread = world
        .store
        .unfinished_job(first, JobKind::Check)
        .unwrap()
        .unwrap();
    let checks = merge_checks(&world).len();
    let checked_head = world
        .git
        .current_head(&world.git.worktree(REPO, first).unwrap())
        .unwrap();
    let outcome = merge_checked(&world).run(second).unwrap().outcome;
    assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
    assert_eq!(merge_checks(&world).len(), checks);
    world.git.set_head(checked_head);
    let events = world.store.events(first).unwrap();
    let pr = events
        .iter()
        .find(|event| event.name == "open_pr.done")
        .unwrap();
    let pushed = events
        .iter()
        .rev()
        .find(|event| event.name == "push.done")
        .unwrap();
    world
        .code_host
        .set_pr(
            PrNumber(pr.payload["pr"].as_i64().unwrap()),
            FakeCodeHost::snapshot(
                &sha(pushed.payload["commit"].as_str().unwrap()),
                CheckState::Passed,
            ),
        )
        .unwrap();
    assert_eq!(
        merge_checked_as(&world, "replacement")
            .run(first)
            .unwrap()
            .outcome,
        Outcome::Done
    );
    let collected = world
        .store
        .jobs(first)
        .unwrap()
        .into_iter()
        .find(|job| job.id == unread.id)
        .unwrap();
    assert_eq!(collected.state, Some(JobState::Succeeded));
    assert!(collected.ended_at.is_some());
    assert_eq!(merge_checks(&world).len(), checks);
    checkout(&world, second);
    assert_eq!(
        merge_checked(&world).run(second).unwrap().outcome,
        Outcome::Done
    );
}
