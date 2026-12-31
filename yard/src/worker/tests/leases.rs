//! Capacity, heartbeats, leases, guards and cleanup of forgotten worktrees.

use super::*;

#[test]
fn capacity_follows_registered_and_a_reread_sends_the_new_ceiling() {
    let dir = temp_dir("capacity");
    let shared = Arc::new(Shared::new(1));
    let (_, addr) = listen(&dir, shared.clone());
    let mut config = worker_config(&dir, &addr, RIGHT);
    config.lanes = Some(1);
    fs::create_dir_all(config.clones.join("example/widgets/.git")).unwrap();
    fs::create_dir_all(config.clones.join("example/gadgets/.git")).unwrap();
    // An empty dir and a non-git dir are not clones, so not served.
    fs::create_dir_all(config.clones.join("example/empty")).unwrap();
    fs::create_dir_all(config.clones.join("example/leftover/src")).unwrap();
    // The file a `SIGHUP` rereads: the same config with another ceiling.
    let file = dir.join("worker.toml");
    let text = |lanes: u32| {
        format!(
            "yardd = {:?}\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\nworktrees = {:?}\nlanes = {lanes}\n",
            config.yardd,
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
        )
    };
    let mut worker = Worker::new(config.clone()).unwrap();
    worker.path = Some(file.clone());
    let worker = Arc::new(worker);
    let serving = worker.clone();
    serve_in_thread(serving);
    let capacity = || shared.workers.get("lane-host").and_then(|c| c.capacity());
    wait_until("the capacity", || capacity().is_some());
    let sent = capacity().unwrap();
    assert_eq!((sent.lanes, sent.builds), (Some(1), None));
    assert_eq!(sent.repos, ["example/gadgets", "example/widgets"]);

    fs::write(&file, text(3)).unwrap();
    worker.hup.store(true, Ordering::SeqCst);
    wait_until("the new capacity", || {
        capacity().is_some_and(|c| c.lanes == Some(3))
    });
    let _ = fs::remove_dir_all(&dir);
}

/// On the box the clones belong to the runner's user and the worker cannot
/// read them: the repos in `capacity` are the runner's list, not a scan the
/// worker makes of its own `clones` path.
#[test]
fn capacity_lists_the_clones_the_runner_has_not_ones_the_worker_can_read() {
    let dir = temp_dir("capacity-runner");
    let shared = Arc::new(Shared::new(1));
    let (_, addr) = listen(&dir, shared.clone());
    let config = worker_config(&dir, &addr, RIGHT);
    // The runner's clones are elsewhere than the path the worker sees.
    let mut seen_by_runner = config.clone();
    seen_by_runner.clones = dir.join("lane-side/clones");
    fs::create_dir_all(seen_by_runner.clones.join("example/widgets/.git")).unwrap();
    assert!(!config.clones.exists());
    runner_for(&seen_by_runner);

    let worker = Arc::new(Worker::new(config).unwrap());
    let serving = worker.clone();
    serve_in_thread(serving);
    wait_until("the capacity", || {
        shared
            .workers
            .get("lane-host")
            .and_then(|c| c.capacity())
            .is_some_and(|c| c.repos == ["example/widgets"])
    });
}

