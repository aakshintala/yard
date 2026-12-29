//! Freeing the build slot of a check that ended and no pass reads (t-2753).

use super::gone_close::live_lanes;
use super::*;
use crate::ports::job_runner::{JobHandle, JobKind, JobRunner, JobState};
use crate::service::gate::Need;

#[test]
fn a_tick_frees_the_slot_of_an_ended_unread_check() {
    let (mut config, _dir) = config("ended-check");
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().builds = 1;
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "later", &[]).id;
    // Claimed elsewhere, so the tick starts no pass that would read the check.
    store
        .claim(id, "another", Duration::from_secs(3600))
        .unwrap();
    // A host check: its run is its lane's host, its job is placed on this one.
    let run = store.start_run(id, "lane-of-the-ticket").unwrap();
    let job = store.new_job(run, id, JobKind::Check).unwrap();
    store.set_job_host(job.id, &host).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let files = config.jobs.state.join(&job.key);
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("kind"), "check").unwrap();
    std::fs::write(files.join("lock"), "stopped").unwrap();
    std::fs::write(files.join("exit"), "0").unwrap();

    let handle = JobHandle(job.key.clone());
    let runner = crate::cli::live_job_runner(&config, std::path::Path::new("yard"), None);
    let shared = Arc::new(Shared::new(1));
    let slots = shared.slots(&host);
    slots.set_cap(1);
    slots.reserve(&job.key, Some(&handle));
    let lanes = live_lanes(&config);
    let mut dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();
    let earlier = || slots.take("earlier.check", Duration::ZERO, &Need::default());

    assert!(earlier().is_err(), "the unread check holds the only slot");

    dispatcher.tick().unwrap();
    dispatcher.settle();
    earlier().unwrap();
    // Its result is still there for its ticket's turn.
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    assert_eq!(runner.wait(&handle).unwrap(), JobState::Succeeded);
}
