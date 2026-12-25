//! A wait_ci merge must survive relocation even before its check or push.

use super::*;

fn failing_branch(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2),
        )
        .unwrap();
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", "test widgets::count ... FAILED");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    ticket
}

#[test]
fn a_recorded_ci_merge_is_saved_for_a_reroot() {
    let world = World::new();
    let ticket = failing_branch(&world);
    let saves_before = world.git.wip_saves().len();
    // Interrupt before the check starts: no check job can save the merge
    // for us, and the branch on the remote still points to c1.
    world.jobs.fail_next_start(false);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".into())
    );
    let saved = world.git.wip_saves();
    assert_eq!(
        saved[saves_before],
        sha("m1"),
        "save the merge before any later job saves it"
    );

    let mut worktree = world.git.worktree(REPO, ticket).unwrap();
    worktree.path = "/elsewhere/worktrees/example/widgets/t-1".into();
    world.git.locate_next(Located::Rerooted {
        worktree,
        commit: saved[saves_before].clone(),
    });
    world.run(ticket);
    let events = world.store.events(ticket).unwrap();
    let rerooted = events
        .iter()
        .find(|event| event.name == "worktree.rerooted")
        .unwrap_or_else(|| panic!("no reroot: {:?}", world.record(ticket)));
    assert_eq!(rerooted.payload["commit"], "m1");
    assert!(!world.record(ticket).contains(&"worktree.moved".into()));
}

#[test]
fn a_ci_merge_is_not_recorded_if_saving_it_fails() {
    let world = World::new();
    let ticket = failing_branch(&world);
    world.git.fail_next_wip_save();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert!(
        !world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".into())
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c1")
    );

    world.jobs.fail_next_start(false);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let events = world.store.events(ticket).unwrap();
    let merges: Vec<_> = events
        .iter()
        .filter(|event| event.name == "wait_ci.merged_main_before_rerun")
        .collect();
    assert_eq!(merges.len(), 1);
    assert_eq!(
        merges[0].payload["failed"],
        serde_json::json!(["widgets::count"])
    );
    assert_eq!(world.git.wip_saves().last(), Some(&sha("m1")));

    let mut worktree = world.git.worktree(REPO, ticket).unwrap();
    worktree.path = "/elsewhere/worktrees/example/widgets/t-1".into();
    world.git.locate_next(Located::Rerooted {
        worktree,
        commit: sha("c1"),
    });
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.run(ticket);
    assert_eq!(
        world
            .record(ticket)
            .iter()
            .filter(|name| *name == "wait_ci.merged_main_before_rerun")
            .count(),
        1
    );
    assert!(world.record(ticket).contains(&"wait_ci.failed".into()));
}

#[test]
fn a_rollback_to_the_original_ci_failure_does_not_merge_main_again() {
    let world = World::new();
    let ticket = failing_branch(&world);
    world.run(ticket);
    // The historical rollback also reused an old check receipt and pushed
    // the original head. Keep the merge attempt in the test store.
    world
        .store
        .append_event(
            ticket,
            "worktree.moved",
            &serde_json::json!({"commit": "c1"}),
        )
        .unwrap();
    world.git.set_head(sha("c1"));
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.run(ticket);
    assert_eq!(
        world
            .record(ticket)
            .iter()
            .filter(|name| *name == "wait_ci.merged_main_before_rerun")
            .count(),
        1
    );
    assert!(world.record(ticket).contains(&"wait_ci.failed".into()));
    assert!(!world.git.pushed().contains(&sha("m2")));
}
