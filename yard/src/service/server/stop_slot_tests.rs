//! A job that has ended in the store holds no slot (worker.md, section 5,
//! D-883-1): `yard job stop` frees what it held, and the sweep frees what any
//! other path left.

use std::time::Duration;

use super::*;
use crate::cli::JobStop;
use crate::conductor::ConductorError;
use crate::ports::PortError;
use crate::ports::job_runner::{JobHandle, JobKind, JobState};
use crate::service::gate::{BuildSlots, JobAsk, Need};
use crate::store::{DecisionKind, Job, REVIEW_WORKER};

/// The config's worker host.
const FAR: &str = "lane-b";

/// A confirmed yardd whose holds are kept in its store, as `yardd` starts.
fn world(name: &str) -> deploy_tests::World {
    let mut world = deploy_tests::world(name);
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let config = world.server.config.get();
    world.server.shared = crate::service::started(&config, &world.store, Vec::new()).unwrap();
    world
}

/// yardd's own host, then the worker host.
fn hosts(world: &deploy_tests::World) -> [String; 2] {
    [
        world.server.config.get().service.host.clone(),
        FAR.to_string(),
    ]
}

fn need(ticket: Option<TicketId>) -> Need {
    Need {
        ticket,
        repo: "example/widgets".into(),
        ..Need::default()
    }
}

/// A new ticket's check, started on `host`, where it holds the only build
/// slot. No pass waits on it.
fn check_on(world: &deploy_tests::World, host: &str) -> (TicketId, Job, Arc<BuildSlots>) {
    let store = &world.store;
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    store
        .append_event(
            ticket,
            crate::dispatcher::PLACED,
            &serde_json::json!({ "host": host }),
        )
        .unwrap();
    let run = store.start_run(ticket, host).unwrap();
    let job = store.new_job(run, ticket, JobKind::Check).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let slots = world.server.shared.slots(host);
    slots.set_cap(1);
    slots
        .take(&job.key, Duration::ZERO, &need(Some(ticket)))
        .unwrap();
    assert!(kept(world, host, &job.key));
    (ticket, job, slots)
}

/// Whether the store keeps a hold of `key` on `host`.
fn kept(world: &deploy_tests::World, host: &str, key: &str) -> bool {
    let holds = world.store.slot_holds(host).unwrap();
    holds.iter().any(|hold| hold.key == key)
}

fn stop(world: &deploy_tests::World, ticket: TicketId) -> Result<Output, Failure> {
    world.send(&["job", "stop", &ticket.to_string(), "--why", "stuck"])
}

/// Send `ticket` back, or on, to `node`.
fn place(world: &deploy_tests::World, ticket: TicketId, node: &str) {
    let kind = DecisionKind::Role;
    let by = Some("flywheel");
    let why = "Fix the head first.";
    let decision = world
        .store
        .record_decision(ticket, kind, why, None, by, None)
        .unwrap()
        .name();
    let ticket = ticket.to_string();
    let args = ["ticket", "place", &ticket, node, "--decision", &decision];
    world
        .send(&[&args[..], &["--by", "flywheel"]].concat())
        .unwrap();
}

/// The check's processes are stopped where they run. One that refuses keeps
/// its row and slot until a stop gets through.
#[test]
fn placing_at_fix_gives_a_running_checks_slot_to_the_waiting_build() {
    let world = world("place-fix-running");
    for host in hosts(&world) {
        let (ticket, job, slots) = check_on(&world, &host);
        let stop = format!("stop {}", job.key);
        let asked = || world.asked_jobs().iter().filter(|a| **a == stop).count();
        std::thread::scope(|scope| {
            let next = scope.spawn(|| slots.take("next", Duration::from_secs(60), &need(None)));
            slots.until_queued(1);
            world.answer_stop(Err(ConductorError::Port(PortError::Failed {
                port: "job_runner",
                message: "no answer".into(),
            })));
            place(&world, ticket, "fix");
            assert_eq!(asked(), 1, "{host}");
            assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
            assert_eq!(slots.number(&job.key), Some(1), "{host}");

            place(&world, ticket, "fix");
            assert_eq!(asked(), 2, "{host}");
            assert_eq!(next.join().unwrap(), Ok(1), "{host}");
        });
        assert_freed(&world, &host, ticket, &job);
        let record = world.store.events(ticket).unwrap();
        let parked = record.iter().any(|event| event.name == "parked");
        assert!(!parked, "{host}");
    }
}

