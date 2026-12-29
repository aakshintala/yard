use super::*;
use crate::conductor::OtherHosts;
use crate::ports::clock::SystemClock;

#[test]
fn a_noted_ticket_yields_once_its_job_has_ended_and_is_saved() {
    let dir = crate::testing::temp_path("yields");
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let shared = Shared::new(1);
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let host = serde_json::json!({"host": config.service.host});
    store.append_event(id, dispatcher::PLACED, &host).unwrap();
    shared.lock().yielding.insert(id);
    let others = Others {
        store: &store,
        config: &config,
        live: None,
        shared: &shared,
        held_by: "pass",
        need: &|_| gate::Need::default(),
        ports_of: &|_| unreachable!("yields reaches no host"),
        paused: &|| None,
    };
    let run = store.start_run(id, &config.service.host).unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    assert!(!others.yields(id).unwrap(), "unfinished job");
    store
        .finish_job(job.id, JobState::Succeeded, "", None)
        .unwrap();
    assert!(!others.yields(id).unwrap(), "not saved");
    let saved = serde_json::json!({"commit": "abc", "after_job": job.id.0});
    store
        .append_event(id, crate::store::WIP_SAVED, &saved)
        .unwrap();
    assert!(others.yields(id).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}
