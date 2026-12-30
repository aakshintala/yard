//! A role's own `yard job stop` or `yard lane stop` starts no run of it
//! (`docs/design/parks.md`, section 2).

use crate::StoreConfig;
use std::time::Duration;

use super::*;
use crate::conductor::ParkReason;
use crate::dispatcher::park_here;
use crate::ports::job_runner::JobKind;

/// Whether the park one stop of a ticket makes starts a run of `surveyor`,
/// which takes a stopped park. `by` stops it with `yard <what> stop`.
fn starts_a_run(what: &str, by: &str) -> bool {
    let mut world = deploy_tests::world(&format!("own-stop-{what}-{by}"));
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let mut config = (*world.server.config.get()).clone();
    let role: crate::config::Role = toml::from_str(
        "parks = [\"stopped\"]\ncharter = \"charter.md\"\n\
         model = { model = \"model-a\", family = \"family-a\" }\n",
    )
    .unwrap();
    config
        .roles
        .get_or_insert_default()
        .insert("surveyor".to_string(), role);
    world.server.config = config.into();

    let store = &world.store;
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    let run = store.start_run(ticket, "test-host").unwrap();
    store.new_job(run, ticket, JobKind::Build).unwrap();
    store
        .claim(ticket, "lane", Duration::from_secs(60))
        .unwrap();
    let id = ticket.to_string();
    // On the socket the owner stops as admin; the console's press is the
    // store test's `owner` case.
    let caller = match by {
        "admin" => actor::Actor::Admin,
        role => actor::Actor::Identity(format!("role:{role}")),
    };
    world
        .send_as(caller, &[what, "stop", &id, "--why", "enough"])
        .unwrap();
    let routed =
        Store::open_configured(&world.server.config.get(), world.server.clock.clone()).unwrap();
    // `yard job stop` leaves the park to the ticket's pass.
    if what == "job" {
        park_here(&routed, ticket, ParkReason::Stopped, "stopped".to_string()).unwrap();
    }
    let parked = routed.events(ticket).unwrap().pop().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["for"], "surveyor");
    assert_eq!(parked.payload["stopped_by"], by);
    let runs = routed.activations(Some("surveyor"), None).unwrap();
    runs.iter().any(|run| run.ticket == Some(ticket))
}

#[test]
fn a_takers_own_stop_starts_no_run_by_either_command() {
    for what in ["job", "lane"] {
        assert!(!starts_a_run(what, "surveyor"), "{what} stop");
    }
}

#[test]
fn another_roles_stop_and_the_owners_start_the_taker_by_either_command() {
    for what in ["job", "lane"] {
        for by in ["flywheel", "admin"] {
            assert!(starts_a_run(what, by), "{what} stop by {by}");
        }
    }
}

