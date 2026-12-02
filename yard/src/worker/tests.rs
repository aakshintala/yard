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
/// `right`, and the console is off.
pub(crate) fn yard_config(dir: &Path, listen: &str) -> Config {
    let token = dir.join("yardd.token");
    fs::write(&token, "right\n").unwrap();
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
    let worker = Arc::new(Worker::new(worker_config(dir, &addr, "right")).unwrap());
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
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = yard_config(dir, &addr);
    let listener = Listener {
        config: config.clone(),
        yard: yard_binary(),
        shared,
        workers: Arc::new(Workers::default()),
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
            assert!(reason.contains("wrong token"), "{reason}")
        }
        other => panic!("not refused: {other:?}"),
    }

    let mut config = worker_config(&dir, &addr, "right");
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
    let worker = worker_config(&dir, &addr, "right");
    let job_dir = worker.state.join(&job.key);
    fs::create_dir_all(&job_dir).unwrap();
    fs::write(job_dir.join("kind"), "build").unwrap();
    fs::write(job_dir.join("lock"), "1 running").unwrap();

    let refused = crate::dispatcher::admit(&store, &config, &shared, ticket, &mut None).unwrap();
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

/// A fake `delegate`: `run` writes `widget.txt` into the `--cwd` worktree and
/// prints a job id; `watch` prints a finished record.
const FAKE_DELEGATE: &str = r#"#!/bin/sh
case "$1" in
run)
  if grep -q yard-questions "$7"; then echo job-q; else echo built > "$5/widget.txt"; echo job-1; fi ;;
watch)
  if [ "$2" = job-q ]; then text='```yard-questions\n{\"questions\": []}\n```\nSTATUS: DONE'; else text='Built.\n\nSTATUS: DONE'; fi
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

#[test]
fn a_ticket_runs_through_build_and_check_with_its_jobs_in_the_worker() {
    use crate::ports::git::live::LiveGit;
    use crate::ports::github::fake::FakeGitHub;
    use crate::service::{Ports, run_pass};

    let dir = temp_dir("e2e");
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
    config.repos.get_mut("example/widgets").unwrap().check = "test -f widget.txt".to_string();
    let workers = Arc::new(Workers::default());
    let listener = Listener {
        config: config.clone(),
        yard: yard_binary(),
        shared: shared.clone(),
        workers: workers.clone(),
    };
    std::thread::spawn(move || listener.serve(tcp));
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, "right")).unwrap());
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
    let live = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets")).unwrap();
    let jobs = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        policy: live.jobs,
    };
    let git = LiveGit::new(&config.clones, &config.worktrees);
    let github = FakeGitHub::new();
    let ports = Ports {
        store: &store,
        github: &github,
        jobs: &jobs,
        git: &git,
    };
    // What follows the push is GitHub's, which this test does not script.
    let _ = run_pass(ports, &config, &shared, ticket);

    let names: Vec<String> = store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    let through = names.iter().position(|name| name == "check.done");
    assert_eq!(
        through.map(|end| &names[..=end]),
        Some(&["claim.done", "questions.done", "build.done", "check.done"].map(String::from)[..]),
        "{names:?}"
    );
    // The jobs ran in the worker's state dir, not yardd's.
    let ran: Vec<String> = fs::read_dir(&state)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert!(ran.iter().any(|key| key.contains("-check-")), "{ran:?}");
    assert!(!config.jobs.state.join(&ran[0]).exists());
    let _ = fs::remove_dir_all(&dir);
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
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", "right").live()),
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
