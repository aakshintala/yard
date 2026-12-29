use super::*;

/// Show `ticket`'s PR at its last pushed commit, its checks passed.
pub(super) fn pr_green(world: &World, ticket: TicketId) {
    let events = world.store.events(ticket).unwrap();
    let last = |name: &str, key: &str| {
        let event = events.iter().rev().find(|event| event.name == name);
        event.map(|event| event.payload[key].clone()).unwrap()
    };
    let pr = yard::types::PrNumber(last("open_pr.done", "pr").as_i64().unwrap());
    let head = yard::types::CommitSha(last("push.done", "commit").as_str().unwrap().to_string());
    let passed = FakeCodeHost::snapshot(&head, CheckState::Passed);
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .set_pr(pr, passed)
        .unwrap();
}

/// The tickets holding `main:example/widgets`, when it is open.
pub(super) fn main_holders(world: &World) -> Option<Vec<TicketId>> {
    let open = world.store.open_conditions().unwrap();
    let main = open.into_iter().find(|c| c.name == "main:example/widgets");
    main.map(|condition| condition.tickets)
}

/// Order O6 (`docs/design/order.md`, section 4): a red main holds merges
/// only.
#[test]
fn a_red_main_holds_merges_and_new_work_starts_builds_and_waits_at_its_merge() {
    let mut world = World::new("red");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);

    world.lanes.green.store(false, Ordering::SeqCst);
    world.clock.advance(WAIT);
    pr_green(&world, a);
    world.observe_main(true);
    // The ticket in flight waits at the merge. The passes share one fake
    // git head, so b starts in a tick of its own, after a's pass is over, and
    // does not depend on which thread runs first.
    assert_eq!(world.tick(), [a]);
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [b]);
    assert_eq!(
        world.ask(&["status"]).value["red"],
        json!(["example/widgets"])
    );
    assert!(
        world
            .ask(&["status"])
            .text
            .contains("red main, merges held: example/widgets"),
        "{}",
        world.ask(&["status"]).text
    );
    assert_eq!(world.last_event(a), "wait_ci.done");
    assert!(
        world
            .store
            .events(b)
            .unwrap()
            .iter()
            .any(|e| e.name == "push.done")
    );
    // A start holds no `main:<repo>`: only the held merge does.
    assert_eq!(main_holders(&world), Some(vec![a]));

    pr_green(&world, b);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(b), "wait_ci.done");
    assert_eq!(main_holders(&world), Some(vec![a, b]));

    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    world.observe_main(false);
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.last_event(b), "after_merge.done");
    assert_eq!(main_holders(&world), None);
}

/// Order O3 (`docs/design/order.md`, section 4): mark `ticket` as the fix
/// for its repo's red main.
pub(super) fn mark_fixes_main(world: &World, ticket: TicketId, why: &str) {
    let ticket = ticket.to_string();
    let args = [
        "ticket",
        "fixes-main",
        &ticket,
        "--by",
        "surveyor",
        "--why",
        why,
    ];
    world.ask(&args);
}

/// The `main.hold_passed` steps recorded on `ticket`, oldest first.
pub(super) fn hold_passed(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .filter(|event| event.name == "main.hold_passed")
        .map(|event| event.payload["step"].as_str().unwrap().to_string())
        .collect()
}

