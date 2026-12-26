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
            yardd.send(&Message::LogNext {
                job,
                next,
                closed,
                refused: false,
            });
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
    let moved = store
        .new_job(
            store.start_run(ticket.id, "other-host").unwrap(),
            ticket.id,
            JobKind::Check,
        )
        .unwrap();
    store.set_job_host(moved.id, "lane-host").unwrap();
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
                    Message::LogNext {
                        job: got,
                        next,
                        refused,
                        ..
                    } => break (got, next, refused),
                    _ => continue,
                }
            }
        };
    let event = |n: u64| serde_json::from_str::<serde_json::Value>(&said(n)).unwrap();
    assert_eq!(
        next_for(&mut stream, &theirs.key, 0, vec![event(0)]),
        (theirs.key.clone(), 0, true)
    );
    assert_eq!(
        next_for(&mut stream, &moved.key, 0, Vec::new()),
        (moved.key.clone(), 0, false)
    );
    assert_eq!(
        next_for(&mut stream, &ours.key, 0, Vec::new()),
        (ours.key.clone(), 0, false)
    );
    assert_eq!(
        next_for(&mut stream, &ours.key, 0, vec![event(0), event(1)]),
        (ours.key.clone(), 2, false)
    );
    assert_eq!(
        next_for(&mut stream, &ours.key, 0, vec![event(0)]),
        (ours.key.clone(), 2, false)
    );
    assert_eq!(store.log_next(&ours.key).unwrap(), 2);
    assert_eq!(store.session_run(&theirs.key).unwrap(), None);
    let run = store.session_run(&ours.key).unwrap().unwrap();
    assert_eq!(run.side.as_deref(), Some("author"));
    assert_eq!(run.ticket, Some(ticket.id));
}

/// A foreign job's refused log must not be requested again.
#[test]
fn foreign_check_log_is_not_retried() {
    let dir = temp_dir("foreign-check-log");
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
    let job = store
        .new_job(
            store.start_run(ticket.id, "other-host").unwrap(),
            ticket.id,
            JobKind::Check,
        )
        .unwrap();
    let hop = Hop::new(&addr);
    let mut worker = Worker::new(worker_config(&dir, &hop.addr, RIGHT)).unwrap();
    worker.log_every = Duration::from_millis(20);
    let worker = Arc::new(worker);
    let path = dir.join("worker-jobs").join(&job.key);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("kind"), "check").unwrap();
    fs::write(path.join("exit"), "0").unwrap();
    let serving = worker.clone();
    let thread = std::thread::spawn(move || {
        let _ = serving.connect_once();
    });
    wait::wait_until("the foreign log refusal to be processed", || {
        worker
            .lock_logs()
            .get(&job.key)
            .is_some_and(|cursor| cursor.refused)
    });
    worker.lock_logs().get_mut(&job.key).unwrap().asked =
        Some(std::time::Instant::now() - super::super::LOG_ANSWER);
    let looks = worker.log_looks.load(Ordering::SeqCst);
    wait::wait_until("another completed log look", || {
        worker.log_looks.load(Ordering::SeqCst) >= looks + 2
    });
    let asks = hop.asks();
    hop.cut();
    thread.join().unwrap();
    assert_eq!(asks, 1, "the foreign check log was requested again");
}

