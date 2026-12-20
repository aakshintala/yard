//! Session events and logs across restarts, and sends to a supervisor.

use super::*;

/// Stand in for yardd's side of the session log: store each `log.append`
/// in `store` and answer `log.next`, until `done` holds.
fn serve_logs(yardd: &mut FakeYardd, store: &Store, mut done: impl FnMut(&Store) -> bool) {
    while !done(store) {
        if let Message::LogAppend { job, from, events } = yardd.recv("a log.append") {
            let next = match events.is_empty() {
                true => store.log_next(&job).unwrap(),
                false => store.log_append(&job, from, &events).unwrap(),
            };
            let closed = store.job_ticket_closed(&job).unwrap();
            yardd.send(&Message::LogNext { job, next, closed });
        }
    }
}

/// The worker sends a job's session log to yardd with the numbering rule: a
/// restart of the worker, and one of yardd, mid-run lose and repeat no event,
/// and a line still being written waits until it is whole.
#[test]
fn a_restart_of_the_worker_or_of_yardd_loses_and_repeats_no_event() {
    let dir = temp_dir("session-log");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let start = |config: WorkerConfig| {
        let mut worker = Worker::new(config).unwrap();
        worker.log_every = Duration::from_millis(20);
        let worker = Arc::new(worker);
        let serving = worker.clone();
        let thread = serve_in_thread(serving);
        (worker, thread)
    };
    let db = dir.join("yard.db");
    let mut store = Store::open(&db, Arc::new(SystemClock)).unwrap();
    let (worker, thread) = start(worker_config(&dir, &addr, RIGHT));
    let mut yardd = FakeYardd::accept(&listener);

    // A running build job, made after the runner started so it watches
    // nothing: a lock and no exit.
    let key = "t-1-build-1000-1";
    let job = worker.config.state.join(key);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "build").unwrap();
    fs::write(job.join("lock"), held_lock()).unwrap();
    let events = job.join("events.jsonl");
    let append = |text: &str| {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&events)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    };
    append(&(said(0) + &said(1) + &said(2)));
    // Half of the fourth line: not sent until it is whole.
    let fourth = said(3);
    let (head, tail) = fourth.split_at(10);
    append(head);
    serve_logs(&mut yardd, &store, |store| {
        store.log_next(key).unwrap() == 3
    });

    // The worker dies and comes back; its job wrote on meanwhile.
    yardd.drop_connection();
    thread.join().unwrap();
    drop(worker);
    append(&(tail.to_string() + &said(4)));
    let (worker, thread) = start(worker_config(&dir, &addr, RIGHT));
    let mut yardd = FakeYardd::accept(&listener);
    serve_logs(&mut yardd, &store, |store| {
        store.log_next(key).unwrap() == 5
    });

    // yardd dies and comes back, reading its store again; the job ends.
    yardd.drop_connection();
    thread.join().unwrap();
    drop(store);
    store = Store::open(&db, Arc::new(SystemClock)).unwrap();
    append(&(said(5) + &said(6)));
    append(&format!(
        "{}\n",
        serde_json::json!({"kind": "end", "at": 7, "status": "DONE"})
    ));
    fs::write(job.join("exit"), "0").unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread(serving);
    let mut yardd = FakeYardd::accept(&listener);
    serve_logs(&mut yardd, &store, |store| {
        store.log_next(key).unwrap() == 8
    });

    let run = store.session_run(key).unwrap().unwrap();
    let stored = store.session_events(run.id).unwrap();
    let numbers: Vec<i64> = stored.iter().map(|e| e.n).collect();
    assert_eq!(numbers, (0..8).collect::<Vec<_>>());
    for event in &stored[..7] {
        assert_eq!(event.text, format!("event {}", event.n));
    }
    assert_eq!(stored[7].kind, "end");
    assert_eq!(run.ended_at.map(|at| at.0), Some(7));
    // Ended and whole: the worker sends nothing more for it.
    wait_until("the worker to finish the job's log", || {
        worker
            .lock_logs()
            .get(key)
            .is_some_and(|cursor| cursor.done)
    });
    yardd.drop_connection();
}

