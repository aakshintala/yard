use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::protocol::{CallError, GitCall, Message};
use super::*;
use crate::config::{Config, testing};
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::live::CheckOrder;
use crate::ports::job_runner::remote::{RemoteJobRunner, Workers};
use crate::service::Shared;
use crate::service::workers::Listener;
use crate::store::{NewTicket, Store, TicketKind};
use crate::types::{TicketId, Tier};

/// The worker token yardd's config holds in these tests.
pub(crate) const RIGHT: &str = "right-token-of-at-least-32-bytes";

pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-worker-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The `yard` binary, which runs the job supervisor.
pub(crate) fn yard_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.parent().unwrap().parent().unwrap().join("yard")
}

pub(crate) fn worker_config(dir: &Path, yardd: &str, token: &str) -> WorkerConfig {
    let token_file = dir.join("worker.token");
    fs::write(&token_file, format!("{token}\n")).unwrap();
    WorkerConfig {
        yardd: yardd.to_string(),
        host: "lane-host".to_string(),
        token_file,
        yard: yard_binary(),
        delegate: dir.join("bin/delegate"),
        state: dir.join("worker-jobs"),
        check_tmp: dir.join("tmp"),
        // Roots yard.toml does not name: git runs in the worker.
        clones: dir.join("worker/clones"),
        worktrees: dir.join("worker/worktrees"),
        lanes: None,
        builds: None,
    }
}

/// `yard.toml` for `dir`: lane-host runs through a worker with token
/// [`RIGHT`], and the console is off.
pub(crate) fn yard_config(dir: &Path, listen: &str) -> Config {
    let token = dir.join("yardd.token");
    fs::write(&token, format!("{RIGHT}\n")).unwrap();
    let text = testing::text("yard.db")
        .replacen(
            "builds = 1\n",
            &format!("builds = 1\nworker_token = {:?}\n", token),
            1,
        )
        .replacen(
            "backup_keep = 24\n",
            &format!("backup_keep = 24\nworker_listen = \"{listen}\"\n"),
            1,
        );
    Config::parse(&text, dir).unwrap()
}

/// A yardd stand-in: accepts one worker connection and registers it.
struct FakeYardd {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl FakeYardd {
    fn accept(listener: &TcpListener) -> FakeYardd {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let register = read(&mut reader).unwrap().unwrap();
        assert!(matches!(register, Message::Register { .. }), "{register:?}");
        let mut yardd = FakeYardd { stream, reader };
        yardd.send(&Message::Registered {
            lease_secs: 7200,
            stop: Vec::new(),
        });
        yardd
    }

    fn send(&mut self, message: &Message) {
        self.stream.write_all(message.line().as_bytes()).unwrap();
    }

    /// Send a call and read lines until its reply.
    fn call(&mut self, message: Message, id: u64) -> Message {
        self.send(&message);
        loop {
            let line = read(&mut self.reader).unwrap().unwrap();
            match &line {
                Message::Started { id: got, .. }
                | Message::Reply { id: got, .. }
                | Message::Error { id: got, .. }
                    if *got == id =>
                {
                    return line;
                }
                _ => {}
            }
        }
    }

    fn drop_connection(self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// A check order that marks its lane with `ran` and then sleeps.
fn check_order(lane: &Path) -> Order {
    Order {
        kind: JobKind::Check,
        ticket: TicketId(1),
        worktree: lane.to_path_buf(),
        findings: Vec::new(),
        prompt: None,
        model: None,
        check: Some(CheckOrder {
            check: "touch ran; sleep 30".to_string(),
            check_tests: None,
            base_branch: "main".to_string(),
            check_timeout_ms: 60_000,
            check_env: Vec::new(),
        }),
        job_timeout_ms: None,
        resume: None,
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A worker for `dir` connected to a fake yardd, and the fake yardd.
fn connected(
    dir: &Path,
) -> (
    Arc<Worker>,
    TcpListener,
    FakeYardd,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(dir, &addr, RIGHT)).unwrap());
    let serving = worker.clone();
    let thread = std::thread::spawn(move || serving.connect_once().unwrap());
    let yardd = FakeYardd::accept(&listener);
    (worker, listener, yardd, thread)
}

#[test]
fn a_key_names_its_ticket_and_kind() {
    assert_eq!(key_ticket("t-12-build-1000-3"), Some("t-12"));
    assert_eq!(key_kind("t-12-build-1000-3"), Some(JobKind::Build));
    assert_eq!(
        key_kind("t-1-review-behaviour-5-6"),
        Some(JobKind::Behaviour)
    );
    assert_eq!(key_kind("t-1-check-5"), None);
    assert_eq!(key_ticket("x-1-check-1-1"), None);
}

#[test]
fn worker_toml_requires_every_key_refuses_unknown_ones_and_reads_paths_against_the_file() {
    let example = include_str!("../../worker.example.toml");
    let config = WorkerConfig::parse(example, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.state, PathBuf::from("/etc/yard/worker-jobs"));
    assert_eq!(config.token_file, PathBuf::from("/etc/yard/worker.token"));
    assert_eq!(config.delegate, PathBuf::from("delegate"));
    // A path that names a directory, as `./delegate` does, is read against
    // the file; only a bare name is looked up on PATH.
    let beside = example.replacen("delegate = \"delegate\"", "delegate = \"./delegate\"", 1);
    let config = WorkerConfig::parse(&beside, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.delegate, PathBuf::from("/etc/yard/./delegate"));
    let ceilings = format!("{example}\nlanes = 2\nbuilds = 1\n");
    let config = WorkerConfig::parse(&ceilings, Path::new("")).unwrap();
    assert_eq!((config.lanes, config.builds), (Some(2), Some(1)));
    let unknown = format!("{example}\nlane_cap = 2\n");
    let error = WorkerConfig::parse(&unknown, Path::new("")).unwrap_err();
    assert!(error.to_string().contains("unknown field"), "{error}");
    let missing = example.replacen("check_tmp = ", "# check_tmp = ", 1);
    let error = WorkerConfig::parse(&missing, Path::new("")).unwrap_err();
    assert!(
        error.to_string().contains("missing field `check_tmp`"),
        "{error}"
    );
}

/// A yardd listener for `dir`, serving on a fresh loopback port.
fn listen(dir: &Path, shared: Arc<Shared>) -> (Config, String) {
    listen_with(dir, shared, crate::service::workers::SILENCE)
}

/// [`listen`], dropping a worker that sends nothing for `silence`.
fn listen_with(dir: &Path, shared: Arc<Shared>, silence: Duration) -> (Config, String) {
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = yard_config(dir, &addr);
    let listener = Listener {
        config: config.clone(),
        yard: yard_binary(),
        shared,

        silence,
    };
    std::thread::spawn(move || listener.serve(tcp));
    (config, addr)
}

#[test]
fn a_wrong_token_is_refused_and_other_roots_are_not() {
    let dir = temp_dir("refused");
    let (_, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, "wrong")).unwrap());
    match worker.connect_once() {
        Err(WorkerError::Refused(reason)) => {
            assert_eq!(reason, "refused")
        }
        other => panic!("not refused: {other:?}"),
    }

