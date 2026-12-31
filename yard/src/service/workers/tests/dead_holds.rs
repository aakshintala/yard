//! A worker host's dead build holds, freed at a `register` or a heartbeat
//! that names its guards.

use super::*;
use crate::StoreConfig;

/// t-718: yardd starts with a worker host awaited and a claimed hold in its
/// store, claimed long enough ago that a live guard would be listed. The worker's first register cannot name its guards,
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
    // The store's clock reads ten seconds before the listener's, so the holds
    // were claimed longer ago than a listing takes to reach yardd.
    let past = crate::types::Timestamp(crate::ports::job_runner::remote::now_ms() - 10_000);
    let store = Store::open_configured(
        &config,
        Arc::new(crate::ports::clock::fake::FakeClock::new(past)),
    )
    .unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap().key;
    // Ended, so the reserve calls the worker for nothing: this one answers no
    // call, and the reserve would wait out the listener's silence limit.
    let usage = (None, crate::ports::job_runner::Usage::default());
    store.end_job_unfenced(&job, "done", usage).unwrap();
    let hold = |tag: &str, slot: u32, until: i64| crate::store::SlotHold {
        key: format!("{job}{}{tag}", crate::service::slot::MARK),
        host: "lane-host".to_string(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(until),
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    let (dead, live) = (hold("dead", 1, i64::MAX), hold("live", 2, i64::MAX));
    store.keep_slot_hold(&dead).unwrap();
    store.keep_slot_hold(&live).unwrap();
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let listener = Listener {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        shared: shared.clone(),
        silence: SILENCE,
        register_timeout: REGISTER_TIMEOUT,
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
    // The reconnect, past the time a listing takes to reach yardd, names the
    // live guard only.
    let _second = register_with(&addr, Some(vec![live.key.clone()]));
    // The store row goes before the in-memory slot, on the listener's
    // thread, so wait for both rather than read the slots at once.
    wait_until("the dead hold to be freed", || {
        keys(&store) == vec![live.key.clone()]
            && shared.slots("lane-host").number(&dead.key).is_none()
    });
    assert_eq!(shared.slots("lane-host").number(&dead.key), None);
    assert_eq!(shared.slots("lane-host").number(&live.key), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A listening yardd whose store holds one claimed hold of `lane-host` for
/// each of `tags`, ending at `until_ms` (the one tagged `live` never ends),
/// behind a build job that has ended, so the reserve calls the worker for
/// nothing and the connection stays up.
struct Beating {
    dir: PathBuf,
    addr: String,
    store: Store,
    shared: Arc<Shared>,
    config: crate::config::Config,
    holds: Vec<crate::store::SlotHold>,
    id: crate::types::TicketId,
}

impl Beating {
    fn start(name: &str, until_ms: i64, tags: &[&str]) -> Beating {
        let dir = crate::testing::temp_path(name);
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
        let usage = (None, crate::ports::job_runner::Usage::default());
        store.end_job_unfenced(&job, "done", usage).unwrap();
        let holds: Vec<_> = tags
            .iter()
            .zip(1..)
            .map(|(tag, slot)| crate::store::SlotHold {
                key: format!("{job}{}{tag}", crate::service::slot::MARK),
                host: "lane-host".to_string(),
                ticket: Some(id.0),
                repo: "example/widgets".to_string(),
                slot,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: Some(if *tag == "live" { i64::MAX } else { until_ms }),
                claim_by_ms: None,
                guard_pid: None,
                started_ms: None,
            })
            .collect();
        for held in &holds {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Arc::new(Shared::new(1));
        shared.lock().awaiting.insert("lane-host".to_string());
        let listener = Listener {
            config: config.clone().into(),
            yard: PathBuf::from("yard"),
            shared: shared.clone(),
            silence: SILENCE,
            register_timeout: REGISTER_TIMEOUT,
        };
        std::thread::spawn(move || listener.serve(tcp));
        Beating {
            dir,
            addr,
            store,
            shared,
            config,
            holds,
            id,
        }
    }

    /// The key of the hold made for `tag`.
    fn key(&self, tag: usize) -> String {
        self.holds[tag].key.clone()
    }

    /// The keys the store holds for the host.
    fn kept(&self) -> Vec<String> {
        let held = self.store.slot_holds("lane-host").unwrap();
        held.into_iter().map(|hold| hold.key).collect()
    }

    /// Wait until the store holds exactly `keys` and the slots hold none of
    /// `freed`: the sweep drops the row, then frees the slot, and a test that
    /// read the slot between them would see it held.
    fn wait_freed(&self, what: &str, keys: Vec<String>, freed: &[String]) {
        wait_until(what, || {
            self.kept() == keys
                && freed
                    .iter()
                    .all(|key| self.shared.slots("lane-host").number(key).is_none())
        });
    }

    /// Register for `lane-host` naming `guards`, and keep the reader that
    /// took the answer, so no later line is lost to a second reader.
    fn register(&self, guards: Option<Vec<String>>) -> (TcpStream, BufReader<TcpStream>) {
        let mut stream = connect(&self.addr);
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            build: crate::worker::protocol::BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards,
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        stream.write_all(message.line().as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let answer = reply(&mut reader, "answer");
        assert!(answer.contains("registered"), "{answer}");
        (stream, reader)
    }

    /// Wait for the reserve of the host's first register.
    fn reserved(&self) {
        wait_until("the reserve", || self.shared.lock().awaiting.is_empty());
    }
}

impl Drop for Beating {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Send heartbeat `seq` naming `guards` and wait for its ack. yardd acks a
/// heartbeat before it drops holds, and takes lines in order: once a
/// heartbeat is acked, the one before it is done.
fn beat_naming(
    stream: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    seq: u64,
    guards: Option<Vec<String>>,
) {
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
        let line = reply(reader, "heartbeat_ack");
        if line.contains("heartbeat_ack") && line.contains(&want) {
            break;
        }
    }
}

/// t-848: a heartbeat that names the host's guards leaves a hold past its
/// deadline alone, whether or not its guard is named: the gate's expiry asks
/// the worker to kill and set aside, and records the event.
#[test]
fn a_heartbeat_leaves_an_ended_hold_to_the_gates_expiry() {
    let host = Beating::start("listen-beat-dead-hold", 1, &["dead", "live"]);
    let (dead, live) = (host.key(0), host.key(1));
    // The register names no guards: nothing is dropped.
    let (mut stream, mut reader) = host.register(None);
    host.reserved();
    assert_eq!(host.kept(), vec![dead.clone(), live.clone()]);
    // Each heartbeat is acked after the one before it was taken.
    beat_naming(&mut stream, &mut reader, 1, Some(vec![live.clone()]));
    beat_naming(&mut stream, &mut reader, 2, Some(vec![live.clone()]));
    assert_eq!(host.kept(), vec![dead.clone(), live.clone()]);
    assert_eq!(host.shared.slots("lane-host").number(&dead), Some(1));
}

/// t-772: a hold that has not ended, whose guard one heartbeat named and the
/// next does not, is dropped; a heartbeat with no guard list drops nothing,
/// and a hold whose guard is named stays.
#[test]
fn a_heartbeat_frees_an_unended_hold_whose_guard_was_seen_then_gone() {
    let host = Beating::start(
        "listen-beat-gone-hold",
        i64::MAX,
        &["gone", "live", "unseen"],
    );
    let (gone, live, unseen) = (host.key(0), host.key(1), host.key(2));
    let all = vec![gone.clone(), live.clone(), unseen.clone()];
    let (mut stream, mut reader) = host.register(None);
    host.reserved();
    // Neither has ended: naming them both drops nothing.
    beat_naming(
        &mut stream,
        &mut reader,
        1,
        Some(vec![gone.clone(), live.clone()]),
    );
    // A heartbeat that could not list its guards drops nothing, and forgets
    // none it saw.
    beat_naming(&mut stream, &mut reader, 2, None);
    beat_naming(&mut stream, &mut reader, 3, None);
    assert_eq!(host.kept(), all);
    // Seen, then gone: dropped. Never seen and not ended: kept.
    beat_naming(&mut stream, &mut reader, 4, Some(vec![live.clone()]));
    host.wait_freed(
        "the heartbeat to free the gone hold",
        vec![live.clone(), unseen],
        std::slice::from_ref(&gone),
    );
    assert_eq!(host.shared.slots("lane-host").number(&live), Some(2));
}

/// t-772: yardd takes a heartbeat that comes while it cleans a forgotten
/// worktree as it takes one after: a guard it names is remembered, and the
/// next heartbeat, which omits it, frees its hold that has not ended. The
/// reserve of the first register has not run during the cleanup, so the
/// heartbeat drops nothing then.
#[test]
fn a_heartbeat_during_forgotten_worktree_cleanup_is_remembered() {
    let host = Beating::start("listen-beat-cleanup", i64::MAX, &["gone", "live"]);
    let (gone, live) = (host.key(0), host.key(1));
    // `yard host forget` took the ticket from the host.
    let placed = serde_json::json!({"host": "lane-host"});
    host.store.append_event(host.id, "placed", &placed).unwrap();
    let parked = serde_json::json!({
        "step": "wait_ci", "reason": "host_lost", "seen": "", "logs": [],
    });
    host.store.append_event(host.id, "parked", &parked).unwrap();
    let (mut stream, mut reader) = host.register(None);
    // yardd asks for the worktree's removal, and waits on the answer.
    let call = reply(&mut reader, "remove_worktree");
    let value: serde_json::Value = serde_json::from_str(&call).unwrap();
    let id = value["id"].as_u64().unwrap();
    beat_naming(
        &mut stream,
        &mut reader,
        1,
        Some(vec![gone.clone(), live.clone()]),
    );
    let answer = Message::Reply {
        id,
        ok: serde_json::Value::Null,
    };
    stream.write_all(answer.line().as_bytes()).unwrap();
    host.reserved();
    assert_eq!(host.kept(), vec![gone.clone(), live.clone()]);
    beat_naming(&mut stream, &mut reader, 2, Some(vec![live.clone()]));
    host.wait_freed(
        "the heartbeat to free the gone hold",
        vec![live.clone()],
        std::slice::from_ref(&gone),
    );
    assert_eq!(host.shared.slots("lane-host").number(&live), Some(2));
}

/// t-772: a heartbeat during cleanup, on a host whose reserve is not awaited
/// (a reconnect), frees a hold whose guard the register named at that
/// heartbeat.
#[test]
fn a_heartbeat_during_cleanup_frees_a_gone_hold_at_once() {
    let host = Beating::start("listen-beat-cleanup-gone", i64::MAX, &["dead", "live"]);
    let (dead, live) = (host.key(0), host.key(1));
    host.shared.lock().awaiting.clear();
    let placed = serde_json::json!({"host": "lane-host"});
    host.store.append_event(host.id, "placed", &placed).unwrap();
    let parked = serde_json::json!({
        "step": "wait_ci", "reason": "host_lost", "seen": "", "logs": [],
    });
    host.store.append_event(host.id, "parked", &parked).unwrap();
    let (mut stream, mut reader) = host.register(Some(vec![dead.clone(), live.clone()]));
    let call = reply(&mut reader, "remove_worktree");
    let value: serde_json::Value = serde_json::from_str(&call).unwrap();
    let id = value["id"].as_u64().unwrap();
    beat_naming(&mut stream, &mut reader, 1, Some(vec![live.clone()]));
    // The heartbeat is acked before the hold is dropped.
    wait_until("the heartbeat to drop the dead hold", || {
        host.kept() == vec![live.clone()]
    });
    let answer = Message::Reply {
        id,
        ok: serde_json::Value::Null,
    };
    stream.write_all(answer.line().as_bytes()).unwrap();
}

/// t-848: a claimed hold a worker's guard listing could not have named, being
/// claimed a moment before the worker restarted, is judged by a question put
/// after its claim: the guard of the hold the answer names stays, the other
/// hold is freed at once, with no wait for a later listing.
#[test]
fn a_hold_claimed_just_before_a_restart_is_freed_by_asking_the_worker() {
    let host = Beating::start("listen-ask-worker", i64::MAX, &["dead", "live"]);
    let (dead, live) = (host.key(0), host.key(1));
    // The worker restarted and named no guard: both holds are fresh.
    let (mut stream, mut reader) = host.register(Some(Vec::new()));
    host.reserved();
    assert_eq!(host.kept(), vec![dead.clone(), live.clone()]);
    let asking: Vec<_> = host
        .holds
        .iter()
        .map(|hold| {
            let (config, shared, hold) = (host.config.clone(), host.shared.clone(), hold.clone());
            std::thread::spawn(move || {
                crate::service::daemon::drop_if_unlisted(&config, &shared, &hold)
            })
        })
        .collect();
    for _ in &asking {
        let call = reply(&mut reader, "guards call");
        let value: serde_json::Value = serde_json::from_str(&call).unwrap();
        assert!(call.contains("guards"), "{call}");
        let answer = Message::Reply {
            id: value["id"].as_u64().unwrap(),
            ok: serde_json::json!([live.clone()]),
        };
        stream.write_all(answer.line().as_bytes()).unwrap();
    }
    for asked in asking {
        asked.join().unwrap();
    }
    host.wait_freed(
        "the dead hold to be freed",
        vec![live.clone()],
        std::slice::from_ref(&dead),
    );
    assert_eq!(host.shared.slots("lane-host").number(&live), Some(2));
}

/// t-848: a worker that is not connected, or cannot list its guards, leaves
/// every hold: nothing is known of what runs.
#[test]
fn a_worker_that_cannot_say_what_runs_leaves_the_holds_alone() {
    let host = Beating::start("listen-ask-unknown", i64::MAX, &["held"]);
    let hold = host.holds[0].clone();
    let (mut stream, mut reader) = host.register(Some(Vec::new()));
    host.reserved();
    // Not connected: the register's connection is closed first.
    let asked = {
        let (config, shared, hold) = (host.config.clone(), host.shared.clone(), hold.clone());
        std::thread::spawn(move || {
            crate::service::daemon::drop_if_unlisted(&config, &shared, &hold)
        })
    };
    let call = reply(&mut reader, "guards call");
    let value: serde_json::Value = serde_json::from_str(&call).unwrap();
    // A null answer: the worker could not tell.
    let answer = Message::Reply {
        id: value["id"].as_u64().unwrap(),
        ok: serde_json::Value::Null,
    };
    stream.write_all(answer.line().as_bytes()).unwrap();
    asked.join().unwrap();
    assert_eq!(host.kept(), vec![hold.key.clone()]);
    drop((stream, reader));
    wait_until("the connection to drop", || {
        host.shared.workers.get("lane-host").is_none()
    });
    crate::service::daemon::drop_if_unlisted(&host.config, &host.shared, &hold);
    assert_eq!(host.kept(), vec![hold.key]);
}