/// yardd stores a `log.append` for a job that ran on the worker's host and
/// answers `log.next`; a batch for another host's job is not stored, and an
/// empty batch asks for the number alone.
#[test]
fn yardd_stores_a_hosts_own_session_log_and_no_other() {
    let dir = temp_dir("log-append");
    let (config, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "t".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            tier: Tier::Normal,
            blocked_by: Vec::new(),
        })
        .unwrap();
    let ours = store
        .new_job(
            store.start_run(ticket.id, "lane-host").unwrap(),
            ticket.id,
            JobKind::Build,
        )
        .unwrap();
    let theirs = store
        .new_job(
            store.start_run(ticket.id, "other-host").unwrap(),
            ticket.id,
            JobKind::Fix,
        )
        .unwrap();
    let (mut stream, registered) = register(&dir, &addr);
    assert!(
        matches!(registered, Message::Registered { .. }),
        "{registered:?}"
    );
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut next_for =
        |stream: &mut TcpStream, job: &str, from: u64, events: Vec<serde_json::Value>| {
            let append = Message::LogAppend {
                job: job.to_string(),
                from,
                events,
            };
            stream.write_all(append.line().as_bytes()).unwrap();
            loop {
                match read(&mut reader).unwrap().unwrap() {
                    Message::LogNext { job: got, next, .. } => break (got, next),
                    _ => continue,
                }
            }
        };
    let event = |n: u64| serde_json::from_str::<serde_json::Value>(&said(n)).unwrap();
    // The other host's batch gets no answer: the next answer is this one's.
    let refused = Message::LogAppend {
        job: theirs.key.clone(),
        from: 0,
        events: vec![event(0)],
    };
    stream.write_all(refused.line().as_bytes()).unwrap();
    assert_eq!(
        next_for(&mut stream, &ours.key, 0, Vec::new()),
        (ours.key.clone(), 0)
    );
    assert_eq!(
        next_for(&mut stream, &ours.key, 0, vec![event(0), event(1)]),
        (ours.key.clone(), 2)
    );
    assert_eq!(
        next_for(&mut stream, &ours.key, 0, vec![event(0)]),
        (ours.key.clone(), 2)
    );
    assert_eq!(store.log_next(&ours.key).unwrap(), 2);
    assert_eq!(store.session_run(&theirs.key).unwrap(), None);
    let run = store.session_run(&ours.key).unwrap().unwrap();
    assert_eq!(run.side.as_deref(), Some("author"));
    assert_eq!(run.ticket, Some(ticket.id));
}

/// t-1220: a helper job's key has no run, so no host: yardd refuses a worker's
/// `log.append` for it and answers nothing, and the worker asks again every
/// log look, for ever. A worker whose batch is refused must get an answer.
#[test]
fn yardd_answers_a_log_append_for_a_helper_job_it_will_not_store() {
    let dir = temp_dir("log-append-helper");
    let (_config, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let (mut stream, registered) = register(&dir, &addr);
    assert!(
        matches!(registered, Message::Registered { .. }),
        "{registered:?}"
    );
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let helper = "t-0-helper-1000-51";
    for _ in 0..2 {
        let ask = Message::LogAppend {
            job: helper.to_string(),
            from: 0,
            events: Vec::new(),
        };
        stream.write_all(ask.line().as_bytes()).unwrap();
        let answered = loop {
            match read(&mut reader) {
                Ok(Some(Message::LogNext { job, .. })) if job == helper => break true,
                Ok(Some(_)) => continue,
                _ => break false,
            }
        };
        assert!(answered, "yardd gave the worker no answer for {helper}");
    }
}

/// t-1220: a batch for a job yardd knows no host for is answered past
/// itself, so the worker reads on to the log's end and stops, and is recorded
/// once as a `no-log` event; a restarted yardd adds no second record.
#[test]
fn yardd_records_once_that_a_job_with_no_host_has_no_log() {
    let dir = temp_dir("log-append-no-host");
    let helper = "t-0-helper-1000-51";
    let event = |n: u64| serde_json::from_str::<serde_json::Value>(&said(n)).unwrap();
    let mut answers = Vec::new();
    let mut config = None;
    for _restart in 0..2 {
        let (started, addr) = listen(&dir, Arc::new(Shared::new(1)));
        let (mut stream, registered) = register(&dir, &addr);
        assert!(
            matches!(registered, Message::Registered { .. }),
            "{registered:?}"
        );
        stream.set_read_timeout(Some(wait::bound())).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        for (from, events) in [
            (0, Vec::new()),
            (0, vec![event(0), event(1)]),
            (2, vec![event(2)]),
        ] {
            let ask = Message::LogAppend {
                job: helper.to_string(),
                from,
                events,
            };
            stream.write_all(ask.line().as_bytes()).unwrap();
            loop {
                match read(&mut reader).unwrap().unwrap() {
                    Message::LogNext { job, next, closed } if job == helper => {
                        answers.push((next, closed));
                        break;
                    }
                    _ => continue,
                }
            }
        }
        config = Some(started);
    }
    assert_eq!(answers, [(0, false), (2, false), (3, false)].repeat(2));
    let store = Store::open_configured(&config.unwrap(), Arc::new(SystemClock)).unwrap();
    let run = store.session_run(helper).unwrap().unwrap();
    assert_eq!(run.events, 1);
    let stored = store.session_events(run.id).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].kind, "no-log");
    assert!(stored[0].text.contains(helper), "{}", stored[0].text);
    assert!(!store.log_refused(helper, "again").unwrap());
}