#[test]
fn a_sighup_while_disconnected_is_applied_before_the_next_connection_sends_capacity() {
    let dir = temp_dir("hup-offline");
    let mut config = worker_config(&dir, "unused", RIGHT);
    config.lanes = Some(1);
    let file = dir.join("worker.toml");
    fs::write(
        &file,
        format!(
            "yardd = \"unused\"\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\n\
             worktrees = {:?}\nlanes = 3\nbuilds = 0\n",
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
        ),
    )
    .unwrap();
    // One connection, dropped; a `SIGHUP` while none is live; a reconnect.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    config.yardd = listener.local_addr().unwrap().to_string();
    let mut worker = Worker::new(config).unwrap();
    worker.path = Some(file.clone());
    let worker = Arc::new(worker);
    let connect = || {
        let serving = worker.clone();
        serve_in_thread_ok(serving)
    };
    let thread = connect();
    FakeYardd::accept(&listener).drop_connection();
    thread.join().unwrap();
    worker.hup.store(true, Ordering::SeqCst);
    let thread = connect();
    let mut yardd = FakeYardd::accept(&listener);
    // The reconnect's first frame other than a heartbeat carries the reread
    // ceiling. The first heartbeat goes out as the connection opens, so it
    // may come before or after the capacity; a capacity sent before the
    // `SIGHUP` is applied still carries the old ceiling and fails below.
    let first = loop {
        match read(&mut yardd.reader).unwrap().unwrap() {
            Message::Heartbeat { .. } => continue,
            other => break other,
        }
    };
    assert!(
        matches!(
            first,
            Message::Capacity {
                lanes: Some(3),
                builds: Some(0),
                ..
            }
        ),
        "{first:?}"
    );
    yardd.drop_connection();
    thread.join().unwrap();

    // yardd applies a lowered builds ceiling to its slots at once, not at
    // the next tick.
    let shared = Arc::new(Shared::new(1));
    let (_, addr) = listen(&dir, shared.clone());
    let mut config = worker.config.clone();
    (config.yardd, config.builds) = (addr, Some(0));
    let worker = Arc::new(Worker::new(config).unwrap());
    serve_in_thread(worker);
    wait_until("the slot cap", || shared.slots("lane-host").cap() == 0);
    let _ = fs::remove_dir_all(&dir);
}

