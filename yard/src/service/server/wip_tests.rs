//! Status work-in-progress reporting and its live setting.

use super::*;
use crate::StoreConfig;
use crate::config::Config;
use crate::ports::clock::{Clock, fake::FakeClock};
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::store::testing::new_ticket;
use crate::types::Timestamp;

#[test]
fn status_counts_started_unparked_work_and_reads_the_live_global_limit() {
    let dir = crate::testing::TempDir::new("status", "work-in-progress");
    let raw = crate::config::testing::full("yard.db");
    let config = Config::parse(&raw, dir.path()).unwrap();
    assert!(Config::parse(&format!("started_limit = 0\n{raw}"), dir.path()).is_err());
    assert_eq!(
        Config::parse(&format!("started_limit = 3\n{raw}"), dir.path())
            .unwrap()
            .started_limit,
        Some(3)
    );
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let shared = Shared::new(1);
    let create = |repo: &str| {
        let mut new = new_ticket("work", &[]);
        new.repo = repo.into();
        store.new_ticket(&new).unwrap().id
    };
    let start = |id| {
        let run = store.start_run(id, "box").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        store.set_job_handle(job.id, "handle").unwrap();
    };
    let a = create("example/widgets");
    let b = create("example/other");
    let unstarted = create("example/widgets");
    let run = store.start_run(unstarted, "box").unwrap();
    store.new_job(run, unstarted, JobKind::Build).unwrap();
    let prefix_only = create("example/widgets");
    let run = store.start_run(prefix_only, "box").unwrap();
    let job = store.new_job(run, prefix_only, JobKind::Build).unwrap();
    // Older records can have the prefix without the newer reason marker.
    store
        .finish_job_using(
            job.id,
            JobState::Failed,
            "not started: no slot",
            None,
            &Usage {
                failure: Some("other".into()),
                ..Usage::default()
            },
        )
        .unwrap();
    let reason_only = create("example/widgets");
    let run = store.start_run(reason_only, "box").unwrap();
    let job = store.new_job(run, reason_only, JobKind::Build).unwrap();
    store
        .finish_job_using(
            job.id,
            JobState::Failed,
            "runner unavailable",
            None,
            &Usage {
                failure: Some("not started".into()),
                ..Usage::default()
            },
        )
        .unwrap();
    let finished = create("example/widgets");
    let run = store.start_run(finished, "box").unwrap();
    let job = store.new_job(run, finished, JobKind::Build).unwrap();
    store
        .finish_job(job.id, JobState::Succeeded, "completed", None)
        .unwrap();
    start(a);
    start(b);
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(
        value["work_in_progress"],
        json!({"total": 3, "limit": null, "repos": {"example/widgets": 2, "example/other": 1}})
    );
    assert!(text.contains("work in progress: 3, limit unset"));
    assert!(
        crate::settings::set(&config, &store, "started_limit", Some("0"), "admin", "test").is_err()
    );
    crate::settings::set(&config, &store, "started_limit", Some("7"), "admin", "test").unwrap();
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["limit"],
        7
    );
    store
        .append_event(
            a,
            "parked",
            &json!({"step":"build", "reason":"ci_failed", "seen":"failure", "logs":[]}),
        )
        .unwrap();
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["total"],
        2
    );
    store
        .append_event(a, "unparked", &json!({"by":"admin"}))
        .unwrap();
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["total"],
        3
    );
    store.append_event(b, "merge.done", &json!({})).unwrap();
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["total"],
        2
    );
    store.close_ticket(a).unwrap();
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["total"],
        1
    );
    store.close_ticket(b).unwrap();
    assert!(store.reopen_sighted(a, "test", finished).unwrap());
    assert!(store.reopen_sighted(b, "test", finished).unwrap());
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["total"],
        1,
        "old runs do not count after reopening"
    );
    start(a);
    start(b);
    assert_eq!(
        status(&config, &clock, &shared).unwrap().0["work_in_progress"]["total"],
        3,
        "new runs count even after an earlier merge"
    );
    crate::settings::set(&config, &store, "started_limit", None, "admin", "test").unwrap();
    assert!(status(&config, &clock, &shared).unwrap().0["work_in_progress"]["limit"].is_null());
}