    // The worker's roots are not yard.toml's, and it registers.
    let config = worker_config(&dir, &addr, RIGHT);
    assert_ne!(config.clones, yard_config(&dir, &addr).clones);
    let worker = Arc::new(Worker::new(config).unwrap());
    let serving = worker.clone();
    std::thread::spawn(move || serving.connect_once());
    wait_until("the worker to register", || {
        worker.live.load(Ordering::SeqCst) != 0
    });
    let _ = fs::remove_dir_all(&dir);
}

/// Connect to `addr` and send a `register` for `lane-host`; return yardd's
/// first reply. The stream is returned so the caller decides when it closes.
fn register(dir: &Path, addr: &str) -> (TcpStream, Message) {
    let config = worker_config(dir, addr, RIGHT);
    let mut stream = TcpStream::connect(addr).unwrap();
    let message = Message::Register {
        host: config.host,
        token: RIGHT.to_string(),
        version: protocol::VERSION.to_string(),
        clones: config.clones,
        worktrees: config.worktrees,
        jobs: Vec::new(),
    };
    stream.write_all(message.line().as_bytes()).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    (stream, read(&mut reader).unwrap().unwrap())
}

#[test]
fn a_worker_silent_past_the_limit_is_dropped_so_its_host_can_register_again() {
    let dir = temp_dir("silent");
    let silence = Duration::from_millis(300);
    let (_, addr) = listen_with(&dir, Arc::new(Shared::new(1)), silence);
    // The first connection registers, then goes quiet without closing.
    let (silent, first) = register(&dir, &addr);
    assert!(matches!(first, Message::Registered { .. }), "{first:?}");
    // yardd closes the socket when it drops the worker: block until that
    // event, with a deadline so a missing drop fails the test, not hangs it.
    silent
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut closed = BufReader::new(silent.try_clone().unwrap());
    let end = read(&mut closed);
    let dropped = match &end {
        Ok(None) => true,
        Ok(Some(_)) => false,
        Err(e) => !matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
    };
    assert!(dropped, "yardd did not drop the silent worker: {end:?}");
    // The map entry goes a moment after the close.
    wait_until("the silent worker's host to be free", || {
        let (_second, reply) = register(&dir, &addr);
        match reply {
            Message::Registered { .. } => true,
            Message::Refused { .. } => false,
            other => panic!("unexpected reply: {other:?}"),
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_cancel_before_launch_tombstones_the_key_and_one_after_stops_the_job() {
    let dir = temp_dir("cancel");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected(&dir);
    let state = worker.config.state.clone();

    let key = "t-1-check-1000-1".to_string();
    let cancel = Message::Cancel {
        id: 1,
        key: key.clone(),
        kind: JobKind::Check,
    };
    assert!(matches!(yardd.call(cancel, 1), Message::Reply { .. }));
    for tombstone in [key.clone(), format!("{key}-base")] {
        let lock = fs::read_to_string(state.join(&tombstone).join("lock")).unwrap();
        assert_eq!(lock.trim(), STOPPED, "{tombstone}");
    }
    let launch = Message::Launch {
        id: 2,
        key: key.clone(),
        order: check_order(&lane),
    };
    // The error is the reply to a launch that was refused under the lock, so
    // nothing was started by the time it arrives.
    assert!(matches!(yardd.call(launch, 2), Message::Error { .. }));
    assert!(!lane.join("ran").exists(), "the cancelled job ran");

    let key = "t-1-check-1000-2".to_string();
    let launch = Message::Launch {
        id: 3,
        key: key.clone(),
        order: check_order(&lane),
    };
    assert!(matches!(yardd.call(launch, 3), Message::Started { .. }));
    wait_until("the job to run", || lane.join("ran").exists());
    // While it runs, `result` answers null: not an error.
    let running = Message::Result {
        id: 6,
        key: key.clone(),
    };
    match yardd.call(running, 6) {
        Message::Reply { ok, .. } => assert!(ok.is_null(), "{ok}"),
        other => panic!("{other:?}"),
    }
    let cancel = Message::Cancel {
        id: 4,
        key: key.clone(),
        kind: JobKind::Check,
    };
    let reply = yardd.call(cancel, 4);
    assert!(matches!(reply, Message::Reply { .. }), "{reply:?}");
    assert!(state.join(&key).join("exit").exists());
    let result = Message::Result { id: 5, key };
    match yardd.call(result, 5) {
        Message::Reply { ok, .. } => assert_eq!(ok["state"], "failed", "{ok}"),
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_lets_the_call_in_flight_write_and_answer_before_the_worker_goes() {
    let dir = temp_dir("restart");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = worker.clone();
    let running = std::thread::spawn(move || serving.run());
    let mut yardd = FakeYardd::accept(&listener);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();

    // A cancel waits on the ticket's lock: a call that has yet to write.
    let key = "t-1-check-1000-1".to_string();
    yardd.send(&Message::Cancel {
        id: 1,
        key: key.clone(),
        kind: JobKind::Check,
    });
    wait_until("the cancel to queue on the ticket lock", || {
        worker.queued.load(Ordering::SeqCst) == 1
    });
    yardd.send(&Message::Restart);
    // The drain has found the call in flight and is waiting on it: it is at
    // the boundary, and the worker must stay up until the call answers.
    wait_until("the restart to wait on the call in flight", || {
        worker.drain_waits.load(Ordering::SeqCst) > 0
    });
    assert!(
        !running.is_finished(),
        "the worker went with a call in flight"
    );

    // The order: the call writes its tombstone and answers, then the
    // connection closes, then `run` returns for `cli` to re-exec.
    lock.unlock().unwrap();
    let reply = loop {
        // The worker states its capacity when it connects.
        match read(&mut yardd.reader).unwrap().unwrap() {
            Message::Capacity { .. } => continue,
            other => break other,
        }
    };
    assert!(matches!(reply, Message::Reply { id: 1, .. }), "{reply:?}");
    let lock_file = fs::read_to_string(state.join(&key).join("lock")).unwrap();
    assert_eq!(lock_file.trim(), STOPPED);
    assert_eq!(
        read(&mut yardd.reader).unwrap(),
        None,
        "the connection stays open"
    );
    assert!(running.join().unwrap().is_ok());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_is_one_line_with_nothing_in_it_but_its_type() {
    assert_eq!(Message::Restart.line(), "{\"type\":\"restart\"}\n");
}

#[test]
fn a_launch_held_on_the_ticket_lock_across_a_reconnect_never_starts() {
    let dir = temp_dir("held");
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
        order: check_order(&lane),
    });
    wait_until("the launch to queue on the ticket lock", || {
        worker.queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = std::thread::spawn(move || serving.connect_once().unwrap());
    let _yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    lock.unlock().unwrap();

    wait_until("the queued launch to be handled", || {
        worker.served.load(Ordering::SeqCst) == 1
    });
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!state.join(&key).join("lock").exists(), "the job started");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_restarted_worker_sends_finished_for_a_job_it_did_not_launch() {
    let dir = temp_dir("restarted");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = "while [ ! -f go ]; do sleep 0.05; done".to_string();
    let key = "t-1-check-1000-1".to_string();
    let reply = yardd.call(
        Message::Launch {
            id: 1,
            key: key.clone(),
            order,
        },
        1,
    );
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");

    // The worker process dies; its job's supervisor lives on.
    yardd.drop_connection();
    thread.join().unwrap();
    drop(worker);
    let restarted = Arc::new(
        Worker::new(worker_config(
            &dir,
            &listener.local_addr().unwrap().to_string(),
            RIGHT,
        ))
        .unwrap(),
    );
    let serving = restarted.clone();
    let _again = std::thread::spawn(move || serving.connect_once());
    let mut yardd = FakeYardd::accept(&listener);
    yardd
        .stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    wait_until("the restarted worker to wait on the job", || {
        restarted.lock_watching().contains(&key)
    });
    fs::write(lane.join("go"), "").unwrap();

    loop {
        match read(&mut yardd.reader).expect("no finished within 5 s") {
            Some(Message::Finished { key: got, .. }) => {
                assert_eq!(got, key);
                break;
            }
            Some(_) => {}
            None => panic!("the connection closed"),
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A restarted worker that registers a job dir with no lock yet, as when the
/// last worker died between spawning the supervisor and its lock.
#[test]
fn a_restarted_worker_also_waits_on_a_job_whose_supervisor_has_not_locked_yet() {
    let dir = temp_dir("pending");
    let key = "t-1-check-1000-1";
    let job = dir.join("worker-jobs").join(key);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = worker.clone();
    let _serving = std::thread::spawn(move || serving.connect_once());
    let mut yardd = FakeYardd::accept(&listener);
    yardd
        .stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    wait_until("the worker to wait on the job", || {
        worker.lock_watching().contains(key)
    });
    // The supervisor comes up and locks, as `supervise` does: `<pid> <start
    // time>`, whole. This process stands in for it, so the lock names a live
    // supervisor. The worker must wait on it and not read the job as lost
    // while `exit` is missing: give it many polls (20 ms each) to get it wrong.
    let pid = std::process::id();
    let start = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    let start = String::from_utf8(start.stdout).unwrap();
    fs::write(job.join("lock.tmp"), format!("{pid} {}", start.trim())).unwrap();
    fs::rename(job.join("lock.tmp"), job.join("lock")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    yardd
        .stream
        .set_read_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    while let Ok(message) = read(&mut yardd.reader) {
        assert!(
            !matches!(message, Some(Message::Finished { .. })),
            "finished before the supervisor ended: {message:?}"
        );
    }
    yardd
        .stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    // The supervisor ends: `exit` whole, as it writes it.
    fs::write(job.join("exit.tmp"), "0").unwrap();
    fs::rename(job.join("exit.tmp"), job.join("exit")).unwrap();
    loop {
        match read(&mut yardd.reader).expect("no finished within 5 s") {
            Some(Message::Finished { key: got, ended }) => {
                assert_eq!(got, key);
                assert_eq!(ended.exit, "0");
                break;
            }
            Some(_) => {}
            None => panic!("the connection closed"),
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_worker_hosts_unfinished_job_is_reserved_once_its_worker_registers() {
    let dir = temp_dir("reserve");
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let worker = worker_config(&dir, &addr, RIGHT);
    let job_dir = worker.state.join(&job.key);
    fs::create_dir_all(&job_dir).unwrap();
    fs::write(job_dir.join("kind"), "build").unwrap();
    fs::write(job_dir.join("lock"), "1 running").unwrap();

    /// Admission refuses before any pass or stop.
    struct NoLanes;
    impl crate::service::Lanes for NoLanes {
        fn pass(
            &self,
            _: TicketId,
            _: &Shared,
        ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
            unreachable!("admission refuses")
        }
        fn main_ci(
            &self,
            _: &str,
        ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
            Ok(crate::ports::github::BaseCi::Green)
        }
        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
            unreachable!("admission refuses")
        }
    }
    let admit = crate::dispatcher::admit(
        &store,
        &config,
        &NoLanes,
        &shared,
        ticket,
        None,
        &mut Default::default(),
    );
    let refused = admit.unwrap();
    assert!(refused.unwrap_err().contains("has not registered"));
    assert_eq!(shared.slots("lane-host").in_use(), 0);

    let worker = Arc::new(Worker::new(worker).unwrap());
    std::thread::spawn(move || worker.connect_once());
    wait_until("the reserve", || shared.lock().awaiting.is_empty());
    assert_eq!(shared.slots("lane-host").in_use(), 1);
    let unfinished = store.unfinished_jobs_on("lane-host").unwrap();
    assert_eq!(unfinished.len(), 1, "{unfinished:?}");
    let _ = fs::remove_dir_all(&dir);
}

/// A fake `delegate`. `run` prints a job id by the prompt it is given: a
/// verify prompt is `job-v` and is copied to `verify-prompt.md` in the
/// worktree, a review `job-r`, a question pass `job-q`, a fix `job-f`, and
/// anything else is a build, `job-1`, which writes `widget.txt` into the
/// `--cwd` worktree. `watch` prints a finished record for the id.
const FAKE_DELEGATE: &str = r#"#!/bin/sh
case "$1" in
run)
  if grep -q yard-verify "$7"; then cp "$7" "$5/../verify-prompt.md"; echo job-v
  elif grep -q yard-review "$7"; then echo job-r
  elif grep -q yard-questions "$7"; then echo job-q
  elif grep -q 'Fix review findings' "$7"; then echo job-f
  else echo built > "$5/widget.txt"; echo job-1; fi ;;
watch)
  case "$2" in
  job-q) text='```yard-questions\n{\"questions\": []}\n```\nSTATUS: DONE' ;;
  job-r) text='```yard-review\n{\"findings\": [{\"text\": \"P2 widget.txt: the widget is plain\", \"cause\": \"implementation\"}]}\n```\nSTATUS: DONE' ;;
  job-f) text='[1] refuted: the fix report says plain is the spec\n[2] refuted: the fix report says plain is the spec\nSTATUS: DONE' ;;
  job-v) text='```yard-verify\n{\"open\": [], \"new\": [], \"surveyor\": [], \"preexisting\": []}\n```\nSTATUS: DONE' ;;
  *) text='Built.\n\nSTATUS: DONE' ;;
  esac
  printf '%s\n' "{\"status\":\"DONE\",\"result\":{\"status\":\"DONE\",\"text\":\"$text\"}}" ;;
*) exit 2 ;;
esac
"#;

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A bare `remote.git` in `dir` with one commit on main, and the worker's
/// clone of it as `example/widgets`.
fn seed_repo(dir: &Path) {
    let dir = dir.to_path_buf();
    git(
        &dir,
        &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
    );
    // The clone is the worker's: yard.toml's roots are never made.
    let clone = dir.join("worker/clones/example/widgets");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        &dir,
        &["clone", "--quiet", "remote.git", clone.to_str().unwrap()],
    );
    for (key, value) in [
        ("user.name", "yard test"),
        ("user.email", "yard-test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone, &["config", key, value]);
    }
    fs::write(clone.join("README"), "widgets\n").unwrap();
    git(&clone, &["add", "README"]);
    git(&clone, &["commit", "--quiet", "-m", "first"]);
    git(&clone, &["push", "--quiet", "origin", "main"]);
}

/// yardd's side of one ticket on `example/widgets` whose jobs and git run in
/// a worker on the same host, with a fake GitHub.
struct Lane {
    dir: PathBuf,
    config: Config,
    shared: Arc<Shared>,
    store: Store,
    jobs: RemoteJobRunner,
    git: crate::ports::git::remote::RemoteGit,
    github: crate::ports::github::fake::FakeGitHub,
    /// The worker's state root.
    state: PathBuf,
    ticket: TicketId,
}

impl Lane {
    /// A lane whose repo's check is `check`.
    fn new(name: &str, check: &str) -> Lane {
        let dir = temp_dir(name);
        seed_repo(&dir);
        let delegate = dir.join("bin/delegate");
        fs::create_dir_all(delegate.parent().unwrap()).unwrap();
        fs::write(&delegate, FAKE_DELEGATE).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&delegate, mode).unwrap();

        // yardd's listener, and a worker on the same host.
        let shared = Arc::new(Shared::new(1));
        shared.lock().awaiting.insert("lane-host".to_string());
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let mut config = yard_config(&dir, &addr);
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        config.jobs.delegate = delegate.clone();
        config.repos.get_mut("example/widgets").unwrap().check = check.to_string();
        let workers = shared.workers.clone();
        let listener = Listener {
            config: config.clone(),
            yard: yard_binary(),
            shared: shared.clone(),

            silence: crate::service::workers::SILENCE,
        };
        std::thread::spawn(move || listener.serve(tcp));
        let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
        let state = worker.config.state.clone();
        std::thread::spawn(move || worker.connect_once());
        wait_until("the worker to register", || {
            shared.lock().awaiting.is_empty()
        });

        let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
        let ticket = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "example/widgets".to_string(),
                title: "Add the widget".to_string(),
                body: String::new(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id;
        let live = crate::cli::live_ports(
            &config,
            &yard_binary(),
            Some("example/widgets"),
            &Default::default(),
        )
        .unwrap();
        let git = crate::ports::git::remote::RemoteGit {
            workers: workers.clone(),
            host: "lane-host".to_string(),
            main: "main".to_string(),
        };
        let jobs = RemoteJobRunner {
            workers,
            host: "lane-host".to_string(),
            policy: live.jobs,
        };
        Lane {
            dir,
            config,
            shared,
            store,
            jobs,
            git,
            github: crate::ports::github::fake::FakeGitHub::new(),
            state,
            ticket,
        }
    }

    fn pass(&self) {
        use crate::service::{Ports, run_pass};
        let ports = Ports {
            store: &self.store,
            github: &self.github,
            jobs: &self.jobs,
            git: &self.git,
        };
        let _ = run_pass(ports, &self.config, &self.shared, "lane-host", self.ticket);
    }

    fn events(&self) -> Vec<crate::store::EventRow> {
        self.store.events(self.ticket).unwrap()
    }

    fn names(&self) -> Vec<String> {
        self.events().into_iter().map(|event| event.name).collect()
    }

    /// The payload of the first event named `name`.
    fn payload(&self, name: &str) -> serde_json::Value {
        let event = self.events().into_iter().find(|event| event.name == name);
        event.unwrap_or_else(|| panic!("no {name}")).payload
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Two `ended` calls, each with a runner of its own, find a failed check and
/// both start its base run. A `post-checkout` hook makes `git worktree add`
/// slow and logs where it starts and ends. One add runs, and the base run
/// starts only after it ends.
#[test]
fn concurrent_ended_calls_on_a_failed_check_add_the_base_checkout_once_and_run_after_it() {
    let dir = temp_dir("base-once");
    seed_repo(&dir);
    let worker = Arc::new(Worker::new(worker_config(&dir, "127.0.0.1:1", RIGHT)).unwrap());
    let clone = worker.config.clones.join("example/widgets");
    let worktree = worker.config.worktrees.join("example/widgets/t-1");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "yard/t-1",
            worktree.to_str().unwrap(),
            "origin/main",
        ],
    );
    let log = dir.join("order.log");
    let hook = clone.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let text = format!("#!/bin/sh\necho add-start >> {log:?}\nsleep 1\necho add-end >> {log:?}\n");
    fs::write(&hook, text).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let script = dir.join("check.sh");
    let text = format!(
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then echo base >> {log:?}; fi\n\
         echo 'test widgets::a ... FAILED'\nexit 101\n"
    );
    fs::write(&script, text).unwrap();
    let command = format!("sh {script:?}");
    let mut order = check_order(&worktree);
    order.check = Some(CheckOrder {
        check: command.clone(),
        check_tests: Some(command),
        base_branch: "main".to_string(),
        check_timeout_ms: 60_000,
        check_env: Vec::new(),
    });

    let key = "t-1-check-1000-1";
    // No connection is live, so the launch is for number 0.
    worker.launch(0, key, &order).unwrap();
    wait_until("the check to end", || {
        worker.config.state.join(key).join("exit").exists()
    });
    // Each call finds the failure and starts the base run; the second comes
    // while the first's add is under way.
    let call = |worker: &Arc<Worker>| {
        let worker = worker.clone();
        std::thread::spawn(move || worker.ended(key).map(|ended| ended.map(|e| e.state)))
    };
    let first = call(&worker);
    wait_until("the base checkout to be added", || log.exists());
    let second = call(&worker);
    for ended in [first, second] {
        ended.join().unwrap().unwrap();
    }
    wait_until("the base run to log", || {
        fs::read_to_string(&log).is_ok_and(|text| text.lines().count() >= 3)
    });
    let lines = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines, ["add-start", "add-end", "base"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_ticket_runs_from_claim_to_push_with_its_jobs_and_git_in_the_worker() {
    let lane = Lane::new("e2e", "test -f widget.txt");
    // What follows the push is GitHub's, which this test does not script.
    lane.pass();

    let names = lane.names();
    let through = names.iter().position(|name| name == "push.done");
    let expected = [
        "placed",
        "claim.done",
        "job.model_picked",
        "wip.saved",
        "questions.done",
        "job.model_picked",
        "wip.saved",
        "build.done",
        "job.started",
        "wip.saved",
        "check.done",
        "push.done",
    ];
    assert_eq!(
        through.map(|end| &names[..=end]),
        Some(&expected.map(String::from)[..]),
        "{names:?}"
    );
    // The worktree is under the worker's root, which yard.toml does not name,
    // and the push reached the remote.
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    assert!(
        worktree.starts_with(lane.dir.join("worker/worktrees")),
        "{worktree:?}"
    );
    assert!(!lane.config.clones.exists() && !lane.config.worktrees.exists());
    let pushed = lane.payload("push.done")["commit"]
        .as_str()
        .unwrap()
        .to_string();
    let remote = lane.dir.join("remote.git");
    let has = |what: &str| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args(["cat-file", "-e", what])
            .status()
            .unwrap()
            .success()
    };
    assert!(has(&pushed), "the pushed commit is not on the remote");
    // The fake GitHub merges, and the cleanup ran in the worker too: the
    // worktree and the branch are gone and the ticket is tombstoned.
    assert!(
        names.contains(&"after_merge.branch_deleted".to_string()),
        "{names:?}"
    );
    assert!(
        !has("refs/heads/yard/t-1"),
        "the branch is still on the remote"
    );
    assert!(!worktree.exists(), "{worktree:?}");
    assert!(lane.state.join("closed/t-1").exists());
    // The jobs ran in the worker's state dir; yardd holds only copies of
    // their files.
    let ran: Vec<String> = fs::read_dir(&lane.state)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    let check = ran.iter().find(|key| key.contains("-check-"));
    let check = check.unwrap_or_else(|| panic!("{ran:?}"));
    assert!(lane.state.join(check).join("lock").exists());
    let copy = lane.config.jobs.state.join(check);
    assert!(copy.join("stdout").exists());
    assert!(!copy.join("lock").exists());
}

#[test]
fn a_verify_after_a_fix_reads_the_fix_report_from_yardds_copy() {
    let lane = Lane::new("verify", "test -f widget.txt");
    lane.pass();
    let names = lane.names();
    assert!(names.contains(&"verify.done".to_string()), "{names:?}");

    // The fix's report is a file on yardd's side, not the worker's.
    let fixed = lane.payload("fix.done");
    let report = PathBuf::from(fixed["report"].as_str().unwrap());
    assert!(report.starts_with(&lane.config.jobs.state), "{report:?}");
    assert!(!report.starts_with(&lane.state), "{report:?}");
    let text = fs::read_to_string(&report).unwrap();
    assert!(
        text.contains("the fix report says plain is the spec"),
        "{text}"
    );
    // The verify's prompt carries that report's text.
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    let prompt = fs::read_to_string(worktree.parent().unwrap().join("verify-prompt.md")).unwrap();
    assert!(
        prompt.contains("## Fix report")
            && prompt.contains("the fix report says plain is the spec"),
        "{prompt}"
    );
}

#[test]
fn a_park_after_a_failed_check_names_a_file_on_yardds_side_with_the_checks_output() {
    let lane = Lane::new("park", "echo the check said no; false");
    lane.pass();
    let names = lane.names();
    assert!(names.contains(&"check.failed".to_string()), "{names:?}");
    let parked = lane.payload("parked");
    assert_eq!(parked["reason"], "job_failed", "{parked}");
    let logs: Vec<PathBuf> = parked["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|log| PathBuf::from(log.as_str().unwrap()))
        .collect();
    // Match the job key, not the whole path: run under a yard check, the
    // temp dir is itself named for a check job.
    let check = logs.iter().find(|log| {
        log.strip_prefix(&lane.config.jobs.state)
            .is_ok_and(|key| key.to_string_lossy().contains("-check-"))
    });
    let check = check.unwrap_or_else(|| panic!("{logs:?}"));
    assert!(check.starts_with(&lane.config.jobs.state), "{check:?}");
    assert_eq!(check.file_name().unwrap(), "stdout");
    let output = fs::read_to_string(check).unwrap();
    assert!(output.contains("the check said no"), "{output}");
}

/// A `RemoteJobRunner` on a connection whose worker answers `result` with
/// `answer`.
fn runner_whose_result_is(answer: fn(u64) -> Message) -> RemoteJobRunner {
    use crate::ports::job_runner::remote::Connection;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(Message::Result { id, .. })) = read(&mut reader) {
            replies.write_all(answer(id).line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote");
    RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
    }
}

#[test]
fn with_no_worker_connected_a_wait_lasts_its_timeout_and_a_connection_ends_it() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let dir = temp_dir("absent");
    let absent = RemoteJobRunner {
        workers: Arc::new(Workers::default()),
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
    };
    let started = Instant::now();
    assert_eq!(absent.wait_for(&job, Duration::from_secs(2)).unwrap(), None);
    assert!(
        started.elapsed() >= Duration::from_millis(1900),
        "the wait returned after {:?}",
        started.elapsed()
    );

    // A worker that connects wakes it at once.
    let waiting = Arc::new(absent);
    let waiter = waiting.clone();
    let started = Instant::now();
    let thread = std::thread::spawn(move || waiter.wait_for(&job, Duration::from_secs(30)));
    std::thread::sleep(Duration::from_millis(200));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let connection = Arc::new(crate::ports::job_runner::remote::Connection::new(
        "lane-host",
        client,
    ));
    assert!(waiting.workers.insert(connection));
    assert_eq!(thread.join().unwrap().unwrap(), None);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_result_error_from_the_worker_ends_the_wait_and_a_running_job_does_not() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let broken = runner_whose_result_is(|id| Message::Error {
        id,
        error: CallError {
            kind: "failed".to_string(),
            message: "delegate watch exploded".to_string(),
            wait_secs: None,
        },
    });
    let error = broken
        .wait_for(&job, Duration::from_millis(50))
        .unwrap_err();
    assert!(
        error.to_string().contains("delegate watch exploded"),
        "{error}"
    );
    assert!(broken.result(&job).is_err());

    let running = runner_whose_result_is(|id| Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    assert_eq!(
        running.wait_for(&job, Duration::from_millis(50)).unwrap(),
        None
    );
    let error = running.result(&job).unwrap_err();
    assert!(error.to_string().contains("has not ended"), "{error}");
}

/// A `RemoteJobRunner` whose worker serves a check that ended with `files`,
/// each advertised `short` bytes longer than it is, and the dir it copies
/// into.
fn runner_with_files(
    name: &str,
    files: Vec<(String, Vec<u8>)>,
    short: u64,
) -> (RemoteJobRunner, PathBuf) {
    use crate::ports::job_runner::remote::Connection;
    use crate::ports::job_runner::{JobOutput, JobState};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use protocol::{Ended, Fetched, JobFile};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Result { id, .. } => {
                    let ended = Ended {
                        state: JobState::Failed,
                        exit: "exit 1".to_string(),
                        log: "stdout".to_string(),
                        tokens: None,
                        usage: Default::default(),
                        output: JobOutput::Check {
                            failed: Vec::new(),
                            failed_on_base: Vec::new(),
                            exit: String::new(),
                        },
                        files: files
                            .iter()
                            .map(|(name, data)| JobFile {
                                name: name.clone(),
                                bytes: data.len() as u64 + short,
                            })
                            .collect(),
                    };
                    let ok = serde_json::to_value(ended).unwrap();
                    Message::Reply { id, ok }
                }
                Message::Fetch {
                    id,
                    file,
                    offset,
                    max,
                    ..
                } => {
                    let data = &files.iter().find(|(name, _)| *name == file).unwrap().1;
                    let from = (offset as usize).min(data.len());
                    let to = (from + max as usize).min(data.len());
                    let fetched = Fetched {
                        data: STANDARD.encode(&data[from..to]),
                        eof: to == data.len(),
                    };
                    let ok = serde_json::to_value(fetched).unwrap();
                    Message::Reply { id, ok }
                }
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir(name);
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.state = dir.join("yardd-jobs");
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config.live()),
    };
    (runner, dir)
}

#[test]
fn a_result_copies_the_job_files_to_yardd_keeping_the_last_64_mib_of_a_larger_one() {
    use crate::ports::job_runner::remote::KEEP;

    // The worker's files: `stdout` is 10 bytes over the cap and ends with a
    // marker; `base/stdout` is small.
    let mut big = vec![b'x'; KEEP as usize + 10];
    big[..10].copy_from_slice(b"DROPPED-01");
    let tail = b"LAST-LINE\n";
    let at = big.len() - tail.len();
    big[at..].copy_from_slice(tail);
    let files: Vec<(String, Vec<u8>)> = vec![
        ("stdout".to_string(), big),
        ("base/stdout".to_string(), b"base said no\n".to_vec()),
    ];

    let (runner, dir) = runner_with_files("copy", files, 0);
    let key = "t-1-check-1000-1";
    let result = runner.result(&JobHandle(key.to_string())).unwrap();
    let copy = dir.join("yardd-jobs").join(key);
    assert_eq!(PathBuf::from(&result.log), copy.join("stdout"));
    let kept = fs::read(copy.join("stdout")).unwrap();
    let (note, rest) = kept.split_at(kept.iter().position(|b| *b == b'\n').unwrap() + 1);
    let note = String::from_utf8_lossy(note);
    assert!(note.starts_with("yard: stdout is"), "{note}");
    assert_eq!(rest.len() as u64, KEEP);
    assert!(rest.ends_with(tail));
    assert!(!kept.windows(10).any(|w| w == b"DROPPED-01"));
    let base = fs::read_to_string(copy.join("base/stdout")).unwrap();
    assert_eq!(base, "base said no\n");
    let _ = fs::remove_dir_all(&dir);
}

/// A worker built before a check's output carried its `exit` still sends the
/// supervisor's `exit` beside it: the result carries that one.
#[test]
fn a_check_result_from_an_older_worker_carries_the_exit_it_sent() {
    use crate::ports::job_runner::JobOutput;
    let files = vec![("stdout".to_string(), b"ok\n".to_vec())];
    let (runner, dir) = runner_with_files("old-exit", files, 0);
    let key = "t-1-check-1000-1";
    let result = runner.result(&JobHandle(key.to_string())).unwrap();
    let JobOutput::Check { exit, .. } = result.output else {
        panic!("expected a check's output");
    };
    assert_eq!(exit, "exit 1");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_job_file_that_ends_before_its_advertised_size_fails_the_copy() {
    let files = vec![("text".to_string(), b"half a rep".to_vec())];
    let (runner, dir) = runner_with_files("short", files, 5);
    let key = "t-1-check-1000-1";
    let error = runner.result(&JobHandle(key.to_string())).unwrap_err();
    assert!(error.to_string().contains("ended at 10 of 15"), "{error}");
    assert!(!dir.join("yardd-jobs").join(key).join("text").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// Send a `git` call about t-1 and read its reply.
fn git_call(yardd: &mut FakeYardd, id: u64, call: GitCall) -> Message {
    let base_branch = "main".to_string();
    let ticket = TicketId(1);
    yardd.call(
        Message::Git {
            id,
            ticket,
            base_branch,
            call,
        },
        id,
    )
}

/// The value a `git` call replied with; panics on an error.
fn git_ok<T: serde::de::DeserializeOwned>(yardd: &mut FakeYardd, id: u64, call: GitCall) -> T {
    match git_call(yardd, id, call) {
        Message::Reply { ok, .. } => serde_json::from_value(ok).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// The error message a `git` call replied with; panics on success.
fn git_err(yardd: &mut FakeYardd, id: u64, call: GitCall) -> String {
    match git_call(yardd, id, call) {
        Message::Error { error, .. } => error.message,
        other => panic!("{other:?}"),
    }
}

fn on_remote(dir: &Path, reference: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir.join("remote.git"))
        .args(["rev-parse", "--verify", "--quiet", reference])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn a_push_after_remove_worktree_and_delete_branch_fails_and_the_branch_stays_gone() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("closed");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let branch = "refs/heads/yard/t-1";

    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    assert!(worktree.path.starts_with(dir.join("worker/worktrees")));
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let _: CommitSha = git_ok(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    let wt = worktree.clone();
    let _: CommitSha = git_ok(&mut yardd, 3, GitCall::Push { worktree: wt });
    assert!(on_remote(&dir, branch));

    let removed: Worktree = git_ok(
        &mut yardd,
        4,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    assert_eq!(removed, worktree);
    let deleted: String = git_ok(
        &mut yardd,
        5,
        GitCall::DeleteBranch {
            repo: repo.clone(),
            imported: None,
        },
    );
    assert_eq!(deleted, "yard/t-1");
    assert!(!on_remote(&dir, branch));

    // A late push or worktree from a dead pass brings nothing back.
    let wt = worktree.clone();
    let error = git_err(&mut yardd, 6, GitCall::Push { worktree: wt });
    assert!(error.contains("t-1 is closed"), "{error}");
    let error = git_err(&mut yardd, 7, GitCall::Worktree { repo: repo.clone() });
    assert!(error.contains("t-1 is closed"), "{error}");
    assert!(!on_remote(&dir, branch));
    assert!(!worktree.path.exists());

    // The cleanup calls still succeed, so a close can finish again. A close
    // restarted between the removal and its event retries the save, which
    // finds no worktree and saves nothing.
    let saved: Option<CommitSha> =
        git_ok(&mut yardd, 11, GitCall::SaveClosed { repo: repo.clone() });
    assert_eq!(saved, None);
    assert!(!on_remote(&dir, "refs/yard/closed/t-1"));
    assert!(!worktree.path.exists());
    let _: Worktree = git_ok(
        &mut yardd,
        8,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    let _: String = git_ok(
        &mut yardd,
        9,
        GitCall::DeleteBranch {
            repo,
            imported: None,
        },
    );

    // And a launch for the ticket starts nothing.
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let launch = Message::Launch {
        id: 10,
        key: "t-1-check-1000-1".to_string(),
        order: check_order(&lane),
    };
    match yardd.call(launch, 10) {
        Message::Error { error, .. } => assert!(error.message.contains("t-1 is closed")),
        other => panic!("{other:?}"),
    }
    assert!(!lane.join("ran").exists(), "the job ran");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_git_call_held_on_the_ticket_lock_across_a_reconnect_does_nothing() {
    let dir = temp_dir("git-held");
    seed_repo(&dir);
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();

    yardd.send(&Message::Git {
        id: 1,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        call: GitCall::Worktree {
            repo: "example/widgets".to_string(),
        },
    });
    wait_until("the git call to queue on the ticket lock", || {
        worker.queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = std::thread::spawn(move || serving.connect_once().unwrap());
    let _yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    lock.unlock().unwrap();

    wait_until("the queued git call to be handled", || {
        worker.served.load(Ordering::SeqCst) == 1
    });
    let worktrees = dir.join("worker/worktrees/example/widgets/t-1");
    assert!(!worktrees.exists(), "the worktree was made");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_git_call_for_a_worktree_on_another_tickets_branch_is_refused() {
    use crate::ports::git::Worktree;

    let dir = temp_dir("git-branch");
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let worktree = Worktree {
        path: dir.join("worker/worktrees/example/widgets/t-2"),
        branch: "yard/t-2".to_string(),
    };
    let error = git_err(&mut yardd, 1, GitCall::Push { worktree });
    assert!(error.contains("not t-1's branch"), "{error}");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A worker that names a file of `yardd`'s as a check's log gets it neither
/// as the job's log nor quoted in the repair job's prompt: `result` refuses a
/// log that is not a job file, and `prepare` reads a log only inside
/// `yardd`'s job dirs.
#[test]
fn a_worker_never_gets_a_file_it_names_read_back_in_a_prompt() {
    use crate::ports::job_runner::live::Model;
    use crate::ports::job_runner::remote::Connection;
    use crate::ports::job_runner::{CheckFailure, JobKind, JobOutput, JobSpec, JobState};
    use protocol::Ended;
    use std::sync::mpsc;

    let dir = temp_dir("named-path");
    let secret = dir.join("app-key.pem");
    fs::write(&secret, "SECRET\n").unwrap();
    let named = secret.display().to_string();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let (prompts, prompt) = mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    let log = named.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Result { id, .. } => {
                    let ended = Ended {
                        state: JobState::Failed,
                        exit: "exit 1".to_string(),
                        log: log.clone(),
                        tokens: None,
                        usage: Default::default(),
                        output: JobOutput::Check {
                            failed: vec!["x".to_string()],
                            failed_on_base: Vec::new(),
                            exit: String::new(),
                        },
                        files: Vec::new(),
                    };
                    let ok = serde_json::to_value(ended).unwrap();
                    Message::Reply { id, ok }
                }
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch { id, key, order } => {
                    prompts.send(order.prompt.unwrap_or_default()).unwrap();
                    let handle = key.clone();
                    Message::Started { id, key, handle }
                }
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    // A worker sends its `capacity` first; a connection without one launches
    // nothing.
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        repos: Vec::new(),
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT).live();
    config.state = dir.join("yardd-jobs");
    config.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let model = Model {
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
    };
    config
        .models
        .insert((JobKind::Build, Tier::Normal), vec![model]);
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config),
    };

    let error = runner
        .result(&JobHandle("t-1-check-1000-1".to_string()))
        .unwrap_err();
    assert!(error.to_string().contains("is not a job file"), "{error}");

    let spec = JobSpec {
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Build,
        worktree: dir.join("worktrees/t-1"),
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: Some(CheckFailure {
            tests: vec!["x".to_string()],
            log: named,
        }),
        conflict: None,
        merge_review: None,
    };
    runner.start("t-1-build-1001-2", &spec).unwrap();
    let prompt = prompt.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(prompt.contains("## The local check failed"), "{prompt}");
    assert!(!prompt.contains("SECRET"), "{prompt}");
    let _ = fs::remove_dir_all(&dir);
}

/// The lane's job runner, which drops the host's worker as the build starts.
struct DropAtBuild<'a>(&'a RemoteJobRunner);

impl JobRunner for DropAtBuild<'_> {
    fn pick(
        &self,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.0.pick(spec)
    }
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<JobHandle, PortError> {
        if spec.kind == JobKind::Build
            && let Some(connection) = self.0.workers.get(&self.0.host)
        {
            self.0.workers.remove(&connection);
        }
        self.0.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.0.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.0.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobState, PortError> {
        self.0.wait(job)
    }
    fn wait_for(
        &self,
        job: &JobHandle,
        timeout: Duration,
    ) -> Result<Option<crate::ports::job_runner::JobState>, PortError> {
        self.0.wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.0.result(job)
    }
}

/// Passes over a lane's ticket as `yardd`'s dispatcher runs them, with the
/// worker dropped as the build starts.
struct DroppingLanes {
    config: Config,
    workers: Arc<Workers>,
}

impl crate::service::Lanes for DroppingLanes {
    fn pass(
        &self,
        ticket: TicketId,
        shared: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        use crate::service::{Ports, run_pass};
        let store = Store::open(&self.config.database, Arc::new(SystemClock))?;
        let live = crate::cli::live_ports(
            &self.config,
            &yard_binary(),
            Some("example/widgets"),
            &Default::default(),
        )
        .unwrap();
        let remote = RemoteJobRunner {
            workers: self.workers.clone(),
            host: "lane-host".to_string(),
            policy: live.jobs,
        };
        let git = crate::ports::git::remote::RemoteGit {
            workers: self.workers.clone(),
            host: "lane-host".to_string(),
            main: "main".to_string(),
        };
        let github = crate::ports::github::fake::FakeGitHub::new();
        let ports = Ports {
            store: &store,
            github: &github,
            jobs: &DropAtBuild(&remote),
            git: &git,
        };
        run_pass(ports, &self.config, shared, "lane-host", ticket)
    }

    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        Ok(crate::ports::github::BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!("the test adopts nothing")
    }
}

#[test]
fn a_ticket_whose_worker_drops_at_its_build_waits_and_does_not_park() {
    use crate::conductor::{Outcome, Wait};
    use crate::ports::clock::Clock;

    let lane = Lane::new("host-down", "test -f widget.txt");
    let lanes = DroppingLanes {
        config: lane.config.clone(),
        workers: lane.jobs.workers.clone(),
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    for _ in 0..crate::dispatcher::MAX_ERRORS {
        let report =
            crate::dispatcher::pass(&lanes, &lane.shared, &clock, &lane.config, lane.ticket)
                .unwrap();
        assert!(
            matches!(
                &report.outcome,
                Outcome::Wait { on: Wait::HostDown(host), .. } if host == "lane-host"
            ),
            "{:?}",
            report.outcome
        );
    }
    let names = lane.names();
    assert!(names.contains(&"questions.done".to_string()), "{names:?}");
    assert!(!names.contains(&"build.done".to_string()), "{names:?}");
    assert!(!names.contains(&"parked".to_string()), "{names:?}");

    // Nothing launches on the host until its worker is back.
    let refused = crate::dispatcher::admit(
        &lane.store,
        &lane.config,
        &lanes,
        &lane.shared,
        lane.ticket,
        None,
        &mut Default::default(),
    )
    .unwrap();
    assert!(
        refused.as_ref().unwrap_err().contains("not connected"),
        "{refused:?}"
    );
}

/// A worker for lane-host as a test drives it: registered through yardd's
/// listener at `addr`, it answers `find` with nothing and `launch` with a
/// start, and counts the launches. It sends `capacity` only when told.
struct ScriptedWorker {
    stream: TcpStream,
    launches: Arc<std::sync::atomic::AtomicUsize>,
}

impl ScriptedWorker {
    fn register(dir: &Path, addr: &str) -> ScriptedWorker {
        let (stream, answer) = register(dir, addr);
        assert!(matches!(answer, Message::Registered { .. }), "{answer:?}");
        let launches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (counted, mut replies) = (launches.clone(), stream.try_clone().unwrap());
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        // `register` read `registered` through a reader of its own; yardd
        // sends nothing more before the test's first call.
        std::thread::spawn(move || {
            while let Ok(Some(message)) = read(&mut reader) {
                let reply = match message {
                    Message::Find { id, .. } => Message::Reply {
                        id,
                        ok: serde_json::Value::Null,
                    },
                    Message::Launch { id, key, .. } => {
                        counted.fetch_add(1, Ordering::SeqCst);
                        Message::Started {
                            id,
                            handle: key.clone(),
                            key,
                        }
                    }
                    _ => continue,
                };
                let _ = replies.write_all(reply.line().as_bytes());
            }
        });
        ScriptedWorker { stream, launches }
    }

    fn capacity(&mut self, builds: Option<u32>) {
        let capacity = Message::Capacity {
            lanes: None,
            builds,
            repos: Vec::new(),
        };
        self.stream.write_all(capacity.line().as_bytes()).unwrap();
    }

    fn launches(&self) -> usize {
        self.launches.load(Ordering::SeqCst)
    }
}

/// A runner that connects lane-host's worker, by `connect`, as the first
/// start begins: after the start took its build slot, before it launches.
struct ConnectAtStart<'a> {
    jobs: &'a RemoteJobRunner,
    connect: std::cell::RefCell<Option<Box<dyn FnOnce() + 'a>>>,
}

impl JobRunner for ConnectAtStart<'_> {
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<JobHandle, PortError> {
        if let Some(connect) = self.connect.borrow_mut().take() {
            connect();
        }
        self.jobs.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobState, PortError> {
        self.jobs.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.jobs.result(job)
    }
}

/// lane-host's worker, whose ceiling is `builds = 0`, connects for the
/// first time, or reconnects, while a pass is between jobs: the pass took
/// its build slot on the caps of the moment before, which allow one. No
/// build launches before the worker's `capacity` arrives, nor after.
#[test]
fn a_worker_with_no_builds_that_connects_as_a_build_starts_launches_nothing() {
    use crate::service::gate::Gated;

    for reconnect in [false, true] {
        let dir = temp_dir(&format!("connect-at-start-{reconnect}"));
        let shared = Arc::new(Shared::new(1));
        let (config, addr) = listen(&dir, shared.clone());
        let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
        let ticket = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "example/widgets".to_string(),
                title: "Add the widget".to_string(),
                body: String::new(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id;
        let lease = Duration::from_secs(3600);
        store.claim(ticket, "run@h", lease).unwrap();
        let earlier = reconnect.then(|| {
            // The earlier connection had no builds ceiling.
            let mut worker = ScriptedWorker::register(&dir, &addr);
            worker.capacity(None);
            wait_until("the earlier capacity", || {
                shared
                    .workers
                    .get("lane-host")
                    .is_some_and(|c| c.capacity().is_some())
            });
            worker
        });
        let worker: std::cell::RefCell<Option<ScriptedWorker>> = Default::default();
        let remote = RemoteJobRunner {
            workers: shared.workers.clone(),
            host: "lane-host".to_string(),
            policy: LiveJobRunner::new(worker_config(&dir, &addr, RIGHT).live()),
        };
        let jobs = ConnectAtStart {
            jobs: &remote,
            connect: std::cell::RefCell::new(Some(Box::new(|| {
                if let Some(earlier) = earlier {
                    let gone = shared.workers.get("lane-host").unwrap();
                    earlier.stream.shutdown(std::net::Shutdown::Both).unwrap();
                    wait_until("the earlier connection to drop", || !gone.alive());
                    wait_until("lane-host to be down", || {
                        shared.workers.get("lane-host").is_none()
                    });
                }
                let next = ScriptedWorker::register(&dir, &addr);
                wait_until("the connection", || {
                    shared.workers.get("lane-host").is_some()
                });
                *worker.borrow_mut() = Some(next);
            }))),
        };
        let slots = shared.slots("lane-host");
        let apply_caps =
            || crate::dispatcher::apply_caps(&store, &config, &shared, "lane-host").map(drop);
        let gate = Gated {
            jobs: &jobs,
            slots: &slots,
            starts: &crate::service::gate::Starts::default(),
            apply_caps: &apply_caps,
            store: &store,
            holder: "run@h",
            lease,
            queue: Duration::from_millis(1),
            retry: Duration::from_secs(60),
        };
        let spec = crate::ports::job_runner::JobSpec {
            ticket,
            ticket_kind: TicketKind::Task,
            kind: JobKind::Check,
            worktree: dir.join("lane"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
        };
        let case = format!("reconnect: {reconnect}");
        let before = gate.start("t-1-check-1000-1", &spec);
        assert!(
            matches!(&before, Err(PortError::HostDown { .. })),
            "{case}: {before:?}"
        );
        let mut worker = worker.borrow_mut().take().unwrap();
        assert_eq!(worker.launches(), 0, "{case}");
        assert_eq!(slots.in_use(), 0, "{case}");

        worker.capacity(Some(0));
        wait_until("the capacity", || {
            shared
                .workers
                .get("lane-host")
                .is_some_and(|c| c.capacity().is_some())
        });
        let after = gate.start("t-1-check-1000-2", &spec);
        assert!(
            matches!(&after, Err(PortError::RateLimited { .. })),
            "{case}: {after:?}"
        );
        assert_eq!(worker.launches(), 0, "{case}");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_call_to_a_worker_that_is_gone_or_drops_under_it_fails_with_host_down() {
    use crate::ports::job_runner::remote::Connection;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    // The worker's end reads calls, says which it read, and never answers.
    let (server, _) = listener.accept().unwrap();
    let (read_call, call_read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let _ = read_call.send(message);
        }
    });
    let connection = Arc::new(Connection::new("lane-host", client));
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection.clone()));
    let dir = temp_dir("host-down-call");
    let runner = RemoteJobRunner {
        workers: workers.clone(),
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
    };
    let down = PortError::HostDown {
        host: "lane-host".to_string(),
    };

    // A drop once the worker has the `find`, while it waits on its reply.
    let dropping = connection.clone();
    let dropper = std::thread::spawn(move || {
        let call = call_read.recv().unwrap();
        assert!(matches!(call, Message::Find { .. }), "{call:?}");
        workers.remove(&dropping);
    });
    assert_eq!(runner.find("t-1-build-1000-1"), Err(down.clone()));
    dropper.join().unwrap();

    // No connection at all.
    assert_eq!(runner.find("t-1-build-1000-1"), Err(down.clone()));
    assert_eq!(runner.stop("t-1-build-1000-1"), Err(down.clone()));
    let job = JobHandle("t-1-build-1000-1".to_string());
    assert_eq!(runner.result(&job).unwrap_err(), down);
    // The git port reaches the worker the same way.
    let git = crate::ports::git::remote::RemoteGit {
        workers: runner.workers.clone(),
        host: "lane-host".to_string(),
        main: "main".to_string(),
    };
    use crate::ports::git::Git;
    assert_eq!(git.worktree("example/widgets", TicketId(1)), Err(down));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_tombstone_syncs_every_directory_above_it_even_one_the_ticket_lock_made() {
    let dir = temp_dir("tombstone-sync");
    let state = dir.join("worker-jobs");
    // The ticket's lock is taken first and creates the state root.
    ticket_lock(&state, "t-1").unwrap();
    let synced = write_tombstone(&state.join("closed").join("t-1")).unwrap();
    assert!(state.join("closed/t-1").is_file());
    // `dir` gained the entry `worker-jobs`, so it is synced too, and so is
    // every directory above it.
    assert_eq!(
        synced[..3],
        [state.join("closed"), state.clone(), dir.clone()]
    );
    assert_eq!(synced.last().map(PathBuf::as_path), Some(Path::new("/")));
    let _ = fs::remove_dir_all(&dir);
}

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
            "yardd = {:?}\nhost = \"lane-host\"\ntoken_file = {:?}\nyard = {:?}\ndelegate = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\nworktrees = {:?}\nlanes = {lanes}\n",
            config.yardd,
            config.token_file,
            config.yard,
            config.delegate,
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
    std::thread::spawn(move || serving.connect_once());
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

#[test]
fn a_sighup_while_disconnected_is_applied_before_the_next_connection_sends_capacity() {
    let dir = temp_dir("hup-offline");
    let mut config = worker_config(&dir, "unused", RIGHT);
    config.lanes = Some(1);
    let file = dir.join("worker.toml");
    fs::write(
        &file,
        format!(
            "yardd = \"unused\"\nhost = \"lane-host\"\ntoken_file = {:?}\nyard = {:?}\n\
             delegate = {:?}\nstate = {:?}\ncheck_tmp = {:?}\nclones = {:?}\n\
             worktrees = {:?}\nlanes = 3\nbuilds = 0\n",
            config.token_file,
            config.yard,
            config.delegate,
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
        std::thread::spawn(move || serving.connect_once().unwrap())
    };
    let thread = connect();
    FakeYardd::accept(&listener).drop_connection();
    thread.join().unwrap();
    worker.hup.store(true, Ordering::SeqCst);
    let thread = connect();
    let mut yardd = FakeYardd::accept(&listener);
    // The reconnect's first frame carries the reread ceiling.
    let first = read(&mut yardd.reader).unwrap().unwrap();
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
    std::thread::spawn(move || worker.connect_once());
    wait_until("the slot cap", || shared.slots("lane-host").cap() == 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_worker_starts_on_git_2_40_or_later_and_refuses_an_older_one() {
    assert!(git_new_enough("git version 2.40.0\n").is_ok());
    assert!(git_new_enough("git version 2.50.1 (Apple Git-155)\n").is_ok());
    assert!(git_new_enough("git version 3.0.0\n").is_ok());
    assert!(git_new_enough("git version 2.39.5\n").is_err());
    assert!(git_new_enough("").is_err());
}
