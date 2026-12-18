use super::*;

/// The refusal every way a job starts gives a ticket marked `run`.
const RUN_MARKED: &str = "t-2 is marked run: roles work it by hand; clear the mark to start a \
                          job (`yard ticket mark t-2 run --clear`)";

/// parks.md, "Tickets no lane works" (t-378): a ticket marked `run`, whose
/// blocker has closed, is never placed or given a pass, by the dispatcher or
/// by `yard run` and `yard claim`, which write nothing; an unpark records
/// itself and starts nothing; `--clear` puts it back on the ready list.
#[test]
fn a_ticket_marked_run_is_never_placed_or_run_until_the_mark_is_cleared() {
    let mut world = World::new("run-mark");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    world.store.block(b, a).unwrap();

    let marked = world.ask(&["ticket", "mark", "t-2", "run"]);
    assert_eq!(marked.value["name"], "ticket.run_marked");
    assert_eq!(marked.value["payload"]["cleared"], false);
    assert!(marked.text.contains("t-2 marked run by"), "{}", marked.text);
    assert!(world.store.ticket(b).unwrap().run_mark);

    // Its blocker closes; it is still placed nowhere and run by nobody.
    assert_eq!(world.tick(), [a]);
    assert_eq!(
        world.store.ticket(a).unwrap().state,
        yard::store::TicketState::Closed
    );
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, b), None);
    assert!(world.store.ready_list().unwrap().is_empty());

    let show = world.ask(&["ticket", "show", "t-2"]);
    assert_eq!(show.value["run_mark"], true);
    assert!(
        show.text.contains("\nrun: closed by hand, no lane"),
        "{}",
        show.text
    );

    let before = world.store.events(b).unwrap().len();
    for args in [
        &["run", "t-2"][..],
        &["run", "t-2", "--host", "lane-host"],
        &[
            "claim",
            "t-2",
            "--holder",
            "run@lane-host",
            "--lease-secs",
            "60",
        ],
        &["claim", "t-2", "--holder", "someone", "--lease-secs", "60"],
    ] {
        let error = refused(&world, args);
        assert!(error.contains(RUN_MARKED), "{args:?}: {error}");
    }
    assert_eq!(world.store.events(b).unwrap().len(), before);
    assert!(!world.store.is_claimed(b).unwrap());

    // A park, then an unpark: recorded, and nothing starts.
    park(&world, b, "job_failed");
    world.ask(&["unpark", "t-2", "--by", "flywheel", "--why", "go on"]);
    assert_eq!(world.last_event(b), "unparked");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
    assert_eq!(world.last_event(b), "unparked");

    let cleared = world.ask(&["ticket", "mark", "t-2", "run", "--clear"]);
    assert_eq!(cleared.value["payload"]["cleared"], true);
    assert!(!world.store.ticket(b).unwrap().run_mark);
    assert!(
        !world
            .ask(&["ticket", "show", "t-2"])
            .text
            .contains("run: closed by hand")
    );
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b]);
}

/// D-378-1: marking a parked ticket that holds a claim releases its claim
/// and lane in the same write; its park stays open, and its unpark takes no
/// lane, which goes to the next ready ticket.
#[test]
fn marking_a_parked_held_ticket_run_frees_its_lane_and_keeps_its_park() {
    let mut world = World::with("run-mark-held", |text| repo_lanes_of_eight(text, 2));
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    world.ask(&["ticket", "mark", "t-1", "run"]);
    assert!(!world.store.is_claimed(a).unwrap());
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [b]);
    assert!(
        world
            .store
            .parks()
            .unwrap()
            .iter()
            .any(|park| park.ticket == a)
    );

    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
    assert!(!world.store.is_claimed(a).unwrap());
}

/// D-378-1: the mark is refused while a job of the ticket has not ended,
/// naming the job, and writes nothing.
#[test]
fn the_run_mark_is_refused_while_a_job_has_not_ended() {
    let world = World::new("run-mark-job");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let before = world.store.events(a).unwrap().len();
    let error = refused(&world, &["ticket", "mark", "t-1", "run"]);
    assert!(
        error.contains(&format!(
            "t-1 not marked run: job {} has not ended; cancel it first",
            job.id.0
        )),
        "{error}"
    );
    assert!(!world.store.ticket(a).unwrap().run_mark);
    assert_eq!(world.store.events(a).unwrap().len(), before);
}

/// D-378-1: a close pending on a ticket marked `run` does not let `yard run`
/// start its pass: the dispatcher's own close goes on, an explicit run is
/// refused and writes nothing, no wait row included.
#[test]
fn a_pending_close_does_not_let_yard_run_past_the_run_mark() {
    let world = World::new("run-mark-pending-close");
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "run"]);
    world.ask(&["pause"]);
    world.ask(&[
        "ticket", "close", "t-1", "--note", "done", "--by", "surveyor",
    ]);
    let before = world.store.events(a).unwrap().len();
    for args in [&["run", "t-1"][..], &["run", "t-1", "--host", "lane-host"]] {
        let error = refused(&world, args);
        assert!(
            error.contains(&RUN_MARKED.replace("t-2", "t-1")),
            "{args:?}: {error}"
        );
    }
    assert_eq!(world.store.events(a).unwrap().len(), before);
    assert!(world.store.open_wait(a).unwrap().is_none());
    assert!(!world.store.is_claimed(a).unwrap());
}

/// D-378-1: marking a ticket that waits ends its open wait row, which no
/// pass visits again to end.
#[test]
fn marking_a_waiting_ticket_run_ends_its_wait() {
    let mut world = World::new("run-mark-wait");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert!(world.store.open_wait(a).unwrap().is_some());
    world.ask(&["ticket", "mark", "t-1", "run"]);
    assert!(world.store.open_wait(a).unwrap().is_none());
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
    assert!(world.store.open_wait(a).unwrap().is_none());
}

/// parks.md, "Tickets no lane works": `yard ticket close` closes a ticket
/// marked `run` as any other: one never placed closes at once (D-830-1).
#[test]
fn a_ticket_marked_run_closes_by_hand() {
    let mut world = World::new("run-mark-close");
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "run"]);
    let closed = world.ask(&[
        "ticket", "close", "t-1", "--note", "done", "--by", "surveyor",
    ]);
    assert_eq!(closed.text, "t-1 closed");
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.tick(), []);
    assert_eq!(
        world.store.ticket(a).unwrap().state,
        yard::store::TicketState::Closed
    );
}