/// The reports of marked fixes that passed a hold. Since t-697 the record is the report: Activity shows it, and `yardd`
/// writes no post for it. Each report as its record gives it.
pub(super) fn reports(world: &World) -> Vec<String> {
    let mut posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts.retain(|post| post.kind == yard::store::PostKind::Post && post.sender == "yardd");
    assert!(posts.is_empty(), "{posts:?}");
    let events = world.store.events_since(Timestamp(0)).unwrap();
    events
        .into_iter()
        .filter(|row| row.name == "main.hold_passed")
        .map(|row| {
            let hold = match row.payload["cause"].as_str() {
                Some("release") => "the release run is red",
                _ => "main is red",
            };
            format!(
                "{} merged while {hold}, as its fix (marked by {}: {})",
                row.ticket,
                row.payload["by"].as_str().unwrap(),
                row.payload["why"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn on_a_red_main_a_marked_ticket_merges_and_an_unmarked_urgent_one_starts_and_waits_at_its_merge() {
    let mut world = World::with("fixes-main", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.pending_ci();
    // In flight before main turns red: it waits at its merge.
    let flying = world.ticket("in flight", TicketKind::Task);
    set_priority(&world, flying, "urgent", Some("checks fail on it"));
    assert_eq!(world.tick(), [flying]);

    world.lanes.green.store(false, Ordering::SeqCst);
    let urgent = world.ticket("urgent", TicketKind::Task);
    set_priority(&world, urgent, "urgent", Some("a reviewer is broken"));
    pr_green(&world, flying);
    world.clock.advance(WAIT);
    world.observe_main(true);
    // The unmarked urgent ticket starts on the red main and builds.
    assert_eq!(world.tick(), [flying, urgent]);
    assert_eq!(world.last_event(flying), "wait_ci.done");
    pr_green(&world, urgent);
    world.clock.advance(WAIT);
    world.tick();
    // Its checks pass and it waits at its merge.
    assert_eq!(world.last_event(urgent), "wait_ci.done");

    // The marked ticket starts, and its merge goes through the hold.
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    // Nothing passed the hold yet, so nothing is recorded or reported.
    assert!(hold_passed(&world, fix).is_empty());
    assert!(reports(&world).is_empty());
    pr_green(&world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(world.last_event(urgent), "wait_ci.done");
    assert_eq!(world.last_event(flying), "wait_ci.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
    assert_eq!(
        reports(&world),
        [format!(
            "{fix} merged while main is red, as its fix (marked by surveyor: test x fails on main)"
        )]
    );
    // The mark is gone once the ticket closes.
    let closed = world.store.ticket(fix).unwrap();
    assert_eq!(closed.state, yard::store::TicketState::Closed);
    assert!(!closed.fixes_main);

    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    world.observe_main(false);
    world.tick();
    assert_eq!(world.last_event(flying), "after_merge.done");
    assert_eq!(world.last_event(urgent), "after_merge.done");
}

/// A world whose repo sets `red_main_holds_merges = false` (order.md,
/// Amendment 2026-12-12).
fn unheld_world(name: &str) -> World {
    World::with(name, |text| {
        let off = text
            .replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
            .replacen(
                "main_checks = [\"ci\"]\n",
                "main_checks = [\"ci\"]\nred_main_holds_merges = false\n",
                1,
            );
        assert!(off.contains("red_main_holds_merges = false\n"));
        off
    })
}

/// Order O10: with `red_main_holds_merges = false` a red main holds no
/// merge, and is red still: its alert fires and a head failing only what
/// fails on main waits `main_red` with no fix round.
#[test]
fn with_red_main_holding_no_merges_a_green_head_merges_and_one_failing_mains_checks_waits() {
    let mut world = unheld_world("red-unheld");
    world.pending_ci();
    let green = world.ticket("green", TicketKind::Task);
    assert_eq!(world.tick(), [green]);

    // Main turns red on `ci`, for the dispatcher and for the conductor.
    world.lanes.green.store(false, Ordering::SeqCst);
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .set_main_red("m-red", &["ci"]);
    let failing = world.ticket("failing", TicketKind::Task);
    pr_green(&world, green);
    world.clock.advance(WAIT);
    world.observe_main(true);
    // The green head merges through the red main, unmarked and unrecorded.
    assert_eq!(world.tick(), [green, failing]);
    assert_eq!(world.last_event(green), "after_merge.done");
    assert!(hold_passed(&world, green).is_empty());
    assert!(reports(&world).is_empty());
    // Main is red still, and says merges are not held.
    let status = world.ask(&["status"]);
    assert_eq!(status.value["red"], json!(["example/widgets"]));
    assert_eq!(
        status.value["red_merges_not_held"],
        json!(["example/widgets"])
    );
    assert!(
        status.text.contains("red main, merges held: none")
            && status
                .text
                .contains("repo example/widgets:\n  main: red, merges not held"),
        "{}",
        status.text
    );
    // A head failing only `ci`, which fails on main, waits `main_red`: no
    // rerun and no fix round.
    let head = world
        .lanes
        .git
        .lock()
        .unwrap()
        .pushed()
        .last()
        .cloned()
        .unwrap();
    let failed = FakeCodeHost::snapshot(&head, CheckState::Failed);
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .set_pr(yard::types::PrNumber(2), failed)
        .unwrap();
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(waits_with(&world, failing).0, "main_red");
    assert!(world.lanes.code_host.lock().unwrap().reruns().is_empty());
    let jobs = world.lanes.jobs.lock().unwrap().started();
    assert!(
        !jobs.iter().any(|spec| spec.kind == JobKind::Fix),
        "{jobs:?}"
    );
    // The waiting head holds `main:<repo>`, whose alert fires as for any
    // red main.
    assert_eq!(main_holders(&world), Some(vec![failing]));
    world.clock.advance(Duration::from_secs(31 * 60));
    world.tick();
    let alerts = to_flywheel(&world, yard::store::PostKind::Alert);
    assert!(
        alerts
            .iter()
            .any(|alert| alert.body.contains("Main of example/widgets has been red")),
        "{alerts:?}"
    );
}

/// Order O10: with `red_main_holds_merges = false` a fix for red main still
/// sorts first while main is red.
#[test]
fn a_red_main_that_holds_no_merges_still_sorts_its_fix_first() {
    let mut world = unheld_world("red-unheld-order");
    world.pending_ci();
    let urgent = world.ticket("urgent", TicketKind::Task);
    set_priority(&world, urgent, "urgent", Some("set first"));
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "ci fails on main");
    world.lanes.green.store(false, Ordering::SeqCst);
    world.store.record_main("example/widgets", true).unwrap();
    let ordered = world.store.ready_ordered().unwrap();
    let ids: Vec<TicketId> = ordered.iter().map(|(ticket, _)| ticket.id).collect();
    assert_eq!(ids, [fix, urgent]);
    assert_eq!(world.tick()[0], fix);
}

/// Hold `ticket`'s merge, by flywheel, for `why`.
fn merge_hold(world: &World, ticket: TicketId, why: &str) -> Output {
    let ticket = ticket.to_string();
    let args = [
        "ticket",
        "hold",
        &ticket,
        "--merge-only",
        "--why",
        why,
        "--by",
        "flywheel",
    ];
    world.ask(&args)
}

/// move.md section 3, Merge holds: a merge-held ticket runs every step up to
/// its merge and waits there, giving up its lane, unparked; only
/// `--merge-only --clear` releases it, and the next pass merges it.
#[test]
fn a_merge_held_ticket_reaches_its_merge_and_waits_until_the_hold_is_cleared() {
    let mut world = World::new("merge-hold");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    // Set on a running ticket: it stops nothing that runs.
    let shown = merge_hold(&world, a, "wait for a measured week");
    assert_eq!(shown.value["merge_hold"]["by"], "flywheel");
    assert_eq!(shown.value["merge_hold"]["why"], "wait for a measured week");
    assert!(shown.notes.is_empty(), "{:?}", shown.notes);

    pr_green(&world, a);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    // Every step up to the merge ran; the merge waits, with the hold as why.
    assert_eq!(world.last_event(a), "wait_ci.done");
    let waiting = world.store.open_wait(a).unwrap().unwrap();
    assert_eq!(waiting.reason, "merge");
    assert_eq!(waiting.cause.as_deref(), Some("merge_hold"));
    assert_eq!(
        waiting.detail.as_deref(),
        Some("held by flywheel: wait for a measured week")
    );
    assert!(world.store.parks().unwrap().is_empty());
    let status = world.ask(&["status"]);
    assert_eq!(status.value["merge_held"][0]["ticket"], json!(a));
    assert_eq!(status.value["merge_held_lanes"], 0);
    assert!(
        status
            .text
            .contains(&format!("merge held: {a} (0 lanes held by merge holds)")),
        "{}",
        status.text
    );
    assert_eq!(status.value["parked"], json!([]));

    // A later pass still waits; a plain --clear leaves the merge hold.
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "wait_ci.done");
    world.ask(&["ticket", "hold", &a.to_string(), "--clear"]);
    assert!(world.store.merge_hold(a).unwrap().is_some());
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "wait_ci.done");

    let cleared = world.ask(&[
        "ticket",
        "hold",
        &a.to_string(),
        "--merge-only",
        "--clear",
        "--by",
        "flywheel",
    ]);
    assert_eq!(cleared.value["merge_hold"], json!(null));
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    let events = world.store.events(a).unwrap();
    let holds: Vec<_> = events
        .iter()
        .filter(|event| event.name == "ticket.merge_hold")
        .map(|event| event.payload.clone())
        .collect();
    assert_eq!(
        holds,
        [
            json!({"by": "flywheel", "set": true, "why": "wait for a measured week"}),
            json!({"by": "flywheel", "set": false, "why": null}),
        ]
    );
}

/// A parked ticket keeps its claim and takes no lane, so a merge hold set on
/// it is listed and holds no lane.
#[test]
fn a_merge_hold_on_a_parked_ticket_holds_no_lane() {
    let mut world = World::new("merge-hold-parked");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");
    merge_hold(&world, a, "wait for a measured week");

    let status = world.ask(&["status"]);
    assert_eq!(status.value["parked"], json!([a]));
    assert_eq!(status.value["merge_held"][0]["ticket"], json!(a));
    assert_eq!(status.value["merge_held_lanes"], 0);
    assert!(
        status
            .text
            .contains(&format!("merge held: {a} (0 lanes held by merge holds)")),
        "{}",
        status.text
    );
}

/// move.md section 3: the merge hold wins over the `fixes_main` pass through
/// a red main, and is the reason the ticket shows.
#[test]
fn a_merge_held_fix_does_not_merge_through_a_red_main() {
    let mut world = World::new("merge-hold-fix");
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    let shown = merge_hold(&world, fix, "measure first");
    assert_eq!(shown.notes.len(), 1, "{:?}", shown.notes);
    assert!(shown.notes[0].contains("a red main stays red"));
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    pr_green(&world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "wait_ci.done");
    assert!(hold_passed(&world, fix).is_empty());
    let waiting = world.store.open_wait(fix).unwrap().unwrap();
    assert_eq!(waiting.cause.as_deref(), Some("merge_hold"));
}

/// A plain hold still keeps a ticket from running at all.
#[test]
fn a_start_hold_still_keeps_a_ticket_from_running() {
    let mut world = World::new("start-hold");
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "hold", &a.to_string(), "--until", "2099-01-01"]);
    assert!(world.tick().is_empty());
    assert!(world.store.events(a).unwrap().is_empty());
}

#[test]
fn a_marked_ticket_starts_over_a_full_cap_under_the_hosts_capacity_and_merges_while_red() {
    // The host may run three; a role set two, and both are taken.
    let mut world = World::with("fixes-cap", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);

    world.lanes.green.store(false, Ordering::SeqCst);
    world.clock.advance(WAIT);
    world.observe_main(true);
    let fix = world.ticket("fix", TicketKind::Task);
    let second = world.ticket("second fix", TicketKind::Task);
    let other = world.ticket("other", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(Duration::from_secs(1));
    mark_fixes_main(&world, second, "test x fails on main");
    world.clock.advance(WAIT);
    // The first marked ticket takes a third lane; the second marked one
    // and the unmarked one wait for the cap.
    let launched = world.tick();
    assert!(launched.contains(&fix), "{launched:?}");
    assert!(
        !launched.contains(&second) && !launched.contains(&other),
        "{launched:?}"
    );

    pr_green(&world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
}

/// Record that `ticket` parked `workflow_edit`, and that an unpark released
/// it, with the role's push recorded between the two when `pushed`. A push
/// follows the build, so the ticket is started (order.md section 3).
fn release_workflow_edit(world: &World, ticket: TicketId, pushed: bool) {
    let store = &world.store;
    store
        .append_event(ticket, "build.done", &json!({"job": 1, "commit": "c1"}))
        .unwrap();
    let held = json!({"branch": "b", "commit": "c1", "paths": [], "remote": null});
    store.append_event(ticket, "push.held", &held).unwrap();
    let reason = "workflow_edit";
    let parked = json!({"step": "push", "reason": reason, "seen": "", "logs": []});
    store.append_event(ticket, "parked", &parked).unwrap();
    if pushed {
        let done = json!({"commit": "c1", "node": "publish", "outcome": "done"});
        store.append_event(ticket, "push.done", &done).unwrap();
    }
    store
        .append_event(ticket, "unparked", &json!({"by": "coordinator"}))
        .unwrap();
}

/// t-293: an unpark of a `workflow_edit` park, with the head on the remote,
/// opens the PR on the next tick even while the host's lanes are taken by
/// the cap a role set. The host's `capacity` still bounds it, and an unpark
/// with no push recorded waits for a lane as any unparked ticket does.
#[test]
fn an_unparked_workflow_edit_with_its_head_pushed_starts_over_a_full_cap_under_capacity() {
    let mut world = World::with("workflow-cap", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);

    let bare = world.ticket("bare", TicketKind::Task);
    release_workflow_edit(&world, bare, false);
    let pushed = world.ticket("pushed", TicketKind::Task);
    release_workflow_edit(&world, pushed, true);
    world.clock.advance(WAIT);
    let launched = world.tick();
    assert!(launched.contains(&pushed), "{launched:?}");
    assert!(!launched.contains(&bare), "{launched:?}");
}

#[test]
fn a_marked_ticket_goes_to_the_host_it_may_start_on_over_the_cap_not_the_first_full_one() {
    // Both hosts are at the cap a role set. `lane-host`, first in the
    // config, is at its capacity too; `far-host`'s worker allows three.
    let mut world = two_hosts("fixes-placement", |text| text);
    let _far = fake_worker_with_lanes(&world.shared, "far-host", &["example/widgets"], Some(3));
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));

    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    world.observe_main(true);
    let launched = world.tick();
    assert!(launched.contains(&fix), "{launched:?}");
    assert_eq!(placed_on(&world, fix).as_deref(), Some("far-host"));
}

#[test]
fn a_fix_marked_after_another_keeps_holding_main_while_its_merge_waits_behind_it() {
    let mut world = World::with("fixes-held", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let first = world.ticket("first fix", TicketKind::Task);
    mark_fixes_main(&world, first, "test x fails on main");
    assert_eq!(world.tick(), [first]);
    world.clock.advance(Duration::from_secs(1));
    let second = world.ticket("second fix", TicketKind::Task);
    mark_fixes_main(&world, second, "test y fails on main");
    assert_eq!(world.tick(), [second]);
    // Its checks pass; the earlier mark is open, so its merge is held.
    pr_green(&world, second);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(main_holders(&world), Some(vec![second]));
    // A tick that runs no pass over it does not let it go.
    world.tick();
    assert_eq!(main_holders(&world), Some(vec![second]));
}

#[test]
fn a_marked_ticket_takes_the_lane_of_a_ticket_waiting_on_ci_at_its_capacity() {
    // The cap is the host's whole capacity, and it is taken by two tickets
    // waiting on CI with no job: the fix evicts one (order.md section 3).
    let mut world = World::new("fixes-capacity");
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);

    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    let evicted = |ticket| {
        let events = world.store.events(ticket).unwrap();
        events.iter().any(|event| event.name == "ticket.evicted")
    };
    assert!(evicted(a) || evicted(b));
}

#[test]
fn a_marked_ticket_waits_for_a_lane_when_no_ticket_at_capacity_can_be_evicted() {
    // Both tickets have passed CI and wait at the merge, not in wait_ci.
    let mut world = World::new("fixes-capacity-none");
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    world.lanes.green.store(false, Ordering::SeqCst);
    world.clock.advance(WAIT);
    pr_green(&world, a);
    pr_green(&world, b);
    world.observe_main(true);
    world.tick();

    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    assert!(!world.tick().contains(&fix));
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&fix));
}

#[test]
fn a_merge_first_under_the_mark_is_reported_as_merged() {
    let mut world = World::new("fixes-merge");
    world.pending_ci();
    let fix = world.ticket("fix", TicketKind::Task);
    assert_eq!(world.tick(), [fix]);
    world.lanes.green.store(false, Ordering::SeqCst);
    mark_fixes_main(&world, fix, "the base is broken");
    world.pr_green_at_pushed_head();
    world.clock.advance(WAIT);
    world.observe_main(true);
    assert_eq!(world.tick(), [fix]);
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
    assert_eq!(
        reports(&world),
        [format!(
            "{fix} merged while main is red, as its fix (marked by surveyor: the base is broken)"
        )]
    );
}

/// Make every write of a `main.hold_passed` record fail, as a busy database
/// does, or let them through again.
fn fail_hold_records(world: &World, fail: bool) {
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    let sql = match fail {
        true => {
            "CREATE TRIGGER no_hold_passed BEFORE INSERT ON events
             WHEN NEW.name = 'main.hold_passed'
             BEGIN SELECT RAISE(ABORT, 'database is busy'); END;"
        }
        false => "DROP TRIGGER no_hold_passed;",
    };
    db.execute_batch(sql).unwrap();
}

#[test]
fn a_merge_whose_record_cannot_be_written_is_held_not_made_unrecorded() {
    let mut world = World::new("fixes-merge-record");
    world.pending_ci();
    let fix = world.ticket("fix", TicketKind::Task);
    assert_eq!(world.tick(), [fix]);
    world.lanes.green.store(false, Ordering::SeqCst);
    mark_fixes_main(&world, fix, "the base is broken");
    world.pr_green_at_pushed_head();
    fail_hold_records(&world, true);
    world.clock.advance(WAIT);
    world.observe_main(true);
    world.tick();
    // GitHub was not asked to merge, and the owner was told nothing.
    assert_ne!(world.last_event(fix), "after_merge.done");
    assert!(hold_passed(&world, fix).is_empty());
    assert!(reports(&world).is_empty());

    fail_hold_records(&world, false);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
    assert_eq!(reports(&world).len(), 1);
}

#[test]
fn a_marked_ticket_is_urgent_first_only_while_main_is_red() {
    let mut world = World::new("fixes-order");
    world.pending_ci();
    let ready = |world: &World| -> Vec<(TicketId, String)> {
        let ordered = world.store.ready_ordered().unwrap();
        ordered
            .into_iter()
            .map(|(ticket, effective)| (ticket.id, effective.level.to_string()))
            .collect()
    };
    let [old, urgent, fix, later] =
        ["old", "urgent", "fix", "later"].map(|title| world.ticket(title, TicketKind::Task));
    let blocker = world.ticket("blocker", TicketKind::Task);
    world.store.block(old, blocker).unwrap();
    set_priority(&world, urgent, "urgent", Some("set first"));
    world.clock.advance(Duration::from_secs(1));
    mark_fixes_main(&world, later, "marked first");
    world.clock.advance(Duration::from_secs(1));
    mark_fixes_main(&world, fix, "marked second");
    world.store.block(fix, blocker).unwrap();
    world.store.unblock(old, blocker).unwrap();

    // Green: the mark adds nothing.
    let normal = |id| (id, "normal".to_string());
    assert_eq!(
        ready(&world),
        [
            (urgent, "urgent".to_string()),
            normal(old),
            normal(later),
            normal(blocker)
        ]
    );

    // Red: the marked tickets lead, by the time each was marked, ahead of
    // the older urgent one; the blocker of a marked ticket inherits urgent.
    world.store.record_main("example/widgets", true).unwrap();
    let first = |id| (id, "urgent".to_string());
    assert_eq!(
        ready(&world),
        [first(later), first(urgent), first(blocker), normal(old)]
    );
    let effective = world.store.effective_priority(blocker).unwrap();
    assert_eq!(effective.from, Some(fix));

    // Green again: back to its own level.
    world.store.record_main("example/widgets", false).unwrap();
    assert_eq!(ready(&world)[0], first(urgent));

    // Paused, a marked ticket does not start on a red main.
    world.lanes.green.store(false, Ordering::SeqCst);
    world.ask(&["pause"]);
    assert_eq!(world.tick(), []);
    world.ask(&["resume"]);
    // The marked ticket leads; the one marked behind a blocker is held as
    // any other ticket.
    let launched = world.tick();
    assert_eq!(launched[0], later);
    assert!(!launched.contains(&fix), "{launched:?}");
}
