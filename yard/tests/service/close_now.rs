//! `yard ticket close` (D-830-1): a ticket with no worktree and no running
//! job closes in the command; one with a worktree closes on yardd's next
//! pass, lane or no lane; one with a job running closes when the job ends.

use super::*;
use yard::store::TicketState;

/// The `close.requested` of `ticket` names `by` and `reason`.
fn requested_by(world: &World, ticket: TicketId, by: &str, reason: &str) {
    let events = world.store.events(ticket).unwrap();
    let request = events
        .iter()
        .find(|event| event.name == "close.requested")
        .unwrap();
    assert_eq!(request.payload, json!({"reason": reason, "by": by}));
}

/// A waiting ticket never placed closes in the command, with every lane
/// full: it prints "t-N closed" and records the closer and the note.
#[test]
fn a_waiting_ticket_with_no_worktree_closes_at_once() {
    let mut world = World::with("close-waiting", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert!(
        world.store.open_wait(b).unwrap().is_some(),
        "b waits for a lane"
    );

    let closed = world.ask(&[
        "ticket", "close", "t-2", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(closed.text, "t-2 closed");
    assert_eq!(world.last_event(b), "after_merge.done");
    assert_eq!(world.store.ticket(b).unwrap().state, TicketState::Closed);
    assert!(world.store.open_wait(b).unwrap().is_none());
    requested_by(&world, b, "surveyor", "dup");
    world.clock.advance(WAIT);
    assert!(!world.tick().contains(&b));
}

/// Park `a` at its check with a worktree, then fill both lanes of
/// `lane-host` with tickets waiting on CI, and a third waits for a lane.
fn parked_with_lanes_full(name: &str) -> (World, TicketId) {
    let mut world = World::new(name);
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");
    world.pending_ci();
    let [b, c, d] = ["b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
    assert!(
        world.store.open_wait(d).unwrap().is_some(),
        "d waits for a lane"
    );
    (world, a)
}

/// A parked ticket with a worktree, every lane full, closes on yardd's next
/// pass, its work pushed to the closed ref.
#[test]
fn a_parked_ticket_with_a_worktree_closes_on_the_next_pass_with_every_lane_full() {
    let (mut world, a) = parked_with_lanes_full("close-parked");

    let asked = world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(
        asked.text,
        "t-1 close requested; yardd's next pass closes it"
    );
    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Open);
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&a));
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Closed);
    assert!(world.lanes.git.lock().unwrap().closed(a).is_some());
    requested_by(&world, a, "surveyor", "dup");
}

/// t-895: a ticket parked at its check with its PR open, then asked to
/// close, is closed by the dispatcher's next tick: the PR is closed, the
/// ticket is closed, and no job starts and main is not merged in, though a
/// merge of main would conflict.
#[test]
fn a_parked_ticket_with_an_open_pr_closes_on_the_next_tick_with_no_job() {
    let mut world = World::new("close-parked-pr");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "open_pr.done");
    // Three errors in a row park it at wait_ci, its PR open.
    world.lanes.errors.store(3, Ordering::SeqCst);
    for _ in 0..3 {
        world.clock.advance(WAIT);
        assert_eq!(world.tick(), [a]);
    }
    assert_eq!(world.last_event(a), "parked");
    let jobs_before = world.lanes.jobs.lock().unwrap().started().len();
    let events_before = world.store.events(a).unwrap().len();
    {
        use yard::ports::git::MergeMain;
        let git = world.lanes.git.lock().unwrap();
        git.set_merge_main(MergeMain::Conflict {
            main: yard::types::CommitSha("main1".to_string()),
            paths: vec!["src/lib.rs".to_string()],
        });
    }

    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&a));

    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Closed);
    assert_eq!(
        world.lanes.jobs.lock().unwrap().started().len(),
        jobs_before
    );
    let events = world.store.events(a).unwrap();
    let names: Vec<_> = events[events_before..]
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    assert!(names.contains(&"after_merge.pr_closed"), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("merge")), "{names:?}");
}

/// A save that fails leaves the ticket open and parks it `job_failed` for
/// the closer.
#[test]
fn a_failed_save_leaves_the_ticket_open_and_parked_job_failed() {
    let (mut world, a) = parked_with_lanes_full("close-save-fails");
    world.lanes.git.lock().unwrap().fail_next_save();

    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&a));

    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Open);
    let events = world.store.events(a).unwrap();
    let parked = events.last().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["reason"], "job_failed");
    assert_eq!(parked.payload["for"], "surveyor");
    assert!(world.lanes.git.lock().unwrap().closed(a).is_none());
}

/// A ticket with a job running defers its close to the job's end.
#[test]
fn a_ticket_with_a_running_job_only_requests_the_close() {
    let world = World::new("close-running");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let mut world = world;

    let asked = world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(
        asked.text,
        "t-1 close requested; yardd's next pass closes it"
    );
    assert_eq!(world.last_event(a), "close.requested");
    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Open);

    // The command did not close it: the job is still unfinished and the
    // request stands. The pass that carries it out stops that job first
    // (`job.stopped`, "ticket closed") and then closes. The pass lock keeps
    // that pass off while the ticket's own pass runs; the fakes run no
    // such pass, so the next tick is the job's end here.
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&a));
    assert!(world.store.unfinished_jobs(a).unwrap().is_empty());
    let events = world.store.events(a).unwrap();
    let stopped = events.iter().position(|e| e.name == "job.stopped").unwrap();
    assert_eq!(events[stopped].payload["why"], "ticket closed");
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Closed);
    let _ = job;
}

/// With the service host down and no other host listing the repo, a close
/// waits; once another connected host lists the repo it is carried out there.
#[test]
fn a_close_with_the_service_host_down_waits_for_a_connected_host_that_lists_the_repo() {
    let mut world = hosts::two_hosts("close-fallback", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .request_close(
            a,
            "close.requested",
            &json!({"reason": "dup", "by": "surveyor"}),
        )
        .unwrap();

    world.tick();
    assert_eq!(world.last_event(a), "close.requested");
    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Open);

    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, false);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.store.ticket(a).unwrap().state, TicketState::Closed);
}

/// Requests written before D-830-1, on tickets never placed and with every
/// host taking only marked tickets, close on the first pass after the
/// deploy with no new command.
#[test]
fn close_requests_pending_at_the_deploy_close_on_the_first_pass() {
    let mut world = hosts::two_hosts("close-pending", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let tickets = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    let request = json!({"reason": "dup", "by": "surveyor"});
    for ticket in tickets {
        world
            .store
            .request_close(ticket, "close.requested", &request)
            .unwrap();
    }

    world.tick();

    for ticket in tickets {
        assert_eq!(world.last_event(ticket), "after_merge.done", "{ticket}");
        assert_eq!(
            world.store.ticket(ticket).unwrap().state,
            TicketState::Closed
        );
    }
}