#[test]
fn a_waiting_check_of_a_ticket_placed_at_fix_never_takes_the_slot() {
    let world = world("place-fix-waiting");
    for host in hosts(&world) {
        let (_, holder, slots) = check_on(&world, &host);
        let ticket = crate::store::testing::ticket(&world.store, "two", &[]).id;
        let run = world.store.start_run(ticket, &host).unwrap();
        let waiting = world.store.new_job(run, ticket, JobKind::Check).unwrap();
        std::thread::scope(|scope| {
            let check = scope
                .spawn(|| slots.take(&waiting.key, Duration::from_secs(60), &need(Some(ticket))));
            slots.until_queued(1);
            place(&world, ticket, "fix");
            slots.free_ended(&holder.key);
            assert!(check.join().unwrap().is_err(), "{host}");
        });
        assert_eq!(slots.number(&waiting.key), None, "{host}");
        assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
        let next = slots.take("next", Duration::ZERO, &need(None));
        assert_eq!(next, Ok(1), "{host}");
        slots.free_ended("next");
    }
}

#[test]
fn placing_at_check_keeps_the_running_check() {
    let world = world("place-check-running");
    for host in hosts(&world) {
        let (ticket, job, slots) = check_on(&world, &host);
        place(&world, ticket, "check");
        assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
        assert_eq!(slots.number(&job.key), Some(1), "{host}");
        assert!(kept(&world, &host, &job.key), "{host}");
    }
}

fn gone() -> Result<JobStop, ConductorError> {
    Ok(JobStop::Gone("the host has no such job".into()))
}

/// The job ended lost and, with no sweep, its slot is free and its hold gone.
fn assert_freed(world: &deploy_tests::World, host: &str, ticket: TicketId, job: &Job) {
    let jobs = world.store.jobs(ticket).unwrap();
    let row = jobs.iter().find(|row| row.id == job.id).unwrap();
    assert_eq!(row.state, Some(JobState::Failed), "{host}");
    let slots = world.server.shared.slots(host);
    assert_eq!(slots.number(&job.key), None, "{host}");
    assert!(!kept(world, host, &job.key), "{host}");
}

#[test]
fn a_stop_that_ends_a_check_lost_gives_its_slot_to_the_waiting_build() {
    let world = world("stop-gone-slot");
    for host in hosts(&world) {
        let (ticket, job, slots) = check_on(&world, &host);
        std::thread::scope(|scope| {
            let next = scope.spawn(|| slots.take("next", Duration::from_secs(60), &need(None)));
            slots.until_queued(1);
            world.answer_stop(gone());
            let said = stop(&world, ticket).unwrap();
            assert!(said.text.contains("ended in the store as lost"), "{host}");
            assert_eq!(next.join().unwrap(), Ok(1), "{host}");
        });
        assert_freed(&world, &host, ticket, &job);
    }
}

/// Nothing waits here, so no waiting build's own look frees the slot: the
/// stop does.
#[test]
fn a_stop_that_ends_a_check_lost_frees_its_slot_itself() {
    let world = world("stop-gone-alone");
    for host in hosts(&world) {
        let (ticket, job, slots) = check_on(&world, &host);
        world.answer_stop(gone());
        stop(&world, ticket).unwrap();
        assert_freed(&world, &host, ticket, &job);
        let next = slots.take("next", Duration::ZERO, &need(None));
        assert_eq!(next, Ok(1), "{host}");
    }
}

#[test]
fn a_second_stop_of_a_stopped_check_frees_its_slot() {
    let world = world("stop-twice-slot");
    for host in hosts(&world) {
        let (ticket, job, slots) = check_on(&world, &host);
        stop(&world, ticket).unwrap();
        // Marked stopped but not ended: it may still run.
        assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
        assert_eq!(slots.number(&job.key), Some(1), "{host}");
        assert!(kept(&world, &host, &job.key), "{host}");

        stop(&world, ticket).unwrap();
        assert_freed(&world, &host, ticket, &job);
        let next = slots.take("next", Duration::ZERO, &need(None));
        assert_eq!(next, Ok(1), "{host}");
    }
}