/// Both refused kinds stay on disk and are not sent after a worker restart.
#[test]
fn refused_logs_survive_worker_restart() {
    let dir = temp_dir("refused-log-restart");
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let mut config = yard_config(&dir, &addr);
    config.service.host = "service-host".into();
    let listener = Listener {
        config: config.clone().into(),
        yard: yard_binary(),
        shared: Arc::new(Shared::new(1)),
        silence: crate::service::workers::SILENCE,
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".into(),
            title: "t".into(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            tier: Tier::Normal,
            blocked_by: Vec::new(),
        })
        .unwrap();
    let check = store
        .new_job(
            store.start_run(ticket.id, "other-host").unwrap(),
            ticket.id,
            JobKind::Check,
        )
        .unwrap()
        .key;
    store.close_ticket(ticket.id).unwrap();
    let activation = "t-0-activation-1000-1".to_string();
    let hop = Hop::new(&addr);
    let state = dir.join("worker-jobs");
    for (key, kind) in [(&check, "check"), (&activation, "activation")] {
        let path = state.join(key);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("kind"), kind).unwrap();
        fs::write(path.join("exit"), "0").unwrap();
        fs::write(path.join("events.jsonl"), said(0)).unwrap();
    }
    let start = || {
        let mut worker = Worker::new(worker_config(&dir, &hop.addr, RIGHT)).unwrap();
        worker.log_every = Duration::from_millis(20);
        let worker = Arc::new(worker);
        let serving = worker.clone();
        let thread = std::thread::spawn(move || {
            let _ = serving.connect_once();
        });
        (worker, thread)
    };
    let (worker, first) = start();
    wait::wait_until("both refusals to be persisted", || {
        state.join(&check).join("log-refused").exists()
            && state.join(&activation).join("log-refused").exists()
    });
    assert_eq!(hop.asks(), 2);
    {
        let mut logs = worker.lock_logs();
        let cursor = logs.get_mut(&check).unwrap();
        cursor.done = true;
        cursor.closed = true;
    }
    let looks = worker.log_looks.load(Ordering::SeqCst);
    wait::wait_until("a log look of the closed refused check", || {
        worker.log_looks.load(Ordering::SeqCst) >= looks + 2
    });
    assert!(state.join(&check).join("log-refused").exists());
    hop.cut();
    first.join().unwrap();
    drop(worker);
    let (worker, second) = start();
    wait::wait_until("both persisted refusals to be read after restart", || {
        let logs = worker.lock_logs();
        [&check, &activation]
            .iter()
            .all(|key| logs.get(*key).is_some_and(|cursor| cursor.refused))
    });
    {
        let mut logs = worker.lock_logs();
        let cursor = logs.get_mut(&check).unwrap();
        cursor.done = true;
        cursor.closed = true;
    }
    let looks = worker.log_looks.load(Ordering::SeqCst);
    wait::wait_until("another completed log look after restart", || {
        worker.log_looks.load(Ordering::SeqCst) >= looks + 2
    });
    assert_eq!(hop.asks(), 2);
    assert!(state.join(&check).is_dir());
    assert!(state.join(&check).join("log-refused").exists());
    assert!(state.join(&activation).is_dir());
    hop.cut();
    second.join().unwrap();
}

/// An unanswered append is retried, unlike an explicit ownership refusal.
#[test]
fn unanswered_log_retries_but_refused_log_does_not() {
    let dir = temp_dir("log-unanswered");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut worker = Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap();
    worker.log_every = Duration::from_millis(20);
    let worker = Arc::new(worker);
    let unanswered = "t-1-check-1000-1";
    let refused = "t-2-check-1000-2";
    for key in [unanswered, refused] {
        let path = worker.config.state.join(key);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("kind"), "check").unwrap();
        fs::write(path.join("exit"), "0").unwrap();
    }
    let serving = worker.clone();
    let thread = std::thread::spawn(move || {
        let _ = serving.connect_once();
    });
    let mut yardd = FakeYardd::accept(&listener);
    let mut seen = std::collections::HashSet::new();
    while seen.len() < 2 {
        if let Message::LogAppend { job, .. } = yardd.recv("both initial log requests") {
            assert!(seen.insert(job.clone()), "unexpected early retry of {job}");
            if job == refused {
                yardd.send(&Message::LogNext {
                    job,
                    next: 0,
                    closed: false,
                    refused: true,
                });
            }
        }
    }
    wait::wait_until("the explicit refusal to be processed", || {
        worker
            .lock_logs()
            .get(refused)
            .is_some_and(|cursor| cursor.refused)
    });
    {
        let mut logs = worker.lock_logs();
        for key in [unanswered, refused] {
            logs.get_mut(key).unwrap().asked = Some(Instant::now() - super::super::LOG_ANSWER);
        }
    }
    loop {
        if let Message::LogAppend { job, .. } = yardd.recv("the unanswered request to retry") {
            assert_eq!(job, unanswered, "the refused job was retried");
            break;
        }
    }
    let looks = worker.log_looks.load(Ordering::SeqCst);
    wait::wait_until("another log scan after retry", || {
        worker.log_looks.load(Ordering::SeqCst) >= looks + 2
    });
    // The sentinel is written after the completed scans on the same stream,
    // so reading it drains every request those scans could have sent.
    worker.send(&Message::LogAppend {
        job: "barrier".into(),
        from: 0,
        events: Vec::new(),
    });
    loop {
        if let Message::LogAppend { job, .. } = yardd.recv("the post-scan barrier") {
            if job == "barrier" {
                break;
            }
            assert_ne!(job, refused, "the refused job was retried");
        }
    }
    assert!(worker.lock_logs().get(refused).unwrap().refused);
    yardd.drop_connection();
    thread.join().unwrap();
}

