//! The review worker's kept `yard slot run` holds, taken up again at its
//! register.

use super::*;
use crate::StoreConfig;

/// t-797: a `yard slot run` of a review job still runs when yardd
/// restarts; the review worker registers naming its guard, and the slot
/// the hold kept is held again under its number, so no other build is
/// given that directory.
#[test]
fn the_review_worker_s_kept_slot_run_hold_is_restored_when_it_registers() {
    let dir = crate::testing::temp_path("listen-review-run-hold");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let shared = Arc::new(Shared::new(1));
    let listener = Listener {
        config: crate::config::Live::from(config(&dir, &addr, TOKEN)),
        yard: PathBuf::from("yard"),
        shared: shared.clone(),
        silence: SILENCE,
        register_timeout: REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock)).unwrap();
    store.trust_reviews("admin").unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Verify).unwrap();
    store
        .order_review(&job.key, &crate::types::CommitSha("c1".to_string()))
        .unwrap();
    let key = format!("{}.slot.1-1", job.key);
    let hold = crate::store::SlotHold {
        key: key.clone(),
        host: REVIEW_WORKER.to_string(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot: 2,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: None,
        claim_by_ms: None,
        guard_pid: Some(1),
        started_ms: None,
    };
    store.keep_slot_hold(&hold).unwrap();
    let register = Message::Register {
        host: "review".to_string(),
        token: review_token(&dir, &addr),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("review"),
        guards: Some(vec![key.clone()]),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: crate::worker::protocol::Scope { review: true },
    };
    let mut stream = connect(&addr);
    stream.write_all(register.line().as_bytes()).unwrap();
    let line = reply(
        &mut BufReader::new(stream.try_clone().unwrap()),
        "answer to the register",
    );
    assert!(line.contains("registered"), "{line}");
    wait_until("the review worker to be in the table", || {
        shared.workers.get(REVIEW_WORKER).is_some()
    });
    assert_eq!(shared.slots(REVIEW_WORKER).number(&key), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}
