//! t-888: a stop reads a dead supervisor.

use super::*;
use crate::store::testing::TicketEvents;

#[test]
fn restart_reaps_a_dead_supervisor_with_its_lock_present() {
    use crate::service::{Shared, reserve_unfinished};
    let setup = Setup::new("restart-stale-lock");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &setup.root)
            .unwrap();
    let (store, _) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "restart", &[]).id;
    let host = &config.service.host;
    let run = store.start_run(id, host).unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    let runner = setup.runner();
    runner.start(&job.key, &setup.spec(JobKind::Build)).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, &job.key);
    wait_until("supervisor gone", || runner.supervisor_gone(&job.key));
    assert!(runner.find(&job.key).unwrap().is_some());
    let shared = Shared::new(1);
    reserve_unfinished(&store, &config, host, &shared, &runner, None, Some(&[])).unwrap();
    assert_eq!(
        store.jobs(id).unwrap()[0].log.as_deref(),
        Some(crate::store::LOST_UNREAD)
    );
    assert_eq!(shared.slots(host).in_use(), 0);
}

/// t-888: a first stop finds a job whose supervisor died with no `exit` (its
/// lock kept) gone, so it ends lost; a live supervisor, or one that wrote
/// `exit`, is not.
#[test]
fn a_stale_lock_with_no_exit_reads_as_a_gone_supervisor() {
    let setup = Setup::new("supervisor-gone");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    assert!(!runner.supervisor_gone(key), "a live supervisor");
    kill_supervisor(&setup, key);
    let until = Instant::now() + Duration::from_secs(10);
    while !runner.supervisor_gone(key) {
        assert!(Instant::now() < until, "never read as gone");
        thread::sleep(Duration::from_millis(50));
    }
    fs::write(setup.root.join(format!("state/{key}/exit")), "done").unwrap();
    assert!(!runner.supervisor_gone(key), "an exit was written");
    assert!(!runner.supervisor_gone("t-9-build-1-1"), "no such job");
}

/// t-888: the kind of a job whose dir is gone reads as none, so a stop that
/// finds the dir gone under the read of its kind has nothing left to stop.
#[test]
fn the_kind_of_a_job_whose_dir_is_gone_reads_as_none() {
    let setup = Setup::new("kind-gone");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-4-build-1-1";
    let runner = setup.runner();
    runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    assert_eq!(runner.kind_if_present(key).unwrap(), Some(JobKind::Build));
    kill_supervisor(&setup, key);
    fs::remove_dir_all(setup.root.join(format!("state/{key}"))).unwrap();
    assert_eq!(runner.kind_if_present(key).unwrap(), None);
    runner.stop(key).unwrap();
}

/// t-888: a job `yard job stop` recorded stopped whose dir was then removed
/// on its host, run through the live runner and a store: the tick's stop
/// ends it lost, and nothing is left to retry.
#[test]
fn a_recorded_stopped_job_whose_dir_was_removed_ends_lost_through_the_live_runner() {
    use crate::cli::{JobStop, stop_jobs as stop_jobs_cli};
    use crate::service::{Shared, stop_jobs};
    use crate::store::{NewTicket, Store};
    use crate::types::{Tier, Timestamp};
    let setup = Setup::new("dir-removed");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::in_memory(clock).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Add the widget".to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let runner = setup.runner();
    runner.start(&job.key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, &job.key);
    fs::remove_dir_all(setup.root.join(format!("state/{}", job.key))).unwrap();
    // The host's side of `yard job stop`, as `LiveLanes::stop_job` asks it.
    let stop = |key: &str| {
        let gone = runner.find(key)?.is_none() || runner.supervisor_gone(key);
        runner.stop(key)?;
        Ok(match gone {
            true => JobStop::Gone("the host has no such job".to_string()),
            false => JobStop::Stopped,
        })
    };
    let stopped = |why: &str| {
        let by = Some("role".to_string());
        stop_jobs_cli(&store, ticket, &by, why, Default::default(), None, &stop).unwrap()
    };

    stopped("lost in the restart");
    // The first stop ended the job lost; a second is a no-op.
    assert!(store.unfinished_jobs(ticket).unwrap().is_empty());
    let ended = store.jobs(ticket).unwrap();
    assert_eq!(
        ended[0].log.as_deref().unwrap().split(':').next(),
        Some("lost")
    );
    stopped("again");
    assert_eq!(
        store
            .events(ticket)
            .unwrap()
            .iter()
            .filter(|e| e.name == "job.stopped")
            .count(),
        1
    );

    // A stop yardd still holds for it ends at the next tick and frees it.
    let shared = Shared::new(4);
    shared.lock().unstopped.insert(job.key.clone(), ticket);
    stop_jobs(
        &store,
        "lane-host",
        &shared,
        &runner,
        ticket,
        Some(std::slice::from_ref(&job.key)),
    )
    .unwrap();
    assert!(shared.lock().unstopped.is_empty());
}
