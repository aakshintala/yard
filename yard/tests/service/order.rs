use super::*;

/// Order O1 (`docs/design/order.md`, section 3).
pub(super) fn set_priority(world: &World, ticket: TicketId, level: &str, why: Option<&str>) {
    let ticket = ticket.to_string();
    let mut args = vec!["ticket", "priority", &ticket, level, "--by", "surveyor"];
    if let Some(why) = why {
        args.extend(["--why", why]);
    }
    world.ask(&args);
}

#[test]
fn an_urgent_ticket_with_a_higher_id_starts_first() {
    let mut world = World::new("urgent-first");
    world.pending_ci();
    let [a, _b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    set_priority(&world, c, "urgent", Some("checks fail on it"));
    assert_eq!(world.tick(), [c, a]);
}

#[test]
fn of_two_urgent_tickets_the_one_marked_first_starts_first() {
    let mut world = World::new("urgent-time");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    set_priority(&world, c, "urgent", Some("marked first"));
    world.clock.advance(Duration::from_secs(1));
    set_priority(&world, b, "urgent", Some("marked second"));
    assert_eq!(world.tick(), [c, b]);
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&a));
}

#[test]
fn a_normal_ticket_blocking_an_urgent_one_starts_before_an_older_normal_one() {
    let world = World::new("urgent-inherit");
    let [old, blocker] = ["old", "blocker"].map(|title| world.ticket(title, TicketKind::Task));
    let target = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "target".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: vec![blocker],
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    set_priority(&world, target, "urgent", Some("main is failing"));
    let ready: Vec<TicketId> = world
        .store
        .ready_list()
        .unwrap()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ready, [blocker, old]);

    // Once the urgent ticket closes, the blocker sorts as normal: by id.
    world.store.close_ticket(target).unwrap();
    let ready: Vec<TicketId> = world
        .store
        .ready_list()
        .unwrap()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ready, [old, blocker]);
}

#[test]
fn a_blocker_of_an_urgent_ticket_takes_the_only_lane_before_an_older_ticket() {
    let mut world = World::with("urgent-lane", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let [old, blocker] = ["old", "blocker"].map(|title| world.ticket(title, TicketKind::Task));
    let target = world.ticket("target", TicketKind::Task);
    world.store.block(target, blocker).unwrap();
    set_priority(&world, target, "urgent", Some("main is failing"));
    assert_eq!(world.tick(), [blocker]);
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&old));
}

#[test]
fn with_one_lane_the_ticket_in_the_earlier_milestone_starts_whatever_the_ids() {
    let mut world = World::with("milestone-lane", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1).replacen(
            "ci_start_minutes = 15\n",
            "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\"]\n",
            1,
        )
    });
    world.pending_ci();
    let later = world.ticket("later", TicketKind::Task);
    let earlier = world.ticket("earlier", TicketKind::Task);
    world.store.set_milestone(later, Some("v2")).unwrap();
    world.store.set_milestone(earlier, Some("v1")).unwrap();
    assert_eq!(world.tick(), [earlier]);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&later)
    );
}

/// D-451-1: with one lane, a `low` ticket in an earlier milestone starts
/// before a `normal` one in a later (milestone rank comes before priority).
#[test]
fn with_one_lane_a_low_ticket_in_an_earlier_milestone_starts_before_a_normal_one_in_a_later() {
    let mut world = World::with("milestone-low", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let normal_later = world.ticket("normal later", TicketKind::Task);
    let low_earlier = world.ticket("low earlier", TicketKind::Task);
    // v1 is named first, so it ranks first.
    world.store.set_milestone(low_earlier, Some("v1")).unwrap();
    world.store.set_milestone(normal_later, Some("v2")).unwrap();
    set_priority(&world, low_earlier, "low", None);
    assert_eq!(world.tick(), [low_earlier]);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&normal_later)
    );
}