/// worker.md section 6c: the worker tells yardd its `test_threads` in its
/// `capacity`, so `yard status` can show it beside the host's ceilings.
#[test]
fn the_workers_capacity_carries_its_test_threads() {
    let dir = temp_dir("capacity-test-threads");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    config.test_threads = 2;
    let worker = Arc::new(Worker::new(config).unwrap());
    let serving = worker.clone();
    serve_in_thread(serving);
    let (mut yardd, _) = accept_with(&listener, 7200, Vec::new());
    let sent = yardd.until("the worker's capacity", |line| match line {
        Message::Capacity { test_threads, .. } => Some(test_threads),
        _ => None,
    });
    assert_eq!(sent, Some(2));
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// D-1254-1: the worker's `capacity` says whether its runner runs jobs as
/// another user (`split`), which a stop while the host is down reads: false
/// on a one-user host, true once the runner is another user.
#[test]
fn the_workers_capacity_says_whether_its_runner_is_another_user() {
    for split in [false, true] {
        let dir = temp_dir("capacity-split");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
        worker.pretend_split.store(split, Ordering::SeqCst);
        serve_in_thread(worker.clone());
        let (mut yardd, _) = accept_with(&listener, 7200, Vec::new());
        let sent = yardd.until("the worker's capacity", |line| match line {
            Message::Capacity { split, .. } => Some(split),
            _ => None,
        });
        assert_eq!(sent, split);
        yardd.drop_connection();
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_worker_starts_on_git_2_40_or_later_and_refuses_an_older_one() {
    assert!(git_new_enough("git version 2.40.0\n").is_ok());
    assert!(git_new_enough("git version 2.50.1 (Apple Git-155)\n").is_ok());
    assert!(git_new_enough("git version 3.0.0\n").is_ok());
    assert!(git_new_enough("git version 2.39.5\n").is_err());
    assert!(git_new_enough("").is_err());
}

/// A closed relay shuts down a connection that was waiting for a route and
/// one made after the close, as well as an open one: the reserve test's
/// guard can always join its worker.
#[test]
fn a_closed_relay_ends_open_waiting_and_later_connections() {
    use std::io::Read;
    let backend = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = Relay::new(&backend.local_addr().unwrap().to_string());
    let mut open = TcpStream::connect(&relay.addr).unwrap();
    let _served = backend.accept().unwrap();
    wait_until("the open connection is held", || {
        !relay.open.lock().unwrap().is_empty()
    });
    relay.cut(None);
    let mut waiting = TcpStream::connect(&relay.addr).unwrap();
    relay.close();
    let mut later = TcpStream::connect(&relay.addr).unwrap();
    for (name, stream) in [
        ("open", &mut open),
        ("waiting", &mut waiting),
        ("later", &mut later),
    ] {
        stream.set_read_timeout(Some(wait::bound())).unwrap();
        let mut byte = [0u8; 1];
        let read = stream.read(&mut byte);
        assert!(
            matches!(read, Ok(0))
                || read
                    .as_ref()
                    .is_err_and(|e| e.kind() != std::io::ErrorKind::WouldBlock
                        && e.kind() != std::io::ErrorKind::TimedOut),
            "{name}: {read:?}"
        );
    }
}

/// The worker cannot enter the lane user's worktrees (deploy/INSTALL.md,
/// sections 2 and 9), so the guards its `register` names come from the
/// runner, which can. The test gives the runner and the worker different
/// worktrees roots, as a root the worker cannot read is to it: guard files
/// are under the runner's alone, so a worker that scanned for itself would
/// name none, or the decoy's.
#[test]
fn a_register_names_the_guards_the_runner_finds_running() {
    let dir = temp_dir("register-guards");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut theirs = worker_config(&dir, &addr, RIGHT);
    theirs.worktrees = dir.join("runner/worktrees");
    runner_for(&theirs);
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    assert_ne!(worker.config.worktrees, theirs.worktrees);
    let mark = crate::ports::job_runner::slots::mark_guard;
    mark(&theirs.worktrees, "job.slot.1-1", &[std::process::id()]).unwrap();
    // A pid past any real one stands for a guard that was killed.
    mark(&theirs.worktrees, "job.slot.1-2", &[999_999_999]).unwrap();
    mark(
        &worker.config.worktrees,
        "job.slot.1-9",
        &[std::process::id()],
    )
    .unwrap();
    let serving = worker.clone();
    serve_in_thread(serving);
    let (yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { guards, .. } = register else {
        unreachable!()
    };
    // The host's own process list may add a guard that really runs here.
    let guards = guards.expect("the runner could tell");
    assert!(guards.contains(&"job.slot.1-1".to_string()), "{guards:?}");
    assert!(!guards.contains(&"job.slot.1-2".to_string()), "{guards:?}");
    assert!(!guards.contains(&"job.slot.1-9".to_string()), "{guards:?}");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that cannot say which guards run (its guard directory cannot be
/// listed, or the host has no process list) is not a runner with none: the
/// `register` reports them unknown, so yardd keeps every hold.
#[test]
fn a_register_names_no_guards_when_the_runner_cannot_say() {
    let dir = temp_dir("register-guards-unknown");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut theirs = worker_config(&dir, &addr, RIGHT);
    theirs.worktrees = dir.join("runner/worktrees");
    // `.guards` is a file: listing it fails.
    fs::create_dir_all(&theirs.worktrees).unwrap();
    fs::write(theirs.worktrees.join(".guards"), "").unwrap();
    runner_for(&theirs);
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = worker.clone();
    serve_in_thread(serving);
    let (yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { guards, .. } = register else {
        unreachable!()
    };
    assert_eq!(guards, None);
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that dies while yardd's connection stays up leaves the worker
/// with a dead link: it hangs up on yardd, so it reconnects and registers
/// again with a link to the runner that is there.
#[test]
fn a_worker_whose_runner_link_closed_hangs_up_on_yardd() {
    let dir = temp_dir("runner-link-lost");
    let (_worker, _listener, _yardd, thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    assert!(!thread.is_finished());
    stop_runner(&runner_socket_for(&dir));
    wait_until("the worker to hang up on yardd", || thread.is_finished());
}

#[test]
fn reconnects_back_off_from_one_second_doubling_to_thirty() {
    let mut pause = None;
    let mut pauses = Vec::new();
    for _ in 0..7 {
        let next = backoff(pause, BACKOFF_MIN, BACKOFF_MAX);
        pauses.push(next.as_secs());
        pause = Some(next);
    }
    assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30]);
}

#[test]
fn a_launch_held_past_its_start_within_secs_starts_nothing_while_heartbeats_go_on() {
    let dir = temp_dir("start-within");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(100);
    });
    let lock = ticket_lock(&worker.config.state, "t-1").unwrap();
    lock.lock().unwrap();
    let key = "t-1-check-1000-1".to_string();
    let mut order = check_order(&lane);
    // No time at all to start in: whatever the host's speed, the order is
    // past its deadline once it is held on the lock.
    order.start_within_secs = Some(0);
    yardd.send(&Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    });
    wait_until("the launch to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    // Held past its deadline: the heartbeats go on meanwhile. Counted in
    // heartbeats, not seconds, so a loaded host cannot fail it.
    let mut beats = 0;
    yardd.until("five heartbeats while the launch is held", |line| {
        beats += matches!(line, Message::Heartbeat { .. }) as u32;
        (beats >= 5).then_some(())
    });
    lock.unlock().unwrap();
    let reply = yardd.until("the reply to the held launch", |line| match line {
        Message::Error { id: 1, error } => Some(error),
        _ => None,
    });
    assert_eq!(reply.kind, "failed");
    assert!(reply.message.contains("within"), "{}", reply.message);
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!worker.config.state.join(&key).join("lock").exists());
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn heartbeats_carry_seq_and_each_ack_renews_the_lease_from_when_its_heartbeat_went() {
    let dir = temp_dir("lease-renew");
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 600, |worker| {
        worker.heartbeat = Duration::from_millis(100);
    });
    let lease = || {
        fs::read_to_string(worker.config.lease())
            .unwrap()
            .parse::<i64>()
            .unwrap()
    };
    wait_until("registered to write the lease", || {
        worker.config.lease().exists()
    });
    let first = lease();
    let beat = |yardd: &mut FakeYardd| {
        yardd.until("a heartbeat", |line| match line {
            Message::Heartbeat { seq, .. } => Some(seq),
            _ => None,
        })
    };
    // The first heartbeat is read now and acked only after a pause: the
    // lease must come from when the heartbeat went, never from the ack.
    let seq = beat(&mut yardd);
    let received = now_ms();
    assert_eq!(seq, 1);
    std::thread::sleep(Duration::from_millis(300));
    yardd.send(&Message::HeartbeatAck {
        seq,
        token_expires_at: None,
    });
    wait_until("the ack to renew the lease", || lease() > first);
    assert!(
        lease() <= received + 600_000,
        "renewed from the ack, not the heartbeat: {} ms past the heartbeat's read",
        lease() - received - 600_000
    );
    // Later heartbeats go on counting, acked or not.
    assert_eq!([beat(&mut yardd), beat(&mut yardd)], [2, 3]);
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_worker_drops_a_yardd_silent_past_its_limit_and_reconnects() {
    let dir = temp_dir("worker-silence");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut worker = Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap();
    worker.silence = Duration::from_millis(300);
    worker.backoff_min = Duration::from_millis(10);
    let worker = Arc::new(worker);
    let serving = worker.clone();
    std::thread::spawn(move || serving.run());
    // yardd registers it and then says nothing, without closing.
    let (_silent, _) = accept_with(&listener, 7200, Vec::new());
    let (_again, register) = accept_with(&listener, 7200, Vec::new());
    assert!(matches!(register, Message::Register { .. }));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_worker_cut_off_past_its_lease_has_stopped_its_job() {
    let dir = temp_dir("lease-past");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    // yardd is cut off from here on: no ack renews the lease. Its
    // supervisor reads the lease every 100 ms, not every 10 s.
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.config.lease_check = Duration::from_millis(100);
    });
    let key = "t-1-check-1000-1".to_string();
    let reply = yardd.call(
        Message::Launch {
            id: 1,
            key: key.clone(),
            order: Box::new(check_order(&lane)),
            token: None,
        },
        1,
    );
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    wait_until("the job to run", || lane.join("ran").exists());
    // The lease ends now, by the file the worker would have stopped renewing.
    grant_lease(&worker.config, -1);
    let exit = worker.config.state.join(&key).join("exit");
    wait_until("the job to end at its lease", || exit.exists());
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    // A check's stderr goes to its stdout.
    let log = fs::read_to_string(worker.config.state.join(&key).join("stdout")).unwrap();
    assert!(log.contains("lease"), "{log}");
    // And no launch starts past the lease.
    let reply = yardd.call(
        Message::Launch {
            id: 2,
            key: "t-1-check-1000-2".to_string(),
            order: Box::new(check_order(&lane)),
            token: None,
        },
        2,
    );
    match reply {
        Message::Error { error, .. } => assert!(error.message.contains("lease"), "{error:?}"),
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_launch_held_on_the_ticket_lock_across_a_partition_past_the_lease_never_starts() {
    let dir = temp_dir("partition");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    // The partition: yardd goes silent without closing, so the connection
    // still looks live to the worker. Its lease runs out meanwhile, and
    // yardd closes the ticket on its side.
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |_| {});
    let lock = ticket_lock(&worker.config.state, "t-1").unwrap();
    lock.lock().unwrap();
    let key = "t-1-check-1000-1".to_string();
    yardd.send(&Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(check_order(&lane)),
        token: None,
    });
    wait_until("the launch to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    grant_lease(&worker.config, -1);
    assert!(lease_past(&worker.config.lease()));
    assert_ne!(
        worker.live.load(Ordering::SeqCst),
        0,
        "the connection looks live"
    );
    lock.unlock().unwrap();
    let error = yardd.until("the reply to the held launch", |line| match line {
        Message::Error { id: 1, error } => Some(error),
        _ => None,
    });
    assert!(error.message.contains("lease"), "{error:?}");
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!worker.config.state.join(&key).join("lock").exists());
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_pending_launch_named_in_registered_stop_leaves_a_tombstone_and_never_starts() {
    let dir = temp_dir("pending-stop");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();
    let key = "t-1-check-1000-1".to_string();
    yardd.send(&Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(check_order(&lane)),
        token: None,
    });
    wait_until("the launch to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread(serving);
    // The ticket closed meanwhile: yardd names the pending launch.
    let (_yardd, register) = accept_with(&listener, 7200, vec![key.clone()]);
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    // The held launch went with the connection that sent it: it is not
    // listed, and the runner refuses it at the lock.
    assert_eq!(jobs, []);
    lock.unlock().unwrap();
    wait_until("the stop and the held launch", || {
        runner_for(&worker.config).served.load(Ordering::SeqCst) == 2
    });
    let tombstone = fs::read_to_string(state.join(&key).join("lock")).unwrap();
    assert_eq!(tombstone.trim(), STOPPED);
    // The stop ran before the connection served anything.
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    assert!(!lane.join("ran").exists(), "the job ran");
    let _ = fs::remove_dir_all(&dir);
}

/// A ticket `yard host forget` took from `lane-host`, in `config`'s store.
fn forgotten_ticket(config: &Config) -> TicketId {
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Forgotten".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let parked = serde_json::json!({"reason": "host_lost"});
    store.append_event(ticket, "parked", &parked).unwrap();
    ticket
}

/// The `remove_worktree` yardd sends a registering worker for `ticket`: its
/// call id.
fn removal_call(worker: &mut FakeYardd, ticket: TicketId) -> u64 {
    let registered = worker.recv("registered");
    assert!(
        matches!(registered, Message::Registered { .. }),
        "{registered:?}"
    );
    match worker.recv("remove_worktree") {
        Message::Git {
            id,
            ticket: asked,
            call: GitCall::RemoveWorktree { .. },
            ..
        } if asked == ticket => id,
        other => panic!("{other:?}"),
    }
}

/// Whether `end`, the result of a read, shows the peer closed the connection
/// (and not that the read timed out).
fn closed_by_peer(end: &std::io::Result<Option<Message>>) -> bool {
    match end {
        Ok(None) => true,
        Ok(Some(_)) => false,
        Err(error) => !matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
    }
}

#[test]
fn failed_worktree_removal_keeps_worker_connected() {
    let dir = temp_dir("removal-stays-connected");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let ticket = forgotten_ticket(&config);
    let mut worker = register_raw(&dir, &addr);
    let id = removal_call(&mut worker, ticket);
    worker.send(&Message::Error {
        id,
        error: CallError {
            kind: "failed".to_string(),
            message: "Directory not empty".to_string(),
            wait_secs: None,
        },
    });
    wait_until("worker stays connected after a removal failure", || {
        shared.workers.get("lane-host").is_some()
    });
}

#[test]
fn a_failed_removal_keeps_the_worker_connected_and_the_next_registration_retries() {
    let dir = temp_dir("removal-retry");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let ticket = forgotten_ticket(&config);

    let mut first = register_raw(&dir, &addr);
    let id = removal_call(&mut first, ticket);
    let error = CallError {
        kind: "failed".to_string(),
        message: "no space left on device".to_string(),
        wait_secs: None,
    };
    first.send(&Message::Error { id, error });
    wait_until("the first registration to complete", || {
        shared.workers.get("lane-host").is_some()
    });
    first.drop_connection();
    wait_until("the first connection to close", || {
        shared.workers.get("lane-host").is_none()
    });

    // The worker connects again: the removal is asked for again, and this
    // time it is done.
    let mut second = register_raw(&dir, &addr);
    let id = removal_call(&mut second, ticket);
    second.send(&Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    wait_until("the second registration to complete", || {
        shared.workers.get("lane-host").is_some()
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A moved ticket's running check keeps its checkout until a later registration.
#[test]
fn a_moved_tickets_running_check_defers_cleanup_until_it_ends() {
    let dir = temp_dir("moved-running-check");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Moved".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    store
        .append_event(
            ticket,
            crate::dispatcher::PLACED,
            &serde_json::json!({"host": "lane-host"}),
        )
        .unwrap();
    store
        .append_event(
            ticket,
            "placement.moved",
            &serde_json::json!({"from": "lane-host", "to": "other-host"}),
        )
        .unwrap();

    let worker_config = worker_config(&dir, &addr, RIGHT);
    let stream = TcpStream::connect(&addr).unwrap();
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    let mut first = FakeYardd {
        reader: BufReader::new(stream.try_clone().unwrap()),
        stream,
    };
    first.send(&Message::Register {
        host: worker_config.host,
        token: RIGHT.to_string(),
        version: protocol::VERSION.to_string(),
        build: protocol::BUILD.to_string(),
        clones: worker_config.clones,
        worktrees: worker_config.worktrees,
        guards: Some(Vec::new()),
        update: None,
        jobs: vec![protocol::JobEntry {
            key: format!("{ticket}-check-1000-1"),
            state: protocol::JobDirState::Running,
            tools: None,
        }],
        pinned: false,
        tools: None,
        scope: Default::default(),
    });
    assert!(matches!(
        first.recv("registered"),
        Message::Registered { .. }
    ));
    wait_until("registration without removing the running check", || {
        shared.workers.get("lane-host").is_some()
    });
    first.drop_connection();
    wait_until("first connection closes", || {
        shared.workers.get("lane-host").is_none()
    });

    let mut second = register_raw(&dir, &addr);
    let id = removal_call(&mut second, ticket);
    second.send(&Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    wait_until("cleanup after the check ended", || {
        shared.workers.get("lane-host").is_some()
    });
}

/// A ticket closed after one of its repo's `host_checks` passed on a host
/// that did not answer at the close: the host's next registration removes
/// the ticket's worktrees there, `<ticket>-check` with them, and records it,
/// so the next registration does not ask again (repos.md section 2, t-1065).
#[test]
fn a_registration_removes_the_check_worktree_of_a_closed_ticket_checked_on_the_host() {
    let dir = temp_dir("check-sweep");
    let shared = Arc::new(Shared::new(1));
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let mut config = yard_config(&dir, &addr);
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .host_checks
        .push(crate::config::HostCheck {
            name: "macos".to_string(),
            host: "lane-host".to_string(),
            paths: vec![crate::config::Glob::parse("app/**").unwrap()],
            command: "true".to_string(),
            after: None,
        });
    let listener = Listener {
        config: crate::config::Live::from(config.clone()),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));

    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Checked on the host".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let run = store.start_run(ticket, "a").unwrap();
    let job = store.new_job(run, ticket, JobKind::Check).unwrap().id;
    let key = crate::store::ReceiptKey {
        repo: "example/widgets".to_string(),
        tree: "t1".to_string(),
        command_hash: crate::store::command_hash(&["true".to_string()]),
        tools: String::new(),
        host: "lane-host".to_string(),
    };
    store.write_receipt(&key, job).unwrap();
    store.close_ticket(ticket).unwrap();
    let left = || crate::service::hosts::check_worktrees_left_on(&store, &config, "lane-host");
    assert_eq!(left().unwrap(), [ticket]);

    let mut worker = register_raw(&dir, &addr);
    let id = removal_call(&mut worker, ticket);
    worker.send(&Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    wait_until("the registration to complete", || {
        shared.workers.get("lane-host").is_some()
    });
    assert_eq!(left().unwrap(), []);
    let _ = fs::remove_dir_all(&dir);
}

/// Issue `token` to `worker:lane-host` in `config`'s store, with no expiry.
fn issue_worker_token(config: &Config, token: &str) -> i64 {
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let new = crate::store::NewToken {
        identity: "worker:lane-host".to_string(),
        hash: crate::service::actor::hash(token),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store.issue_token(&new, "admin").unwrap().id
}

/// A token revoked while yardd waits on a forgotten worktree's removal ends
/// the registration at once: the connection is not in the table yet, and the
/// revoke still reaches it, with no line from the worker, none acked and
/// nothing a buffered line did.
#[test]
fn a_revoke_during_forgotten_worktree_cleanup_ends_the_registration() {
    let dir = temp_dir("removal-revoked");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let ticket = forgotten_ticket(&config);
    let issued = "yard_worker_lane-host-issued-for-the-cleanup-test";
    let id = issue_worker_token(&config, issued);

    let mut worker = register_raw_with(&dir, &addr, issued);
    removal_call(&mut worker, ticket);
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    shared
        .workers
        .revoking(|| store.revoke_tokens(&crate::store::Revoke::Id(id), "admin"))
        .unwrap();
    // The worker's next line would be acked if the token were live.
    let end = worker.recv("refusal at the revoke");
    assert!(matches!(end, Message::Refused { .. }), "{end:?}");
    let end = read(&mut worker.reader);
    assert!(closed_by_peer(&end), "yardd kept the connection: {end:?}");
    assert!(shared.workers.get("lane-host").is_none());
    let _ = fs::remove_dir_all(&dir);
}

/// A worker registered with the file keeps its acks until a token is
/// issued, also while yardd waits on a forgotten worktree's removal; its
/// next heartbeat is not acked and the connection closes.
#[test]
fn an_issue_during_forgotten_worktree_cleanup_closes_a_link_on_the_file() {
    let dir = temp_dir("removal-issued");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let ticket = forgotten_ticket(&config);

    let mut worker = register_raw(&dir, &addr);
    removal_call(&mut worker, ticket);
    let beat = |seq| Message::Heartbeat {
        seq,
        running: 0,
        gauges: None,
        guards: None,
    };
    worker.send(&beat(1));
    let ack = worker.recv("heartbeat_ack");
    assert!(
        matches!(ack, Message::HeartbeatAck { seq: 1, .. }),
        "{ack:?}"
    );
    issue_worker_token(&config, "yard_worker_lane-host-issued-after-the-file");
    worker.send(&beat(2));
    let end = read(&mut worker.reader);
    assert!(closed_by_peer(&end), "yardd kept the connection: {end:?}");
    assert!(shared.workers.get("lane-host").is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_heartbeat_during_forgotten_worktree_cleanup_sets_the_hosts_gauges() {
    let dir = temp_dir("removal-gauges");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let ticket = forgotten_ticket(&config);

    let mut worker = register_raw(&dir, &addr);
    let id = removal_call(&mut worker, ticket);
    // The worker's immediate first heartbeat arrives while yardd waits on
    // the removal.
    let reading = crate::gauges::Gauges {
        min_avail_mem_pct: 10,
        ..Default::default()
    };
    worker.send(&Message::Heartbeat {
        seq: 1,
        running: 0,
        gauges: Some(reading.clone()),
        guards: None,
    });
    let ack = worker.recv("heartbeat_ack");
    assert!(
        matches!(ack, Message::HeartbeatAck { seq: 1, .. }),
        "{ack:?}"
    );
    worker.send(&Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    wait_until("the registration to complete", || {
        shared.workers.get("lane-host").is_some()
    });
    let slots = shared.slots("lane-host");
    assert!(!slots.unread(), "the heartbeat's gauges were dropped");
    assert_eq!(slots.gauges(), Some(reading));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn forget_waits_for_a_registration_in_progress_and_then_refuses_because_the_worker_is_connected() {
    use crate::service::hosts::forget;
    let dir = temp_dir("forget-registering");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let ticket = forgotten_ticket(&config);

    // The worker is registering: yardd has sent `registered` and waits on
    // the removal, so it has renewed the lease and not yet inserted the
    // connection.
    let mut worker = register_raw(&dir, &addr);
    let id = removal_call(&mut worker, ticket);
    let (done, result) = std::sync::mpsc::channel();
    {
        let (config, shared) = (config.clone(), shared.clone());
        std::thread::spawn(move || {
            let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
            // Far in the future: the lease is not what refuses it.
            let now = i64::MAX / 2;
            let _ = done.send(forget(
                &store,
                &config,
                &shared,
                "lane-host",
                "switchyard",
                now,
            ));
        });
    }
    assert!(
        result.recv_timeout(Duration::from_millis(300)).is_err(),
        "forget ran while the worker was registering"
    );
    worker.send(&Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    let refused = result
        .recv_timeout(wait::bound())
        .expect("forget never finished")
        .unwrap_err();
    assert!(refused.contains("connected"), "{refused}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_check_s_base_run_named_in_registered_stop_is_stopped_with_its_check() {
    let dir = temp_dir("base-stop");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let state = worker.config.state.clone();
    let key = "t-1-check-1000-1".to_string();
    let base = format!("{key}-base");
    // The check itself ended; its base run still runs under its own
    // supervisor, so the check is not listed as running.
    for name in [&key, &base] {
        fs::create_dir_all(state.join(name)).unwrap();
        fs::write(state.join(name).join("kind"), "check").unwrap();
        fs::write(state.join(name).join("findings"), "[]").unwrap();
    }
    fs::write(state.join(&key).join("exit"), "exit 1").unwrap();
    let mut supervisor = crate::testing::command(yard_binary())
        .arg("supervise")
        .arg("--dir")
        .arg(state.join(&base))
        .arg("--merge-stderr")
        .args(["--", "sh", "-c", "sleep 60"])
        .spawn()
        .unwrap();
    wait_until("the base run's supervisor to take its lock", || {
        state.join(&base).join("lock").exists()
    });
    // Reaped as soon as it is stopped, so it does not linger as a zombie.
    let reaper = std::thread::spawn(move || supervisor.wait());

    let serving = worker.clone();
    serve_in_thread(serving);
    let (mut yardd, register) = accept_with(&listener, 7200, vec![base.clone()]);
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    let listed = |name: &str| jobs.iter().find(|job| job.key == name).map(|job| job.state);
    assert_eq!(listed(&key), Some(protocol::JobDirState::Ended));
    assert_eq!(listed(&base), Some(protocol::JobDirState::Running));
    // The first line after the stop is the worker's `capacity`.
    yardd.until("the worker to serve", |line| {
        matches!(line, Message::Capacity { .. }).then_some(())
    });
    assert_eq!(
        fs::read_to_string(state.join(&base).join("exit")).unwrap(),
        "stopped"
    );
    let waited = reaper.join().unwrap().unwrap();
    assert!(!waited.success());
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_stop_that_fails_ends_the_connection_before_any_call_is_served() {
    let dir = temp_dir("stop-fails");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let key = "t-1-check-1000-1".to_string();
    // A file where the job's dir must go: its tombstone cannot be written.
    fs::create_dir_all(&worker.config.state).unwrap();
    fs::write(worker.config.state.join(&key), "in the way").unwrap();
    let (done, served) = std::sync::mpsc::channel();
    let serving = worker.clone();
    std::thread::spawn(move || {
        let _ = done.send(serving.connect_once().map_err(|error| error.to_string()));
    });
    let (mut yardd, _) = accept_with(&listener, 7200, vec![key.clone()]);
    let error = served
        .recv_timeout(wait::bound())
        .expect("the worker kept serving after a stop it could not do")
        .unwrap_err();
    assert!(error.contains(&key), "{error}");
    // Nothing was served: not even its `capacity`.
    let end = read(&mut yardd.reader);
    assert!(closed_by_peer(&end), "{end:?}");
    let _ = fs::remove_dir_all(&dir);
}