/// A running activation of `flywheel` in `config`'s store and a helper job
/// of it: the helper's row has no run, so the store knows no host for it.
fn a_helper(config: &Config) -> String {
    use crate::store::{Activating, Started, Subject};
    let mut routing = crate::store::testing::team();
    routing.activating.insert(
        "flywheel".to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_minutes: 30,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = Store::open_configured(config, Arc::new(SystemClock))
        .unwrap()
        .with_routing(routing);
    let id = store
        .start_activation("flywheel", Subject::parse("improve").unwrap(), "owner")
        .unwrap()
        .id;
    let row = store.activation(id).unwrap();
    let started = Started {
        key: row.job_key(),
        ..Started::default()
    };
    store.mark_running(id, &started).unwrap();
    store
        .with_activation(id, "flywheel")
        .new_helper("model-a")
        .unwrap()
        .key
}

/// t-1220: a helper job runs on the service host and its row has no run, so
/// yardd knew no host for it, refused its `log.append` with no answer, and the
/// worker sent the same batch at every log look for ever. yardd stores the
/// log of a helper of an activation when the service host sends it, and
/// answers; a key with no helper row, or the log of another host's, is still
/// refused.
#[test]
fn yardd_stores_the_log_of_a_helper_job_from_the_service_host() {
    let dir = temp_dir("log-append-helper");
    let (config, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let helper = a_helper(&config);
    let (mut stream, registered) = register(&dir, &addr);
    assert!(
        matches!(registered, Message::Registered { .. }),
        "{registered:?}"
    );
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let event = |n: u64| serde_json::from_str::<serde_json::Value>(&said(n)).unwrap();
    // A helper key yardd has no row for, as after a restore of an older
    // database: refused, so the worker keeps the only copy.
    let unknown = Message::LogAppend {
        job: "t-0-helper-1000-99".to_string(),
        from: 0,
        events: vec![event(0)],
    };
    stream.write_all(unknown.line().as_bytes()).unwrap();
    loop {
        if let Message::LogNext { job, refused, .. } = read(&mut reader).unwrap().unwrap() {
            assert_eq!(job, "t-0-helper-1000-99");
            assert!(refused);
            break;
        }
    }
    for (from, events, next) in [
        (0, Vec::new(), 0),
        (0, vec![event(0), event(1)], 2),
        (0, vec![event(0)], 2),
    ] {
        let ask = Message::LogAppend {
            job: helper.clone(),
            from,
            events,
        };
        stream.write_all(ask.line().as_bytes()).unwrap();
        loop {
            match read(&mut reader).unwrap().unwrap() {
                Message::LogNext { job, next: got, .. } => {
                    assert_eq!((job, got), (helper.clone(), next));
                    break;
                }
                _ => continue,
            }
        }
    }
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let run = store.session_run(&helper).unwrap().unwrap();
    assert_eq!(run.events, 2);
    assert_eq!(store.session_run("t-0-helper-1000-99").unwrap(), None);
}

/// A TCP hop between a worker and yardd that counts the worker's
/// `log.append` lines: `batches` carry events, `asks` carry none. Its
/// `backend` is the yardd it forwards to, changed for a restart, and `cut`
/// ends every connection through it.
struct Hop {
    addr: String,
    backend: Arc<Mutex<String>>,
    batches: Arc<std::sync::atomic::AtomicUsize>,
    asks: Arc<std::sync::atomic::AtomicUsize>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Hop {
    fn new(backend: &str) -> Hop {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let hop = Hop {
            addr: tcp.local_addr().unwrap().to_string(),
            backend: Arc::new(Mutex::new(backend.to_string())),
            batches: Arc::default(),
            asks: Arc::default(),
            open: Arc::default(),
        };
        let (backend, batches, asks, open) = (
            hop.backend.clone(),
            hop.batches.clone(),
            hop.asks.clone(),
            hop.open.clone(),
        );
        std::thread::spawn(move || {
            for front in tcp.incoming().flatten() {
                let to = backend.lock().unwrap().clone();
                let Ok(back) = TcpStream::connect(&to) else {
                    continue;
                };
                open.lock()
                    .unwrap()
                    .extend([front.try_clone().unwrap(), back.try_clone().unwrap()]);
                let (mut out, mut back_in) = (back.try_clone().unwrap(), back);
                let mut front_out = front.try_clone().unwrap();
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut back_in, &mut front_out);
                });
                let (batches, asks) = (batches.clone(), asks.clone());
                std::thread::spawn(move || {
                    use std::io::BufRead;
                    for line in BufReader::new(front).lines().map_while(Result::ok) {
                        if let Ok(Message::LogAppend { events, .. }) = serde_json::from_str(&line) {
                            let counter = if events.is_empty() { &asks } else { &batches };
                            counter.fetch_add(1, Ordering::SeqCst);
                        }
                        if out.write_all(format!("{line}\n").as_bytes()).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        hop
    }

    fn batches(&self) -> usize {
        self.batches.load(Ordering::SeqCst)
    }

    fn asks(&self) -> usize {
        self.asks.load(Ordering::SeqCst)
    }

    fn cut(&self) {
        for stream in self.open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// t-1220: a helper job that ended has its log shipped once. The worker
/// sends the whole log in one batch and marks it done; it sends no more
/// batch at the log looks that follow, nor after yardd restarts and the
/// worker connects again: it asks for the number, is answered with the end of
/// the stored log, and finds nothing to send.
#[test]
fn a_helper_jobs_log_is_sent_once_and_not_again_after_yardd_restarts() {
    let dir = temp_dir("log-helper-restart");
    let (config, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let helper = a_helper(&config);
    let hop = Hop::new(&addr);
    let mut worker = Worker::new(worker_config(&dir, &hop.addr, RIGHT)).unwrap();
    worker.log_every = Duration::from_millis(20);
    let worker = Arc::new(worker);
    let job = dir.join("worker-jobs").join(&helper);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "helper").unwrap();
    fs::write(
        job.join("events.jsonl"),
        said(0)
            + &said(1)
            + &format!(
                "{}\n",
                serde_json::json!({"kind": "end", "at": 2, "status": "FAILED"})
            ),
    )
    .unwrap();
    fs::write(job.join("exit"), "1").unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let connect = |worker: &Arc<Worker>| {
        let worker = worker.clone();
        std::thread::spawn(move || {
            let _ = worker.connect_once();
        })
    };
    let first = connect(&worker);
    let done = |worker: &Worker| {
        worker
            .lock_logs()
            .get(&helper)
            .is_some_and(|cursor| cursor.done)
    };
    wait::wait_until("the helper's log to be stored whole", || {
        store.log_next(&helper).unwrap() == 3 && done(&worker)
    });
    // Many log looks (every 20 ms) pass: no second batch.
    let asked = hop.asks();
    wait::wait_until("more log looks", || hop.asks() >= asked + 3);
    assert_eq!(hop.batches(), 1);

    // yardd restarts, reading the same store; the worker connects again.
    let (_, restarted) = listen(&dir, Arc::new(Shared::new(1)));
    *hop.backend.lock().unwrap() = restarted;
    hop.cut();
    first.join().unwrap();
    let asked = hop.asks();
    let second = connect(&worker);
    wait::wait_until("the worker to ask yardd again", || {
        hop.asks() > asked && done(&worker)
    });
    let asked = hop.asks();
    wait::wait_until("more log looks", || hop.asks() >= asked + 3);
    assert_eq!(hop.batches(), 1, "the worker sent the log again");
    let run = store.session_run(&helper).unwrap().unwrap();
    let numbers: Vec<i64> = store
        .session_events(run.id)
        .unwrap()
        .iter()
        .map(|e| e.n)
        .collect();
    assert_eq!(numbers, [0, 1, 2]);
    hop.cut();
    second.join().unwrap();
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