/// A stand-in supervisor on `socket`: it reads each connection's line, in the
/// order they were accepted, records it and answers `held`.
fn listening_for_sends(socket: &Path) -> Arc<Mutex<Vec<String>>> {
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let _ = fs::remove_file(socket);
    let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&lines);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            kept.lock().unwrap().push(line.trim().to_string());
            let _ = writeln!(&stream, "held");
        }
    });
    lines
}

/// harness.md section 2, "The path": the worker writes a `send` to the job's
/// socket in the send directory, not to a `ctl` under `state`: where the
/// runner is another user, `state` is a directory the worker cannot enter.
#[test]
fn a_send_goes_to_the_send_directory_and_not_to_state() {
    let dir = temp_dir("send-dir");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    assert!(!config.state.exists(), "state exists: {:?}", config.state);
    let key = "t-1-build-1-1";
    let socket = config.send_dir().join(key);
    let lines = listening_for_sends(&socket);
    let worker = Worker::new(config).unwrap();
    let ticket = worker.sends.ticket(key);
    assert_eq!(
        worker.send_to_job(key, "hello", ticket).unwrap(),
        harness::Sent::Held
    );
    assert_eq!(*lines.lock().unwrap(), ["send \"hello\""]);
    // A job with no supervisor listening has ended.
    let gone = worker.sends.ticket("t-1-build-1-2");
    assert_eq!(
        worker.send_to_job("t-1-build-1-2", "hello", gone).unwrap(),
        harness::Sent::Ended
    );
    let _ = fs::remove_file(&socket);
}

/// Two messages for one job reach its supervisor in the order they arrived,
/// though the one that arrived second is the first to run.
#[test]
fn two_sends_reach_the_supervisor_in_the_order_they_arrived() {
    let dir = temp_dir("send-order");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1-1";
    let socket = config.send_dir().join(key);
    let lines = listening_for_sends(&socket);
    let worker = Arc::new(Worker::new(config).unwrap());
    let first = worker.sends.ticket(key);
    let second = worker.sends.ticket(key);
    let late = {
        let worker = Arc::clone(&worker);
        std::thread::spawn(move || worker.send_to_job(key, "second", second))
    };
    let early = {
        let worker = Arc::clone(&worker);
        std::thread::spawn(move || worker.send_to_job(key, "first", first))
    };
    early.join().unwrap().unwrap();
    late.join().unwrap().unwrap();
    assert_eq!(
        *lines.lock().unwrap(),
        ["send \"first\"", "send \"second\""]
    );
    let _ = fs::remove_file(&socket);
}