/// D-451-1: an urgent ticket in a later milestone starts before a normal
/// one in an earlier; a new rank is read at the next tick and stops no
/// running ticket.
#[test]
fn urgent_goes_before_the_milestone_and_a_new_rank_applies_at_the_next_tick() {
    let mut world = World::with("milestone-rank", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let earlier = world.ticket("earlier", TicketKind::Task);
    let urgent = world.ticket("urgent", TicketKind::Task);
    let later = world.ticket("later", TicketKind::Task);
    world.store.set_milestone(earlier, Some("v1")).unwrap();
    world.store.set_milestone(urgent, Some("v2")).unwrap();
    world.store.set_milestone(later, Some("v2")).unwrap();
    set_priority(&world, urgent, "urgent", Some("a user is down"));
    assert_eq!(world.tick(), [urgent]);
    world
        .store
        .rank_milestone(None, "v2", 1, "surveyor", "v2 ships first")
        .unwrap();
    // The running ticket keeps its lane.
    assert_eq!(world.tick(), []);
    assert!(
        world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&urgent)
    );
    park(&world, urgent, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [later]);
}

#[test]
fn a_low_ticket_starts_only_when_no_other_ticket_of_its_repo_is_ready() {
    // One lane: the normal ticket, which sorts first, takes it.
    let mut world = World::with("low", |text| text.replacen("lanes = 2\n", "lanes = 1\n", 1));
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let normal = world.ticket("normal", TicketKind::Task);
    set_priority(&world, low, "low", None);
    assert_eq!(world.tick(), [normal]);
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&low));
}

#[test]
fn a_low_ticket_takes_a_lane_the_started_normal_ticket_left_free() {
    let mut world = World::new("low-spare");
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let normal = world.ticket("normal", TicketKind::Task);
    set_priority(&world, low, "low", None);
    // Two lanes: the normal ticket started and holds nothing back.
    assert_eq!(world.tick(), [normal, low]);
}

#[test]
fn a_ready_ticket_no_host_can_take_does_not_keep_the_next_from_starting() {
    let mut world = World::new("unplaceable");
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let stuck = world.ticket("stuck", TicketKind::Task);
    let next = world.ticket("next", TicketKind::Task);
    set_priority(&world, low, "low", None);
    set_priority(&world, stuck, "urgent", Some("checks fail on it"));
    // Placed by an earlier pass on a host that has left `[hosts]`.
    let payload = json!({"host": "gone-host"});
    world.store.append_event(stuck, "placed", &payload).unwrap();
    assert_eq!(world.tick(), [next, low]);
    // Nor a low one: it is held back only by a ticket that could start.
    let mut world = World::with("unplaceable-low", |text| {
        text.replacen("lanes = 2\n", "lanes = 3\n", 1)
    });
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let stuck = world.ticket("stuck", TicketKind::Task);
    set_priority(&world, low, "low", None);
    world.store.append_event(stuck, "placed", &payload).unwrap();
    assert_eq!(world.tick(), [low]);
}

#[test]
fn a_running_ticket_is_not_stopped_when_an_urgent_one_becomes_ready() {
    let mut world = World::new("urgent-running");
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    let fix = world.ticket("fix", TicketKind::Task);
    set_priority(&world, fix, "urgent", Some("checks fail on it"));
    world.clock.advance(WAIT);
    // Both keep their lanes and run again; the urgent ticket waits for one.
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert!(
        world
            .store
            .events(a)
            .unwrap()
            .iter()
            .all(|e| e.name != "job.stopped")
    );
}

#[test]
fn a_sweep_keeps_its_repo_to_itself() {
    let mut world = World::new("sweep");
    world.pending_ci();
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    let task = world.ticket("task", TicketKind::Task);
    assert_eq!(world.tick(), [sweep]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&task)
    );
}

#[test]
fn a_sweep_does_not_start_beside_a_lane_in_its_repo() {
    let mut world = World::new("sweep-after");
    world.pending_ci();
    let task = world.ticket("task", TicketKind::Task);
    assert_eq!(world.tick(), [task]);
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    // The task waits on its CI and keeps its lane: the sweep does not start.
    assert_eq!(world.tick(), []);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&sweep)
    );
}