#[test]
fn a_stop_that_fails_leaves_the_slot_held() {
    let world = world("stop-fails-slot");
    for host in hosts(&world) {
        let (ticket, job, slots) = check_on(&world, &host);
        world.answer_stop(Err(ConductorError::Port(PortError::Failed {
            port: "job_runner",
            message: "no answer".into(),
        })));
        let error = stop(&world, ticket).unwrap_err();
        assert!(error.contains("no answer"), "{host}: {error}");
        assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
        // Nor does the net take it.
        slots.sweep_holds_now();
        assert_eq!(slots.number(&job.key), Some(1), "{host}");
        assert!(kept(&world, &host, &job.key), "{host}");
        assert!(slots.take("next", Duration::ZERO, &need(None)).is_err());
    }
}

/// The net: a job ended by a path that freed nothing, holding a build, a job
/// and a test slot.
#[test]
fn the_sweep_frees_every_slot_of_a_job_the_store_has_as_ended() {
    let world = world("sweep-ended-slot");
    let [here, far] = hosts(&world);
    for host in [here.as_str(), far.as_str(), REVIEW_WORKER] {
        let (ticket, job, slots) = check_on(&world, host);
        let ask = JobAsk {
            ticket: Some(ticket),
            repo: "example/widgets".into(),
            fix: false,
        };
        slots.reserve_job(&job.key, None, ask);
        let handle = JobHandle(format!("{}-split", job.key));
        slots.restore_test(&handle, &job.key, 1, need(Some(ticket)));

        slots.sweep_holds_now();
        assert_eq!(slots.number(&job.key), Some(1), "{host}: it still runs");
        assert_eq!(slots.test_number(&job.key), Some(1), "{host}");
        assert_eq!(slots.jobs_in_use(), 1, "{host}");

        let failed = JobState::Failed;
        world
            .store
            .finish_job(job.id, failed, "lost", None)
            .unwrap();
        slots.sweep_holds_now();
        assert_freed(&world, host, ticket, &job);
        assert_eq!(slots.test_number(&job.key), None, "{host}");
        assert_eq!(slots.jobs_in_use(), 0, "{host}");
        let next = slots.take("next", Duration::ZERO, &need(None));
        assert_eq!(next, Ok(1), "{host}");
    }
}

/// The hold a start of yardd finds in the store, with no slot shown for it.
#[test]
fn the_sweep_drops_a_kept_hold_of_an_ended_job_with_no_slot() {
    let world = world("sweep-ended-hold");
    let (ticket, job, _) = check_on(&world, FAR);
    let failed = JobState::Failed;
    world
        .store
        .finish_job(job.id, failed, "lost", None)
        .unwrap();
    let config = world.server.config.get();
    let restarted = crate::service::started(&config, &world.store, Vec::new()).unwrap();
    restarted.slots(FAR).sweep_holds_now();
    assert!(!kept(&world, FAR, &job.key), "{ticket}");
}

#[test]
fn the_sweep_leaves_a_job_being_started_or_stopped_and_one_with_no_record() {
    let world = world("sweep-fenced-slot");
    let (ticket, job, slots) = check_on(&world, FAR);
    let failed = JobState::Failed;
    world
        .store
        .finish_job(job.id, failed, "lost", None)
        .unwrap();
    {
        let _stopping = world.server.shared.starts.stop(ticket);
        slots.sweep_holds_now();
        assert_eq!(slots.number(&job.key), Some(1));
        assert!(kept(&world, FAR, &job.key));
    }
    slots.sweep_holds_now();
    assert_freed(&world, FAR, ticket, &job);

    // A key the store has no job under may be one whose record is on its way.
    slots
        .take("unrecorded", Duration::ZERO, &need(None))
        .unwrap();
    slots.sweep_holds_now();
    assert_eq!(slots.number("unrecorded"), Some(1));
}
