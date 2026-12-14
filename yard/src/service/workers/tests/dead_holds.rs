//! A worker host's dead build holds, freed at a `register` or a heartbeat
//! that names its guards.

use super::*;

/// t-718: yardd starts with a worker host awaited and an ended, claimed
/// hold in its store. The worker's first register cannot name its guards,
/// so the hold is kept; a reconnect that names only another guard
/// frees the dead hold from the store and the live slots, and the hold
/// whose guard is named stays.
#[test]
fn a_later_register_frees_a_hold_kept_while_the_guards_were_unknown() {
    let dir = crate::testing::temp_path("listen-dead-hold");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config(&dir, &addr, TOKEN);
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap().key;
    let hold = |tag: &str, slot: u32| crate::store::SlotHold {
        key: format!("{job}{}{tag}", crate::service::slot::MARK),
        host: "lane-host".to_string(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(1),
        claim_by_ms: None,
        guard_pid: None,
    };
    let (dead, live) = (hold("dead", 1), hold("live", 2));
    store.keep_slot_hold(&dead).unwrap();
    store.keep_slot_hold(&live).unwrap();
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let listener = Listener {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        shared: shared.clone(),
        silence: SILENCE,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let keys = |store: &Store| -> Vec<String> {
        let held = store.slot_holds("lane-host").unwrap();
        held.into_iter().map(|hold| hold.key).collect()
    };
    // The first register names no guards: nothing is dropped.
    let first = register_with(&addr, None);
    wait_until("the first reserve", || shared.lock().awaiting.is_empty());
    assert_eq!(keys(&store), vec![dead.key.clone(), live.key.clone()]);
    assert_eq!(shared.slots("lane-host").number(&dead.key), Some(1));
    drop(first);
    wait_until("the connection to drop", || {
        shared.workers.get("lane-host").is_none()
    });
    // The reconnect names the live guard only.
    let _second = register_with(&addr, Some(vec![live.key.clone()]));
    wait_until("the dead hold to be freed", || {
        keys(&store) == vec![live.key.clone()]
    });
    assert_eq!(shared.slots("lane-host").number(&dead.key), None);
    assert_eq!(shared.slots("lane-host").number(&live.key), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

/// t-772: a heartbeat that names the host's guards frees an ended,
/// claimed hold whose guard is not named, with no register; the hold
/// whose guard is named stays. The heartbeat is built as JSON so the test
/// compiles before the message has a `guards` field.
#[test]
fn a_heartbeat_naming_guards_frees_an_ended_hold_whose_guard_is_gone() {
    let dir = crate::testing::temp_path("listen-beat-dead-hold");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config(&dir, &addr, TOKEN);
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap().key;
    // The job has ended, so the reserve calls the worker for nothing: the
    // test answers no call, and the connection stays up.
    let usage = (None, crate::ports::job_runner::Usage::default());
    store.end_job_unfenced(&job, "done", usage).unwrap();
    let hold = |tag: &str, slot: u32| crate::store::SlotHold {
        key: format!("{job}{}{tag}", crate::service::slot::MARK),
        host: "lane-host".to_string(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(1),
        claim_by_ms: None,
        guard_pid: None,
    };
    let (dead, live) = (hold("dead", 1), hold("live", 2));
    store.keep_slot_hold(&dead).unwrap();
    store.keep_slot_hold(&live).unwrap();
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let listener = Listener {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        shared: shared.clone(),
        silence: SILENCE,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let keys = |store: &Store| -> Vec<String> {
        let held = store.slot_holds("lane-host").unwrap();
        held.into_iter().map(|hold| hold.key).collect()
    };
    // The register names no guards: nothing is dropped.
    let mut stream = register_with(&addr, None);
    wait_until("the reserve", || shared.lock().awaiting.is_empty());
    assert_eq!(keys(&store), vec![dead.key.clone(), live.key.clone()]);
    let mut value: serde_json::Value = serde_json::from_str(&beat(1)).unwrap();
    value["guards"] = serde_json::json!([live.key]);
    stream.write_all(format!("{value}\n").as_bytes()).unwrap();
    wait_until("the heartbeat to free the dead hold", || {
        keys(&store) == vec![live.key.clone()]
    });
    assert_eq!(shared.slots("lane-host").number(&dead.key), None);
    assert_eq!(shared.slots("lane-host").number(&live.key), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

/// t-772: a hold that has not ended, whose guard one heartbeat named and
/// the next does not, is dropped; a heartbeat with no guard list drops
/// nothing, and a hold whose guard is named stays.
#[test]
fn a_heartbeat_frees_an_unended_hold_whose_guard_was_seen_then_gone() {
    let dir = crate::testing::temp_path("listen-beat-gone-hold");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config(&dir, &addr, TOKEN);
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap().key;
    // The job has ended, so the reserve calls the worker for nothing: the
    // test answers no call, and the connection stays up.
    let usage = (None, crate::ports::job_runner::Usage::default());
    store.end_job_unfenced(&job, "done", usage).unwrap();
    let hold = |tag: &str, slot: u32| crate::store::SlotHold {
        key: format!("{job}{}{tag}", crate::service::slot::MARK),
        host: "lane-host".to_string(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(i64::MAX),
        claim_by_ms: None,
        guard_pid: None,
    };
    let (gone, live, unseen) = (hold("gone", 1), hold("live", 2), hold("unseen", 3));
    for held in [&gone, &live, &unseen] {
        store.keep_slot_hold(held).unwrap();
    }
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let listener = Listener {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        shared: shared.clone(),
        silence: SILENCE,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let keys = |store: &Store| -> Vec<String> {
        let held = store.slot_holds("lane-host").unwrap();
        held.into_iter().map(|hold| hold.key).collect()
    };
    let all = vec![gone.key.clone(), live.key.clone(), unseen.key.clone()];
    let mut stream = register_with(&addr, None);
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    wait_until("the reserve", || shared.lock().awaiting.is_empty());
    let mut send = |seq: u64, guards: Option<Vec<String>>| {
        let beat = Message::Heartbeat {
            seq,
            running: 0,
            gauges: None,
            guards,
        };
        stream.write_all(beat.line().as_bytes()).unwrap();
        // yardd may send other lines first, such as a cancel.
        let want = format!("\"seq\":{seq}");
        loop {
            let line = reply(&mut reader, "heartbeat_ack");
            if line.contains("heartbeat_ack") && line.contains(&want) {
                break;
            }
        }
    };
    // yardd acks a heartbeat before it drops holds, and takes lines in
    // order: once a heartbeat is acked, the one before it is done.
    // Neither has ended: naming them both drops nothing.
    send(1, Some(vec![gone.key.clone(), live.key.clone()]));
    // A heartbeat that could not list its guards drops nothing, and
    // forgets none it saw.
    send(2, None);
    send(3, None);
    assert_eq!(keys(&store), all);
    // Seen, then gone: dropped. Never seen and not ended: kept.
    send(4, Some(vec![live.key.clone()]));
    wait_until("the heartbeat to free the gone hold", || {
        keys(&store) == vec![live.key.clone(), unseen.key.clone()]
    });
    assert_eq!(shared.slots("lane-host").number(&gone.key), None);
    assert_eq!(shared.slots("lane-host").number(&live.key), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}