/// A check queued for a build slot stops waiting when `yard job stop` stops
/// it, while every build slot is still full (t-1533).
#[test]
fn a_job_stop_ends_the_wait_of_a_check_queued_for_a_build_slot() {
    use crate::ports::job_runner::{JobRunner, JobSpec, fake::FakeJobRunner};

    let world = deploy_tests::world("queued-stop");
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let config = world.server.config.get();
    let slots = world.server.shared.slots(&config.service.host);
    // The one build slot is another job's.
    slots.reserve("other", None);
    let store = &world.store;
    let id = crate::store::testing::ticket(store, "one", &[]).id;
    let lease = Duration::from_secs(3600);
    store.claim(id, "lane", lease).unwrap();
    let run = store.start_run(id, &config.service.host).unwrap();
    let key = store.new_job(run, id, JobKind::Check).unwrap().key;

    let (ended, wait) = std::sync::mpsc::channel();
    let shared = world.server.shared.clone();
    let clock = world.server.clock.clone();
    let queued = std::thread::spawn(move || {
        let store = Store::open(&config.database, clock).unwrap();
        let slots = shared.slots(&config.service.host);
        let jobs = FakeJobRunner::new();
        let gate = crate::service::gate::Gated {
            jobs: &jobs,
            slots: &slots,
            review_slots: None,
            starts: &shared.starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| crate::service::gate::Need::default(),
            store: &store,
            holder: "lane",
            lease,
            // Bounded, so that this test ends when the stop does not end it.
            queue: Duration::from_secs(20),
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
            host_check: None,
            remote: None,
            paused: &|| None,
        };
        let spec = JobSpec {
            edit: false,
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: id,
            ticket_kind: crate::store::TicketKind::Task,
            kind: JobKind::Check,
            worktree: "w".into(),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: crate::types::Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        let started = gate.start(&key, &spec);
        ended.send(format!("{started:?}")).unwrap();
    });
    let slots = world
        .server
        .shared
        .slots(&world.server.config.get().service.host);
    slots.until_queued(1);

    world
        .send(&["job", "stop", &id.to_string(), "--why", "enough"])
        .unwrap();
    let while_full = wait.recv_timeout(Duration::from_secs(5));
    // Free the slot before asserting, so that the thread ends either way.
    slots.free_key("other");
    let after_free = while_full.clone().or_else(|_| wait.recv());
    queued.join().unwrap();
    assert!(
        while_full.is_ok(),
        "5 s after `yard job stop` the check still waited for the build slot; \
         once the slot was freed its start answered {after_free:?}"
    );
}

#[test]
fn an_already_ended_stopped_check_leaves_the_slot_queue() {
    let world = deploy_tests::world("ended-queued-stop");
    let store = &world.store;
    let host = world.server.config.get().service.host.clone();
    let slots = world.server.shared.slots(&host);
    slots.reserve("other", None);
    let id = crate::store::testing::ticket(store, "one", &[]).id;
    let run = store.start_run(id, &host).unwrap();
    let job = store.new_job(run, id, JobKind::Check).unwrap();
    let key = job.key.clone();
    let taking = {
        let slots = slots.clone();
        std::thread::spawn(move || slots.take(&key, Duration::from_secs(10), &Default::default()))
    };
    slots.until_queued(1);
    store
        .append_event(id, "job.stopped", &serde_json::json!({"job": job.id.0}))
        .unwrap();
    store
        .end_job_unfenced(&job.key, "stopped", (None, Default::default()))
        .unwrap();
    crate::service::pass::dequeue_stopped(store, &world.server.shared, id).unwrap();
    let (send, recv) = std::sync::mpsc::channel();
    let joined = std::thread::spawn(move || {
        send.send(taking.join().unwrap()).unwrap();
    });
    let result = recv.recv_timeout(Duration::from_secs(2));
    slots.free_key("other");
    joined.join().unwrap();
    assert!(
        matches!(result, Ok(Err(crate::service::gate::HeldBack::Stopped))),
        "{result:?}"
    );
}

/// A check a pass queued for a build slot, stopped by `yard job stop`, ends
/// and its ticket parks `stopped` while every build slot is still full, and
/// its key is never given a slot after that (t-1533).
#[test]
fn a_job_stop_of_a_queued_check_ends_it_and_parks_its_ticket() {
    use crate::ports::job_runner::fake::FakeJobRunner;

    let world = deploy_tests::world("queued-stop-pass");
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let config = world.server.config.get();
    let host = config.service.host.clone();
    let slots = world.server.shared.slots(&host);
    // The one build slot is another job's.
    slots.reserve("other", None);
    let store = &world.store;
    let id = crate::store::testing::ticket(store, "one", &[]).id;
    store
        .append_event(
            id,
            "build.done",
            &serde_json::json!({"job": 1, "commit": "abc"}),
        )
        .unwrap();

    let (ended, wait) = std::sync::mpsc::channel();
    let shared = world.server.shared.clone();
    let clock = world.server.clock.clone();
    let passing = std::thread::spawn({
        let config = config.clone();
        move || {
            let store = Store::open(&config.database, clock).unwrap();
            let ports = crate::service::Ports {
                store: &store,
                code_host: &crate::ports::github::fake::FakeCodeHost::new(),
                jobs: &FakeJobRunner::new(),
                git: &crate::ports::git::fake::FakeGit::new(),
            };
            let report =
                crate::service::run_pass(ports, &config, &shared, &config.service.host, id);
            ended.send(format!("{report:?}")).unwrap();
        }
    });
    // A pass that ends before it queues would leave the wait below forever.
    if let Ok(report) = wait.recv_timeout(Duration::from_secs(1)) {
        panic!("the pass ended with no check queued: {report}");
    }
    slots.until_queued(1);
    let job = store.unfinished_jobs(id).unwrap().remove(0);
    assert_eq!(job.kind, JobKind::Check);

    world
        .send(&["job", "stop", &id.to_string(), "--why", "enough"])
        .unwrap();
    let report = wait.recv_timeout(Duration::from_secs(5));
    // Read while the slot is still taken; free it before asserting, so that
    // the pass ends either way.
    let ended = store.jobs(id).unwrap();
    let events = store.events(id).unwrap();
    let in_use = slots.in_use();
    let need = crate::service::gate::Need::default();
    let again = slots.take(&job.key, Duration::ZERO, &need);
    slots.free_key("other");
    passing.join().unwrap();

    assert!(report.is_ok(), "the pass still waited for the build slot");
    let check = ended.iter().find(|row| row.key == job.key).unwrap();
    assert!(check.state.is_some(), "{check:?}");
    assert_eq!(in_use, 1, "only the other job's slot");
    let parked = events.iter().rfind(|event| event.name == "parked");
    let parked = parked.unwrap_or_else(|| panic!("no park: {report:?}"));
    assert_eq!(parked.payload["reason"], "stopped");
    assert!(events.iter().all(|event| event.name != "check.started"));
    assert_eq!(again, Err(crate::service::gate::HeldBack::Stopped));
}
