use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::protocol::{CallError, Message};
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
        clones: dir.join("clones"),
        worktrees: dir.join("worktrees"),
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
    let unknown = format!("{example}\nlanes = 2\n");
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
        workers: Arc::new(Workers::default()),
        silence,
    };
    std::thread::spawn(move || listener.serve(tcp));
    (config, addr)
}

#[test]
fn a_wrong_token_or_other_roots_are_refused() {
    let dir = temp_dir("refused");
    let (_, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, "wrong")).unwrap());
    match worker.connect_once() {
        Err(WorkerError::Refused(reason)) => {
            assert_eq!(reason, "refused")
        }
        other => panic!("not refused: {other:?}"),
    }

    let mut config = worker_config(&dir, &addr, RIGHT);
    config.clones = dir.join("elsewhere");
    let worker = Arc::new(Worker::new(config).unwrap());
    match worker.connect_once() {
        Err(WorkerError::Refused(reason)) => {
            let elsewhere = dir.join("elsewhere").display().to_string();
            let clones = dir.join("clones").display().to_string();
            assert!(
                reason.contains(&elsewhere) && reason.contains(&clones),
                "{reason}"
            );
        }
        other => panic!("not refused: {other:?}"),
    }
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
    assert!(matches!(yardd.call(cancel, 4), Message::Reply { .. }));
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

    let refused =
        crate::dispatcher::admit(&store, &config, &shared, ticket, &mut Default::default())
            .unwrap();
    assert!(refused.unwrap_err().contains("has not registered"));
    assert_eq!(shared.slots.in_use(), 0);

    let worker = Arc::new(Worker::new(worker).unwrap());
    std::thread::spawn(move || worker.connect_once());
    wait_until("the reserve", || shared.lock().awaiting.is_empty());
    assert_eq!(shared.slots.in_use(), 1);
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
  job-r) text='```yard-review\n{\"findings\": [\"P2 widget.txt: the widget is plain\"]}\n```\nSTATUS: DONE' ;;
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

/// yardd's side of one ticket on `example/widgets` whose jobs run in a
/// worker on the same host, with git in process and a fake GitHub.
struct Lane {
    dir: PathBuf,
    config: Config,
    shared: Arc<Shared>,
    store: Store,
    jobs: RemoteJobRunner,
    git: crate::ports::git::live::LiveGit,
    github: crate::ports::github::fake::FakeGitHub,
    /// The worker's state root.
    state: PathBuf,
    ticket: TicketId,
}

impl Lane {
    /// A lane whose repo's check is `check`.
    fn new(name: &str, check: &str) -> Lane {
        let dir = temp_dir(name);
        git(
            &dir,
            &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
        );
        let clone = dir.join("clones/example/widgets");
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
            workers: workers.clone(),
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
        let live =
            crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets")).unwrap();
        let jobs = RemoteJobRunner {
            workers,
            host: "lane-host".to_string(),
            policy: live.jobs,
        };
        let git = crate::ports::git::live::LiveGit::new(&config.clones, &config.worktrees);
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
        let _ = run_pass(ports, &self.config, &self.shared, self.ticket);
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

#[test]
fn a_ticket_runs_through_build_and_check_with_its_jobs_in_the_worker() {
    let lane = Lane::new("e2e", "test -f widget.txt");
    // What follows the push is GitHub's, which this test does not script.
    lane.pass();

    let names = lane.names();
    let through = names.iter().position(|name| name == "check.done");
    assert_eq!(
        through.map(|end| &names[..=end]),
        Some(&["claim.done", "questions.done", "build.done", "check.done"].map(String::from)[..]),
        "{names:?}"
    );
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
fn a_result_error_from_the_worker_ends_the_wait_and_a_running_job_does_not() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let broken = runner_whose_result_is(|id| Message::Error {
        id,
        error: CallError {
            kind: "failed".to_string(),
            message: "delegate watch exploded".to_string(),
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
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT).live();
    config.state = dir.join("yardd-jobs");
    config.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let model = Model {
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
    };
    config.models.insert((JobKind::Build, Tier::Normal), model);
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
        kind: JobKind::Build,
        worktree: dir.join("worktrees/t-1"),
        brief: "Add the widget".to_string(),
        findings: Vec::new(),
        authors: Vec::new(),
        tier: Tier::Normal,
        repair: Some(CheckFailure {
            tests: vec!["x".to_string()],
            log: named,
        }),
        conflict: None,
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
    fn model(&self, kind: JobKind, tier: Tier) -> Option<crate::ports::job_runner::JobModel> {
        self.0.model(kind, tier)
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
        let live =
            crate::cli::live_ports(&self.config, &yard_binary(), Some("example/widgets")).unwrap();
        let remote = RemoteJobRunner {
            workers: self.workers.clone(),
            host: "lane-host".to_string(),
            policy: live.jobs,
        };
        let git =
            crate::ports::git::live::LiveGit::new(&self.config.clones, &self.config.worktrees);
        let github = crate::ports::github::fake::FakeGitHub::new();
        let ports = Ports {
            store: &store,
            github: &github,
            jobs: &DropAtBuild(&remote),
            git: &git,
        };
        run_pass(ports, &self.config, shared, ticket)
    }

    fn main_green(&self, _repo: &str) -> Result<bool, crate::conductor::ConductorError> {
        Ok(true)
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
        &lane.shared,
        lane.ticket,
        &mut Default::default(),
    )
    .unwrap();
    assert!(
        refused.as_ref().unwrap_err().contains("not connected"),
        "{refused:?}"
    );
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
    let _ = fs::remove_dir_all(&dir);
}
