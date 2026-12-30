//! A worker host removes a job's directories once yardd holds its log whole
//! and its ticket is closed, merged or not; a parked ticket's stay, and so
//! does a job whose log yardd has not stored (D-350-1, D21; t-620).

use super::*;
use crate::StoreConfig;

/// A job dir as the supervisor leaves it once its job ended: `kind`, an
/// `exit` and, for a model job, a log of two events.
fn ended_job(state: &Path, key: &str, kind: &str, log: bool) -> PathBuf {
    let dir = state.join(key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), kind).unwrap();
    if log {
        let end = serde_json::json!({"kind": "end", "at": 2, "status": "DONE"});
        fs::write(dir.join("events.jsonl"), format!("{}{end}\n", said(1))).unwrap();
    }
    fs::write(dir.join("exit"), "0").unwrap();
    dir
}

fn new_ticket(store: &Store, title: &str) -> TicketId {
    store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            tier: Tier::Normal,
            blocked_by: Vec::new(),
        })
        .unwrap()
        .id
}

#[test]
fn a_worker_removes_a_closed_tickets_job_dirs_once_their_logs_are_stored() {
    let dir = temp_dir("job-dirs");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let store = Store::open(&dir.join("yard.db"), Arc::new(SystemClock)).unwrap();
    let merged = new_ticket(&store, "merged");
    let unmerged = new_ticket(&store, "closed without a merge");
    let parked = new_ticket(&store, "parked");
    store.close_ticket(merged).unwrap();
    store.close_ticket(unmerged).unwrap();
    let payload =
        serde_json::json!({"step": "build", "reason": "needs_owner", "seen": "", "logs": []});
    store.append_event(parked, "parked", &payload).unwrap();

    let mut worker = Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap();
    worker.log_every = Duration::from_millis(20);
    let worker = Arc::new(worker);
    let serving = worker.clone();
    let _thread = std::thread::spawn(move || {
        let _ = serving.connect_once();
    });
    let mut yardd = FakeYardd::accept(&listener);

    // Made after the runner started, so it watches none of them.
    let state = worker.config.state.clone();
    let build = format!("t-{}-build-1000-1", merged.0);
    let check = format!("t-{}-check-1000-2", merged.0);
    let unstored = format!("t-{}-build-1000-3", merged.0);
    let fix = format!("t-{}-fix-1000-4", unmerged.0);
    let of_parked = format!("t-{}-build-1000-5", parked.0);
    let gone = [
        ended_job(&state, &build, "build", true),
        ended_job(&state, &check, "check", false),
        ended_job(&state, &format!("{check}-base"), "check", false),
        ended_job(&state, &format!("{check}-rerun"), "check", false),
        ended_job(&state, &fix, "fix", true),
    ];
    let unstored_dir = ended_job(&state, &unstored, "build", true);
    let parked_dir = ended_job(&state, &of_parked, "build", true);

    // yardd stores every log but `unstored`'s, whose batches it answers
    // with 0 each time, as it does for a batch it did not take.
    let deadline = wait::Deadline::new("the closed ticket's job dirs to go");
    while gone.iter().any(|dir| dir.exists()) {
        deadline.left();
        if let Message::LogAppend { job, from, events } = yardd.recv("a log.append") {
            let next = match events.is_empty() || job == unstored {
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
    for key in [&build, &fix] {
        let run = store.session_run(key).unwrap().unwrap();
        assert_eq!(store.session_events(run.id).unwrap().len(), 2, "{key}");
    }
    let run = store.session_run(&of_parked).unwrap().unwrap();
    assert_eq!(store.session_events(run.id).unwrap().len(), 2);
    assert!(store.session_run(&unstored).unwrap().is_none());
    assert!(unstored_dir.exists(), "a job whose log is not stored stays");
    assert!(parked_dir.exists(), "a parked ticket's job dir stays");

    // A recheck later: the parked one stays parked and still stays.
    let mut asked = 0;
    while asked < 2 {
        if let Message::LogAppend { job, events, .. } = yardd.recv("a log.append") {
            if job == of_parked {
                assert!(events.is_empty(), "{events:?}");
                asked += 1;
            }
            let next = store.log_next(&job).unwrap();
            let closed = store.job_ticket_closed(&job).unwrap();
            yardd.send(&Message::LogNext {
                job,
                next,
                closed,
                refused: false,
            });
        }
    }
    assert!(parked_dir.exists());
    assert!(unstored_dir.exists());
    yardd.drop_connection();
}

/// The review worker gets no git calls, so never a `closed/<ticket>`
/// tombstone; its review and verify job dirs still go once the ticket closes
/// and yardd holds their logs, as yardd's `log.next` says closed (t-811).
#[test]
fn the_review_worker_removes_a_closed_tickets_review_and_verify_job_dirs() {
    let dir = temp_dir("job-dirs-review");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let store = Store::open(&dir.join("yard.db"), Arc::new(SystemClock)).unwrap();
    let ticket = new_ticket(&store, "reviewed and closed");
    store.close_ticket(ticket).unwrap();

    let mut config = worker_config(&dir, &addr, RIGHT);
    config.review = true;
    let mut worker = Worker::new(config).unwrap();
    worker.log_every = Duration::from_millis(20);
    let worker = Arc::new(worker);
    let serving = worker.clone();
    let _thread = std::thread::spawn(move || {
        let _ = serving.connect_once();
    });
    let mut yardd = FakeYardd::accept(&listener);

    let state = worker.config.state.clone();
    let review = format!("t-{}-review-1000-1", ticket.0);
    let verify = format!("t-{}-verify-1000-2", ticket.0);
    let gone = [
        ended_job(&state, &review, "review", true),
        ended_job(&state, &verify, "verify", true),
    ];

    // Once yardd has answered each log whole and closed, the worker sends
    // nothing more until its next heartbeat: watch the dirs, not the link.
    let mut answered = std::collections::HashSet::new();
    let deadline = wait::Deadline::new("yardd to store both logs");
    while answered.len() < 2 {
        deadline.left();
        if let Message::LogAppend { job, from, events } = yardd.recv("a log.append") {
            let next = match events.is_empty() {
                true => store.log_next(&job).unwrap(),
                false => store.log_append(&job, from, &events).unwrap(),
            };
            let closed = store.job_ticket_closed(&job).unwrap();
            if next == 2 && closed {
                answered.insert(job.clone());
            }
            yardd.send(&Message::LogNext {
                job,
                next,
                closed,
                refused: false,
            });
        }
    }
    wait::wait_until("the review worker's job dirs to go", || {
        gone.iter().all(|dir| !dir.exists())
    });
    for key in [&review, &verify] {
        let run = store.session_run(key).unwrap().unwrap();
        assert_eq!(store.session_events(run.id).unwrap().len(), 2, "{key}");
    }
    yardd.drop_connection();
}

/// The runner refuses to remove a job that has not ended, and removes
/// nothing of a check whose base run is still going.
#[test]
fn the_runner_removes_no_job_that_has_not_ended() {
    let dir = temp_dir("job-dirs-runner");
    let runner = super::runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let state = dir.join("worker-jobs");
    let running = state.join("t-1-build-1000-1");
    fs::create_dir_all(&running).unwrap();
    fs::write(running.join("lock"), held_lock()).unwrap();
    assert!(runner.remove("t-1-build-1000-1").is_err());
    assert!(running.exists());

    let check = ended_job(&state, "t-1-check-1000-2", "check", false);
    let base = state.join("t-1-check-1000-2-base");
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("lock"), held_lock()).unwrap();
    assert!(runner.remove("t-1-check-1000-2").is_err());
    assert!(check.exists() && base.exists());

    // A running rerun refuses too, with the base ended.
    fs::write(base.join("exit"), "0").unwrap();
    let rerun = state.join("t-1-check-1000-2-rerun");
    fs::create_dir_all(&rerun).unwrap();
    fs::write(rerun.join("lock"), held_lock()).unwrap();
    assert!(runner.remove("t-1-check-1000-2").is_err());
    assert!(check.exists() && base.exists() && rerun.exists());

    fs::write(rerun.join("exit"), "0").unwrap();
    runner.remove("t-1-check-1000-2").unwrap();
    assert!(!check.exists() && !base.exists() && !rerun.exists());
}

/// A job whose supervisor died without an `exit` is lost, and its dirs go
/// like an ended job's.
#[test]
fn the_runner_removes_a_lost_job() {
    let dir = temp_dir("job-dirs-lost");
    let runner = super::runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let state = dir.join("worker-jobs");
    let lost = state.join("t-1-build-1000-1");
    fs::create_dir_all(&lost).unwrap();
    fs::write(
        lost.join("lock"),
        format!("{} {NO_START}", std::process::id()),
    )
    .unwrap();
    runner.remove("t-1-build-1000-1").unwrap();
    assert!(!lost.exists());
}

/// The runner's `events` says when the log ends in an event with no newline,
/// which it leaves out: the worker must not take such a log as whole.
#[test]
fn the_runners_events_flag_a_trailing_partial_event() {
    let dir = temp_dir("job-dirs-partial");
    let runner = super::runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let job = ended_job(&dir.join("worker-jobs"), "t-1-build-1000-1", "build", true);
    fs::remove_file(job.join("exit")).unwrap();
    let ask = || {
        let Ok(super::runner::Answer::Value(value)) = runner.events("t-1-build-1000-1", 2, 1000)
        else {
            panic!("events failed");
        };
        serde_json::from_value::<protocol::EventLines>(value).unwrap()
    };
    assert!(!ask().partial);
    let mut log = fs::read(job.join("events.jsonl")).unwrap();
    log.extend_from_slice(b"{\"kind\":\"sa");
    fs::write(job.join("events.jsonl"), log).unwrap();
    let lines = ask();
    assert!(lines.lines.is_empty() && lines.partial);
}

#[test]
fn an_ended_workers_torn_final_event_is_shipped_and_completed() {
    let dir = temp_dir("job-dirs-ended-tail");
    let runner = super::runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let key = "t-1-build-1000-1";
    let job = ended_job(&dir.join("worker-jobs"), key, "build", true);
    let mut log = fs::read(job.join("events.jsonl")).unwrap();
    log.extend_from_slice(b"{\"kind\":\"sa");
    fs::write(job.join("events.jsonl"), log).unwrap();
    let super::runner::Answer::Value(value) = runner.events(key, 2, 1000).unwrap() else {
        panic!("events failed");
    };
    let lines: protocol::EventLines = serde_json::from_value(value).unwrap();
    assert_eq!(
        lines.lines.len(),
        1,
        "ended job must ship its torn final event: {lines:?}"
    );
    assert_eq!(lines.lines[0]["kind"], "unreadable");
    assert!(!lines.partial, "an ended log can no longer be partial");
}

/// yardd's `log.next` says whether the job's ticket is closed: a parked
/// ticket's is not.
#[test]
fn yardd_says_in_log_next_whether_the_jobs_ticket_is_closed() {
    let dir = temp_dir("log-next-closed");
    let (config, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let open = new_ticket(&store, "open");
    let closed = new_ticket(&store, "closed");
    let job = |ticket| {
        let run = store.start_run(ticket, "lane-host").unwrap();
        store.new_job(run, ticket, JobKind::Build).unwrap().key
    };
    let (of_open, of_closed) = (job(open), job(closed));
    store.close_ticket(closed).unwrap();
    let (mut stream, registered) = register(&dir, &addr);
    assert!(
        matches!(registered, Message::Registered { .. }),
        "{registered:?}"
    );
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut ask = |job: &str| {
        let append = Message::LogAppend {
            job: job.to_string(),
            from: 0,
            events: Vec::new(),
        };
        stream.write_all(append.line().as_bytes()).unwrap();
        loop {
            if let Message::LogNext { closed, .. } = read(&mut reader).unwrap().unwrap() {
                break closed;
            }
        }
    };
    assert!(!ask(&of_open));
    assert!(ask(&of_closed));
}
