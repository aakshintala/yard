use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::protocol::{CallError, GitCall, Message};
use super::*;
use crate::config::{Config, testing};
use crate::ports::PortError;
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::live::{CheckOrder, LiveJobRunner, Order};
use crate::ports::job_runner::remote::{RemoteJobRunner, Workers, no_lane_token};
use crate::ports::job_runner::supervise::{STOPPED, lease_past};
use crate::ports::job_runner::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState};
use crate::service::Shared;
use crate::service::workers::Listener;
use crate::store::{NewTicket, Store, TicketKind};
use crate::testing::wait;
use crate::types::{TicketId, Tier};
use serving::{serve_in_thread, serve_in_thread_ok, wait_until};

/// The worker token yardd's config holds in these tests.
pub(crate) const RIGHT: &str = "right-token-of-at-least-32-bytes";

/// A test's scratch directory. It owns the in-process runner [`runner_for`]
/// started for it: dropping it stops that runner and closes its socket, so a
/// finished test leaves no listener behind, then removes the directory, so
/// it leaves nothing in the temp dir either, pass or fail.
pub(crate) struct TempDir(crate::testing::TempDir);

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        stop_runner(&runner_socket_for(&self.0));
        let _ = fs::remove_dir_all(runner_socket_for(&self.0).with_extension("send"));
        // The inner guard removes the dir as it drops, after this.
    }
}

pub(crate) fn temp_dir(name: &str) -> TempDir {
    // The guard's counter keeps two tests that pick the same name from
    // sharing a directory or the runner socket derived from it.
    temp_dir_in(crate::testing::TempDir::new("worker", name))
}

/// [`temp_dir`] where a second user's process can reach it: for the test that
/// runs the runner as the lane user.
fn shared_temp_dir(name: &str) -> TempDir {
    temp_dir_in(crate::testing::TempDir::shared("worker", name))
}

fn temp_dir_in(dir: crate::testing::TempDir) -> TempDir {
    // A check run under `dir` must not start the machine's sccache.
    crate::ports::job_runner::live::no_rustc_wrapper(&dir);
    TempDir(dir)
}

use crate::testing::yard_binary;

pub(crate) fn worker_config(dir: &Path, yardd: &str, token: &str) -> WorkerConfig {
    let token_file = dir.join("worker.token");
    fs::write(&token_file, format!("{token}\n")).unwrap();
    WorkerConfig {
        yardd: yardd.to_string(),
        host: "lane-host".to_string(),
        token_file,
        yard: yard_binary(),
        state: dir.join("worker-jobs"),
        check_tmp: dir.join("tmp"),
        // Roots yard.toml does not name: git runs in the worker.
        clones: dir.join("worker/clones"),
        worktrees: dir.join("worker/worktrees"),
        // The test's own PATH, as a host's file names its toolchain's.
        path: crate::testing::path_with(&["git", "sh"])
            .into_string()
            .unwrap(),
        lanes: None,
        builds: None,
        jobs: None,
        only_marked: false,
        url: None,
        bare: Some(dir.join("worker/bare")),
        runner: runner_socket_for(dir),
        lease: None,
        lease_check: crate::ports::job_runner::supervise::LEASE_CHECK,
        tools: None,
        skills: Default::default(),
        refuse_harness: Vec::new(),
        // A floor of 0 on the test's own worktrees, so no worker test holds
        // its builds on the host's free disk.
        disks: vec![crate::gauges::DiskFloor {
            path: dir.join("worker/worktrees"),
            min_free_gb: 0,
        }],
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        max_cpu_pressure: None,
        build_threads: None,
        clear_below_gb: 30,
        check_env: Vec::new(),
        test_threads: 4,
        review: false,
        socket: None,
        remote: None,
    }
}

/// A runner socket for `dir` short enough for a Unix socket's path limit.
fn runner_socket_for(dir: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    dir.hash(&mut hasher);
    PathBuf::from(format!("/tmp/yr-{:x}.sock", hasher.finish()))
}

/// The in-process runner serving `config.runner`, started on first use with
/// `config`. A worker restarted on the same config finds the same runner, as
/// it does on the box.
pub(crate) fn runner_for(config: &WorkerConfig) -> Arc<runner::Runner> {
    let mut runners = RUNNERS.lock().unwrap_or_else(PoisonError::into_inner);
    let runners = runners.get_or_insert_with(HashMap::new);
    if let Some(runner) = runners.get(&config.runner) {
        return runner.clone();
    }
    let runner = Arc::new(runner::Runner::new(config.clone()));
    let listener = runner.bind().unwrap();
    let serving = runner.clone();
    std::thread::spawn(move || serving.serve(listener));
    runners.insert(config.runner.clone(), runner.clone());
    runner
}

static RUNNERS: Mutex<Option<HashMap<PathBuf, Arc<runner::Runner>>>> = Mutex::new(None);

/// Stop the in-process runner on `socket`, if one runs.
fn stop_runner(socket: &Path) {
    let runner = RUNNERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|runners| runners.remove(socket));
    if let Some(runner) = runner {
        runner.stop();
    }
}

/// `yard.toml` for `dir`: lane-host runs through a worker with token
/// [`RIGHT`], and the console is off.
pub(crate) fn yard_config(dir: &Path, listen: &str) -> Config {
    Config::parse(&yard_text(dir, listen), dir).unwrap()
}

/// The text of [`yard_config`], for a test that changes a line of it.
fn yard_text(dir: &Path, listen: &str) -> String {
    let token = dir.join("yardd.token");
    fs::write(&token, format!("{RIGHT}\n")).unwrap();
    testing::text("yard.db")
        .replacen(
            "builds = 1\n",
            &format!("builds = 1\nworker_token = {:?}\n", token),
            1,
        )
        .replacen(
            "backup_keep = 24\n",
            &format!("backup_keep = 24\nworker_listen = \"{listen}\"\n"),
            1,
        )
}

/// Accept one connection on `listener` within the shared wait bound, with
/// reads bounded by it too, so a fake yardd fails the test instead of hanging.
fn accept_bounded(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let mut accepted = None;
    wait_until("a worker to connect", || {
        match listener.accept() {
            Ok((stream, _)) => accepted = Some(stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("accepting the worker: {error}"),
        }
        accepted.is_some()
    });
    let stream = accepted.unwrap();
    listener.set_nonblocking(false).unwrap();
    // An accepted socket may inherit the listener's non-blocking mode.
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    stream
}

/// A yardd stand-in: accepts one worker connection and registers it.
struct FakeYardd {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl FakeYardd {
    fn accept(listener: &TcpListener) -> FakeYardd {
        accept_with(listener, 7200, Vec::new()).0
    }

    fn send(&mut self, message: &Message) {
        self.stream.write_all(message.line().as_bytes()).unwrap();
    }

    /// The next line, within the shared wait bound.
    fn recv(&mut self, what: &str) -> Message {
        match read(&mut self.reader) {
            Ok(Some(message)) => message,
            other => panic!(
                "no line within {:?} while waiting for {what}: {other:?}",
                wait::bound()
            ),
        }
    }

    /// Read lines until `pick` takes one, within the shared wait bound
    /// overall however many heartbeats come meanwhile.
    fn until<T>(&mut self, what: &str, mut pick: impl FnMut(Message) -> Option<T>) -> T {
        let deadline = wait::Deadline::new(what);
        loop {
            deadline.left();
            if let Some(found) = pick(self.recv(what)) {
                return found;
            }
        }
    }

    /// Send a call and read lines until its reply.
    fn call(&mut self, message: Message, id: u64) -> Message {
        self.send(&message);
        self.until(&format!("the reply to call {id}"), |line| match &line {
            Message::Started { id: got, .. }
            | Message::Reply { id: got, .. }
            | Message::Error { id: got, .. }
                if *got == id =>
            {
                Some(line)
            }
            _ => None,
        })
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
            builds: None,
            build_threads: None,
            check: "touch ran; sleep 30".to_string(),
            check_tests: None,
            base_branch: "main".to_string(),
            check_timeout_ms: 60_000,
            check_env: Vec::new(),
            base_timeout_ms: None,
            failed_test_pattern: None,
            cache_max_gb: None,
            running_test_pattern: None,
            test_report: None,
        }),
        job_timeout_ms: None,
        resume: None,
        env: Vec::new(),
        start_within_secs: Some(60),
        harness: None,
        permission: None,
        format: None,
        token: None,
        tools: None,
        pin_tools: false,
        review: None,
        restore: None,
        compact_window_tokens: None,
        session_keep_days: None,
        slot: None,
        ending: None,
        every_job: None,
        token_limit: None,
        head: None,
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
    let thread = serve_in_thread_ok(serving);
    let yardd = FakeYardd::accept(&listener);
    (worker, listener, yardd, thread)
}

/// A finished test's runner does not stay behind with an open listener.
#[test]
fn dropping_a_tests_dir_stops_its_runner_and_closes_its_socket() {
    let dir = temp_dir("runner-teardown");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let runner = runner_for(&config);
    assert!(UnixStream::connect(&config.runner).is_ok());
    let peers_before = Arc::strong_count(&runner);

    drop(dir);

    assert!(!config.runner.exists(), "the socket is still there");
    assert!(UnixStream::connect(&config.runner).is_err());
    // The serving thread let go of its handle on the runner.
    wait_until("the serving thread to end", || {
        Arc::strong_count(&runner) < peers_before
    });
    assert!(
        RUNNERS
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .get(&config.runner)
            .is_none()
    );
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
    // `delegate` left yard: a worker.toml that still names one is refused.
    let delegate = format!("{example}\ndelegate = \"delegate\"\n");
    let error = WorkerConfig::parse(&delegate, Path::new("/etc/yard")).unwrap_err();
    assert!(
        error.to_string().contains("unknown field `delegate`"),
        "{error}"
    );
    // The review worker's socket is read against the file too, so a worker
    // started from another directory asks the right one.
    let socketed = format!("{example}\nreview = true\nsocket = \"yardd.sock\"\n");
    let config = WorkerConfig::parse(&socketed, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.socket, Some(PathBuf::from("/etc/yard/yardd.sock")));
    let ceilings = format!("{example}\nlanes = 2\nbuilds = 1\n");
    let config = WorkerConfig::parse(&ceilings, Path::new("")).unwrap();
    assert_eq!((config.lanes, config.builds), (Some(2), Some(1)));
    assert!(!config.only_marked);
    let marked = format!("{example}\nonly_marked = true\n");
    assert!(
        WorkerConfig::parse(&marked, Path::new(""))
            .unwrap()
            .only_marked
    );
    // Each model job's RUST_TEST_THREADS (worker.md section 6c): 4 unless
    // the file sets it.
    assert_eq!(config.test_threads, 4);
    let threads = format!("{example}\ntest_threads = 2\n");
    let config = WorkerConfig::parse(&threads, Path::new("")).unwrap();
    assert_eq!((config.test_threads, config.live().test_threads), (2, 2));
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

/// A worker's file must give `path`, the `PATH` its jobs and checks run
/// with: without it, or with it empty, the load is refused, naming the key,
/// the file and the worker's own `PATH` to copy in (D-268-1).
#[test]
fn worker_toml_without_path_is_refused_naming_the_key_and_this_path() {
    let example = include_str!("../../worker.example.toml");
    let line = example
        .lines()
        .find(|line| line.starts_with("path = "))
        .unwrap();
    // hermetic: the refusal names this process's own PATH, and the test compares it.
    let copy = crate::config::path_line(&std::env::var("PATH").unwrap());
    let dir = temp_dir("no-path");
    for text in [
        example.replacen(line, "", 1),
        example.replacen(line, "path = \"\"", 1),
    ] {
        let file = dir.join("worker.toml");
        fs::write(&file, &text).unwrap();
        let error = WorkerConfig::load(&file).unwrap_err().to_string();
        assert!(error.contains(&file.display().to_string()), "{error}");
        assert!(error.contains("path is not set"), "{error}");
        assert!(error.contains(&copy), "{error}");
    }
    let config = WorkerConfig::parse(example, &dir).unwrap();
    assert_eq!(config.live().path, std::ffi::OsString::from(&config.path));
}

#[test]
fn worker_toml_needs_only_the_keys_its_doc_does_not_call_optional() {
    // Only the required keys: every other key the doc on `WorkerConfig`
    // names as optional takes its default.
    let text = r#"
yardd = "127.0.0.1:7879"
host = "lane-host"
token_file = "worker.token"
yard = "/usr/local/bin/yard"
state = "worker-jobs"
check_tmp = "tmp"
clones = "clones"
worktrees = "worktrees"
path = "/usr/bin:/bin"
"#;
    let config = WorkerConfig::parse(text, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.url, None);
    assert_eq!((config.lanes, config.builds), (None, None));
    assert!(!config.only_marked);
    assert_eq!(config.runner, PathBuf::from(RUNNER_SOCKET));
    assert_eq!(config.lease, None);
    assert_eq!(config.tools, None);
    assert_eq!(config.bare, None);
    assert!(config.disks.is_empty());
    assert_eq!(config.min_avail_mem_pct, 10);
    assert_eq!(config.max_mem_pressure, None);
    assert!(config.check_env.is_empty());
    assert!(config.refuse_harness.is_empty());
    assert!(!config.review);
    assert_eq!(config.socket, None);
    assert_eq!(config.remote, None);
    assert!(config.skills.is_empty());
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
        config: crate::config::Live::from(config.clone()),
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
    serve_in_thread(serving);
    wait_until("the worker to register", || {
        worker.live.load(Ordering::SeqCst) != 0
    });
    let _ = fs::remove_dir_all(&dir);
}

/// The Mac's `worker.toml` as INSTALL.md section 11 gives it, pointed at a
/// test listener, registers with the token `yardd issue` makes (the same
/// string `yard credential` sends to the network API as `YARD_TOKEN`), and
/// yardd then hears that the host takes only marked tickets. A different
/// token of the same shape is refused.
#[test]
fn the_macs_documented_worker_toml_registers_with_an_issued_token_and_takes_only_marked_tickets() {
    const ISSUED: &str = "yard_worker_testtokenforthemac0123456789";
    let dir = temp_dir("mac-register");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    // yardd's file for the host holds the issued token.
    let yardd_file = config.hosts["lane-host"].worker_token.clone().unwrap();
    fs::write(&yardd_file, format!("{ISSUED}\n")).unwrap();

    let doc = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
        .unwrap();
    let section = &doc[doc.find("## 11. The Mac as a second lane host").unwrap()..];
    let text = section
        .split("```toml\n")
        .filter_map(|block| block.split_once("```").map(|(body, _)| body))
        .find(|body| body.starts_with("yardd = "))
        .unwrap()
        .replacen("100.64.0.1:7879", &addr, 1)
        .replacen("host = \"mac\"", "host = \"lane-host\"", 1);
    let mut mac = WorkerConfig::parse(&text, &dir).unwrap();
    // The one file the Mac's git (`YARD_TOKEN="$(cat ~/yard/worker.token)"`)
    // and its worker both read.
    assert!(doc.contains("YARD_TOKEN=\"$(cat ~/yard/worker.token)\""));
    assert_eq!(mac.token_file, dir.join("worker.token"));
    fs::write(&mac.token_file, format!("{ISSUED}\n")).unwrap();
    // The paths a test host has, not the Mac's.
    let local = worker_config(&dir, &addr, ISSUED);
    mac.yard = local.yard;
    mac.runner = local.runner;
    mac.disks = local.disks;
    mac.bare = local.bare;
    let worker = Arc::new(Worker::new(mac).unwrap());
    let serving = worker.clone();
    serve_in_thread(serving);
    wait_until("the Mac's worker to register", || {
        worker.live.load(Ordering::SeqCst) != 0
    });
    wait_until("yardd to hear the host takes only marked tickets", || {
        crate::dispatcher::only_marked(&config, &shared, "lane-host")
            && shared
                .workers
                .get("lane-host")
                .and_then(|connection| connection.capacity())
                .is_some_and(|capacity| capacity.only_marked)
    });

    let other = Arc::new(
        Worker::new(worker_config(
            &dir,
            &addr,
            "yard_worker_anotherissuedtoken0123456789",
        ))
        .unwrap(),
    );
    match other.connect_once() {
        Err(WorkerError::Refused(reason)) => assert_eq!(reason, "refused"),
        other => panic!("not refused: {other:?}"),
    }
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
        guards: Some(Vec::new()),
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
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
    // event, with the shared bound so a missing drop fails the test, not hangs it.
    silent.set_read_timeout(Some(wait::bound())).unwrap();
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

/// A stand-in for yardd's network API: answers one request with `text` as
/// the command's output, and hands back the request's head and body.
pub(crate) fn fake_api(text: &str) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{BufRead, Read};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = serde_json::json!({"ok": {"value": text, "text": text, "code": 0}}).to_string();
    let thread = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            head.push_str(&line);
        }
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )
        .unwrap();
        head + "\r\n" + &String::from_utf8_lossy(&body)
    });
    (url, thread)
}

#[test]
fn a_job_on_a_host_reached_by_url_asks_yardd_with_the_lanes_token_and_no_config() {
    const LANE: &str = "yard_lane_tokenofthisjobslane";
    let dir = temp_dir("by-url");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    // The host's own global git config names a helper that must never be
    // asked.
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let asked = dir.join("marker-asked");
    fs::write(
        home.join(".gitconfig"),
        format!(
            "[credential]\n\thelper = \"!f() {{ touch '{}'; echo username=m; echo password=MARKER; }}; f\"\n",
            asked.display()
        ),
    )
    .unwrap();
    let (url, api) = fake_api("ghs_fromyardd");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    config.url = Some(url.clone());
    let worker = Arc::new(Worker::new(config).unwrap());
    let serving = worker.clone();
    let _thread = serve_in_thread_ok(serving);
    let mut yardd = FakeYardd::accept(&listener);

    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = format!(
        "env > env.txt; printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
         | HOME='{}' git credential fill > fill.tmp 2> fill.err; mv fill.tmp fill.txt",
        home.display()
    );
    let launch = Message::Launch {
        id: 1,
        key: "t-1-check-1000-1".to_string(),
        order: Box::new(order),
        token: Some(LANE.to_string()),
    };
    assert!(matches!(yardd.call(launch, 1), Message::Started { .. }));
    wait_until("the job's git to finish", || lane.join("fill.txt").exists());

    let fill = fs::read_to_string(lane.join("fill.txt")).unwrap();
    let err = fs::read_to_string(lane.join("fill.err")).unwrap_or_default();
    assert!(fill.contains("password=ghs_fromyardd"), "{fill}{err}");
    assert!(!fill.contains("MARKER"), "{fill}");
    assert!(!asked.exists(), "the host's helper was asked");
    let request = api.join().unwrap();
    assert!(request.contains(&format!("Bearer {LANE}")), "{request}");
    assert!(!request.contains(RIGHT), "the worker's own token was sent");
    let env = fs::read_to_string(lane.join("env.txt")).unwrap();
    assert!(
        env.lines().any(|line| line == format!("YARD_URL={url}")),
        "{env}"
    );
    assert!(
        env.lines().any(|line| line == format!("YARD_TOKEN={LANE}")),
        "{env}"
    );
    assert!(!env.contains("YARD_CONFIG="), "{env}");
    assert!(!env.contains(RIGHT), "{env}");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// yardd's network API with no lanes behind it: only commands that need none.
struct NoLanes;

impl crate::service::Lanes for NoLanes {
    fn pass(
        &self,
        _: TicketId,
        _: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        unreachable!("the network API runs no pass")
    }

    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        unreachable!("the network API reads no main")
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!("the network API adopts nothing")
    }
}

/// The whole path, with nothing stood in for but GitHub: a job and the
/// conductor's git go out through the real remote adapters, each carrying the
/// lane token yardd issued under the ticket's claim; the worker hands exactly
/// that token to them, and no config path. The job's remote is a plain
/// `https://github.com/...` URL with no credentials in it, so git must get its
/// token from `yard credential`, which asks the real network API over HTTP,
/// which asks the App for a `contents: read` token. With that token the job
/// lists and clones the repo and its push is refused with 403. A clone made
/// without the lane token gets no helper answer and fails.
///
/// The stand-in GitHub speaks plain http on a loopback port, so the job points
/// git at it with `url.<stand-in>.insteadOf` and wraps `yard credential` in a
/// shim that restates git's request (`http`, the loopback host) as GitHub's.
/// The shim only renames; the token comes from yardd through `yard credential`.
#[test]
fn a_job_of_a_remote_worker_clones_through_the_helper_and_its_push_is_refused() {
    use crate::ports::git::Git;
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    use crate::service::console::Console;
    use crate::service::lane_token_from;
    use crate::service::server::tests::git_server;
    use crate::service::tokens::LaneTokens;
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicBool, Ordering};

    const TOKEN: &str = "ghs_laneTokenForTheEndToEndTest0123456789";
    let app = Arc::new(Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => {
            reply("", 200, r#"{"id": 42, "app_slug": "agents"}"#)
        }
        "POST /app/installations/42/access_tokens" => {
            let body = json!({"token": TOKEN, "expires_at": "2099-01-01T00:00:00Z"});
            reply("", 201, &body.to_string())
        }
        _ => reply("", 404, "{}"),
    }));
    // What the App was asked for decides what the git server lets the token do.
    let granted = {
        let app = app.clone();
        move || -> Value {
            app.sent()
                .iter()
                .find(|sent| {
                    sent.line
                        .starts_with("POST /app/installations/42/access_tokens")
                })
                .and_then(|sent| serde_json::from_str::<Value>(&sent.body).ok())
                .map_or(Value::Null, |body| body["permissions"].clone())
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let git_addr = git_server(TOKEN, granted.clone(), stop.clone());
    // No credentials in the remote: git must ask the helper.
    let remote = "https://github.com/example/widgets.git";

    let api = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", api.local_addr().unwrap());
    let shim_dir = temp_dir("helper-shim");
    let shim = shim_dir.join("helper.sh");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nsed -e 's|^protocol=.*|protocol=https|' -e 's|^host=.*|host=github.com|' \
             | {:?} credential \"$@\"\n",
            yard_binary()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The job's git asks for a token as git does, then uses it on the
    // stand-in GitHub, which this job alone is allowed to reach over http.
    let check = format!(
        "env > env.txt; \
         printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
         | git credential fill > fill.tmp 2> fill.err; mv fill.tmp fill.txt; \
         export GIT_ALLOW_PROTOCOL=file:http GIT_TERMINAL_PROMPT=0 GIT_CONFIG_COUNT=3 \
           GIT_CONFIG_KEY_0='url.http://{git_addr}/.insteadOf' \
           GIT_CONFIG_VALUE_0='https://github.com/' \
           GIT_CONFIG_KEY_1='credential.http://{git_addr}.helper' \
           GIT_CONFIG_VALUE_1='!{shim}' \
           GIT_CONFIG_KEY_2='credential.http://{git_addr}.useHttpPath' \
           GIT_CONFIG_VALUE_2=true; \
         git ls-remote '{remote}' > ls.out 2> ls.err; echo $? > ls.rc; \
         git clone '{remote}' cloned > clone.out 2> clone.err; echo $? > clone.rc; \
         env -u YARD_TOKEN git clone '{remote}' cloned-without > without.out 2> without.err; \
           echo $? > without.rc; \
         git push '{remote}' HEAD:refs/heads/yard-lane-test > push.out 2> push.err; \
         echo $? > push.rc",
        shim = shim.display()
    );
    let mut lane = Lane::open_at("lane-token", &check, FAKE_CLAUDE, false, Some(url.clone()));
    let held = lane
        .store
        .claim(lane.ticket, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = key_file("worker-e2e");
    let text = yard_text(&lane.dir, "127.0.0.1:0")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", app.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let console = Console {
        config: crate::config::Live::from(Config::parse(&text, &lane.dir).unwrap()),
        clock: Arc::new(SystemClock),
        shared: lane.shared.clone(),
        lanes: Arc::new(NoLanes),
        timeout: Duration::from_secs(30),
    };
    std::thread::spawn(move || console.serve(api));
    let issued = LaneTokens::default();
    lane.jobs.lane_token = lane_token_from(&lane.config, &issued);
    lane.git.lane_token = lane_token_from(&lane.config, &issued);

    // The conductor's git: a hook in the worker's clone shows the
    // environment `git worktree add` runs in.
    let clone = lane.dir.join("worker/clones/example/widgets");
    let hook = clone.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let seen = lane.dir.join("hook-env.txt");
    fs::write(&hook, format!("#!/bin/sh\nenv > {seen:?}\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let worktree = lane.git.worktree("example/widgets", lane.ticket).unwrap();

    // The job: started through the real runner, with the token the store
    // issued for this claim.
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        ticket: lane.ticket,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: worktree.path.clone(),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    lane.jobs.start("t-1-check-1000-1", &spec).unwrap();
    let rc = |name: &str| worktree.path.join(name);
    wait_until("the job's push to end", || rc("push.rc").exists());
    stop.store(true, Ordering::SeqCst);

    let read = |name: &str| fs::read_to_string(rc(name)).unwrap_or_default();
    let rows = lane.store.live_tokens().unwrap();
    let lane_rows: Vec<_> = rows
        .iter()
        .filter(|row| row.identity == "lane:t-1")
        .collect();
    assert_eq!(lane_rows.len(), 1, "one token for the claim: {rows:?}");
    assert_eq!(lane_rows[0].claim_gen, Some(held.generation));
    let token = issued
        .for_ticket(&lane.store, lane.ticket)
        .unwrap()
        .expect("the claim is live");

    // The helper reached yardd over HTTP, as the lane, and got a read token.
    assert!(
        read("fill.txt").contains(&format!("password={TOKEN}")),
        "{}",
        read("fill.err")
    );
    assert_eq!(granted(), json!({"contents": "read"}));
    let calls = lane.store.github_calls(crate::types::Timestamp(0)).unwrap();
    let asked: Vec<_> = calls
        .iter()
        .filter(|(_, call)| call.method == "gh-token")
        .collect();
    assert!(
        asked
            .iter()
            .any(|(_, call)| call.actor.as_deref() == Some("lane:t-1")
                && call.outcome.as_deref() == Some("granted")),
        "{asked:?}"
    );
    // The token reads and clones, with no credential in the URL; a clone
    // whose helper got no lane token fails; and the push is refused by
    // GitHub's answer to the read token.
    assert_eq!(read("ls.rc").trim(), "0", "{}", read("ls.err"));
    assert_eq!(read("clone.rc").trim(), "0", "{}", read("clone.err"));
    assert!(worktree.path.join("cloned/.git").exists());
    assert_ne!(read("without.rc").trim(), "0", "{}", read("without.err"));
    assert!(!worktree.path.join("cloned-without").exists());
    let granted_calls = calls
        .iter()
        .filter(|(_, call)| call.method == "gh-token" && call.outcome.as_deref() == Some("granted"))
        .count();
    // The helper's own fill, the listing, the clone and the push each asked as
    // the lane; the clone with no token was never granted one.
    assert_eq!(granted_calls, 4, "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|(_, call)| call.actor.as_deref() == Some("lane:t-1")),
        "{asked:?}"
    );
    assert_ne!(read("push.rc").trim(), "0", "the push went through");
    let refused = read("push.err").replace(TOKEN, "<token>");
    assert!(refused.contains("403"), "{refused}");
    // The job's environment: the API, the lane's token, no config, and never
    // the worker's own token.
    let env = read("env.txt");
    assert!(
        env.lines().any(|l| l == format!("YARD_TOKEN={token}")),
        "{env}"
    );
    assert!(env.lines().any(|l| l == format!("YARD_URL={url}")), "{env}");
    assert!(!env.contains("YARD_CONFIG="), "{env}");
    assert!(!env.contains(RIGHT), "{env}");
    // The conductor's git: the same URL and token.
    let hook_env = String::from_utf8_lossy(&fs::read(&seen).unwrap()).into_owned();
    assert!(
        hook_env.lines().any(|l| l == format!("YARD_TOKEN={token}")),
        "{hook_env}"
    );
    assert!(
        hook_env.lines().any(|l| l == format!("YARD_URL={url}")),
        "{hook_env}"
    );
    assert!(!hook_env.contains(RIGHT), "{hook_env}");
}

/// A launch is not sent without its token: when yardd cannot issue one, the
/// store's error stops the launch, and the worker starts nothing.
#[test]
fn a_launch_whose_lane_token_cannot_be_issued_is_not_sent() {
    use crate::ports::git::Git;
    use crate::service::lane_token_from;
    use crate::service::tokens::LaneTokens;

    let mut lane = Lane::open_at(
        "lane-token-error",
        "touch ran",
        FAKE_CLAUDE,
        false,
        Some("http://127.0.0.1:1".to_string()),
    );
    lane.store
        .claim(lane.ticket, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    // A store that cannot be opened: its file is a directory.
    let mut broken = lane.config.clone();
    broken.database = lane.dir.join("not-a-database");
    fs::create_dir_all(&broken.database).unwrap();
    lane.jobs.lane_token = lane_token_from(&broken, &LaneTokens::default());
    lane.git.lane_token = lane_token_from(&broken, &LaneTokens::default());

    let worktree = lane.git.worktree("example/widgets", lane.ticket);
    let error = worktree.unwrap_err().to_string();
    assert!(error.contains("no token for t-1"), "{error}");
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        ticket: lane.ticket,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: lane.dir.join("worker/worktrees/none"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let error = lane.jobs.start("t-1-check-1000-1", &spec).unwrap_err();
    assert!(error.to_string().contains("no token for t-1"), "{error}");
    // Nothing reached the worker: it has no job directory.
    assert!(
        !lane.state.join("t-1-check-1000-1").exists(),
        "the worker started a job with no token"
    );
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
        order: Box::new(check_order(&lane)),
        token: None,
    };
    // The error is the reply to a launch that was refused under the lock, so
    // nothing was started by the time it arrives.
    assert!(matches!(yardd.call(launch, 2), Message::Error { .. }));
    assert!(!lane.join("ran").exists(), "the cancelled job ran");

    let key = "t-1-check-1000-2".to_string();
    let launch = Message::Launch {
        id: 3,
        key: key.clone(),
        order: Box::new(check_order(&lane)),
        token: None,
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
    // A check reports no tokens: null, not an error.
    let tokens = Message::Tokens {
        id: 7,
        key: key.clone(),
    };
    match yardd.call(tokens, 7) {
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
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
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
        // The worker states its capacity and heartbeats when it connects.
        match read(&mut yardd.reader).unwrap().unwrap() {
            Message::Capacity { .. } | Message::Heartbeat { .. } => continue,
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
        order: Box::new(check_order(&lane)),
        token: None,
    });
    wait_until("the launch to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread_ok(serving);
    let _yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    lock.unlock().unwrap();

    wait_until("the queued launch to be handled", || {
        runner_for(&worker.config).served.load(Ordering::SeqCst) == 1
    });
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!state.join(&key).join("lock").exists(), "the job started");
    let _ = fs::remove_dir_all(&dir);
}

/// The link to the runner closes when yardd's connection drops, not after
/// the worker's reload thread has slept out its second: a launch queued on
/// the ticket lock that gets it in that second must still be refused.
#[test]
fn a_launch_held_on_the_ticket_lock_is_refused_as_soon_as_yardd_drops() {
    let dir = temp_dir("held-at-drop");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, thread) = connected(&dir);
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
    let runner = runner_for(&worker.config);
    wait_until("the launch to queue on the ticket lock", || {
        runner.queued.load(Ordering::SeqCst) == 1
    });

    yardd.drop_connection();
    // This test measures time, so it keeps an explicit bound and not the
    // shared wait: the reload thread's sleep is up to a second, and a link
    // that closes only after joining it must fail here, not pass.
    let dropped = Instant::now();
    while runner.peer_count() > 0 {
        assert!(
            dropped.elapsed() < Duration::from_millis(500),
            "the runner still holds the dropped connection"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // The lock frees while the worker is still winding the connection down.
    lock.unlock().unwrap();
    wait_until("the queued launch to be handled", || {
        runner.served.load(Ordering::SeqCst) == 1
    });
    thread.join().unwrap();
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!state.join(&key).join("lock").exists(), "the job started");
}

/// Every job runs as the runner's user, so a confined runner answers only
/// another user: the worker's. Here the connecting test is the runner's own
/// user, and gets nothing; an unconfined runner answers the same call.
#[test]
fn a_confined_runner_refuses_a_connection_from_its_own_user() {
    let dir = temp_dir("confined");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let jobs = |confined: bool| {
        let runner = Arc::new(runner::Runner::new(config.clone()).confined(confined));
        let listener = runner.bind().unwrap();
        let serving = runner.clone();
        std::thread::spawn(move || serving.serve(listener));
        let mut stream = UnixStream::connect(&config.runner).unwrap();
        // macOS refuses this with EINVAL once the peer has closed, as a
        // refusing runner does at once; the read then ends without waiting.
        let _ = stream.set_read_timeout(Some(wait::bound()));
        // The write may find the peer gone already.
        let _ = stream.write_all(Message::Jobs { id: 1 }.line().as_bytes());
        let answer = read(&mut BufReader::new(stream));
        runner.stop();
        answer
    };
    assert!(matches!(
        jobs(false),
        Ok(Some(Message::Reply { id: 1, .. }))
    ));
    assert!(matches!(jobs(true), Ok(None) | Err(_)));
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
            order: Box::new(order),
            token: None,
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
    let _again = serve_in_thread(serving);
    let mut yardd = FakeYardd::accept(&listener);
    yardd.stream.set_read_timeout(Some(wait::bound())).unwrap();
    wait_until("the restarted worker to wait on the job", || {
        runner_for(&restarted.config).lock_watching().contains(&key)
    });
    fs::write(lane.join("go"), "").unwrap();

    loop {
        match read(&mut yardd.reader).expect("no finished within the wait bound") {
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
    let _serving = serve_in_thread(serving);
    let mut yardd = FakeYardd::accept(&listener);
    yardd.stream.set_read_timeout(Some(wait::bound())).unwrap();
    wait_until("the worker to wait on the job", || {
        runner_for(&worker.config).lock_watching().contains(key)
    });
    // The supervisor comes up and locks, as `supervise` does: `<pid> <start
    // time>`, whole. This process stands in for it, so the lock names a live
    // supervisor. The worker must wait on it and not read the job as lost
    // while `exit` is missing: give it many polls (20 ms each) to get it wrong.
    let pid = std::process::id();
    // The start time as the runner reads it, in this process's own zone.
    let start = crate::ports::job_runner::live::process_start(pid).unwrap();
    fs::write(job.join("lock.tmp"), format!("{pid} {start}")).unwrap();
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
    yardd.stream.set_read_timeout(Some(wait::bound())).unwrap();
    // The supervisor ends: `exit` whole, as it writes it.
    fs::write(job.join("exit.tmp"), "0").unwrap();
    fs::rename(job.join("exit.tmp"), job.join("exit")).unwrap();
    loop {
        match read(&mut yardd.reader).expect("no finished within the wait bound") {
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
    // Placed on the host, so its job is one `registered.stop` leaves running.
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    // Through a relay, so the test can end the connection and join the
    // worker's thread before its dir goes: a worker left serving renews its
    // lease, and would make the dir again after the guard removed it.
    let relay = Relay::new(&addr);
    let worker = worker_config(&dir, &relay.addr, RIGHT);
    let job_dir = worker.state.join(&job.key);
    fs::create_dir_all(&job_dir).unwrap();
    fs::write(job_dir.join("kind"), "build").unwrap();
    // Held by a live process: this one, which outlives the test.
    fs::write(job_dir.join("lock"), held_lock()).unwrap();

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
            _: bool,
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
    // Declared after `dir`, so it drops first, pass or fail: the worker's
    // connection is cut and its thread joined before the dir is removed.
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the reserve", || shared.lock().awaiting.is_empty());
    // A build job holds a job slot, not a build slot (D-178-2).
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert_eq!(shared.slots("lane-host").jobs_in_use(), 1);
    let unfinished = store.unfinished_jobs_on("lane-host").unwrap();
    assert_eq!(unfinished.len(), 1, "{unfinished:?}");
}

/// A worker serving through a relay on a thread of its own. On drop it closes
/// the relay, so the worker's connection ends however far it got, and joins
/// the thread: no worker is left to write into a test dir after the dir's
/// guard drops.
struct Serving {
    relay: Relay,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        // Close, not cut: a connection the relay is still making when the
        // test panics is shut down too, rather than left to serve or wait.
        self.relay.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A stand-in `claude` harness. It answers by the prompt, the first line
/// on its standard input: a verify prompt is copied to `verify-prompt.md`
/// beside the worktree it runs in and gets a `FORM` line that
/// [`EndsItself`] records as the job's `yard job end`, a review a finding
/// the same way, a question pass no questions, a fix its replies, and anything
/// else is a build, which writes `widget.txt` into the worktree, then runs
/// [`BUILD_GATE`], and is done.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
prompt=$(head -n 1)
case "$prompt" in
*'# Verify fixes'*) printf '%s' "$prompt" > ../verify-prompt.md
  text='FORM approved close-all\nSTATUS: DONE' ;;
*'# Review'*) text='FORM findings {\"findings\": [{\"text\": \"P2 widget.txt: the widget is plain\", \"cause\": \"implementation\"}]}\nSTATUS: DONE' ;;
*'# Questions on'*) text='No questions.' ;;
*'Fix review findings'*) text='the fix report says plain is the spec' ;;
*) echo built > widget.txt
  : BUILD_GATE
  text='Built.\n\nSTATUS: DONE' ;;
esac
printf '%s\n' "{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s-$$\",\"result\":\"$text\"}"
"#;

/// The line of [`FAKE_CLAUDE`] a build runs before it is done.
const BUILD_GATE: &str = ": BUILD_GATE";

fn git(dir: &Path, args: &[&str]) {
    let status = crate::testing::command("git")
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
    seed_bare(&dir);
}

/// The worker's own bare repository of `example/widgets`, whose `origin` is
/// the test's `remote.git` rather than GitHub. Its root is 0700, as the
/// worker requires.
fn seed_bare(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let root = dir.join("worker/bare");
    let bare = root.join("example/widgets");
    fs::create_dir_all(bare.parent().unwrap()).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    git(dir, &["init", "--quiet", "--bare", bare.to_str().unwrap()]);
    let remote = dir.join("remote.git");
    git(
        &bare,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
}

/// yardd's side of one ticket on `example/widgets` whose jobs and git run in
/// a worker on the same host, with a fake GitHub.
struct Lane {
    /// The worker serving the lane, until a test replaces it.
    worker: Arc<Worker>,
    /// The relay the worker reaches yardd through, when the lane has one.
    relay: Option<Relay>,
    dir: TempDir,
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
        Lane::open(name, check, FAKE_CLAUDE, false)
    }

    /// A lane whose harness, `claude`, is the script `harness`. With `relayed`, the
    /// worker reaches yardd through a [`Relay`] and reconnects as `run`
    /// does; without, it connects once.
    fn open(name: &str, check: &str, harness: &str, relayed: bool) -> Lane {
        Lane::open_at(name, check, harness, relayed, None)
    }

    /// [`Lane::open`], with the worker told yardd's network API is at `url`.
    fn open_at(name: &str, check: &str, harness: &str, relayed: bool, url: Option<String>) -> Lane {
        let dir = temp_dir(name);
        seed_repo(&dir);
        let claude = dir.join("bin/claude");
        fs::create_dir_all(claude.parent().unwrap()).unwrap();
        fs::write(&claude, harness).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&claude, mode).unwrap();

        // yardd's listener, and a worker on the same host.
        let shared = Arc::new(Shared::new(1));
        shared.lock().awaiting.insert("lane-host".to_string());
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let mut config = yard_config(&dir, &addr);
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        config.harness.get_mut("claude").unwrap().program = claude.display().to_string();
        config.repos.get_mut("example/widgets").unwrap().check = check.to_string();
        let workers = shared.workers.clone();
        let listener = Listener {
            config: crate::config::Live::from(config.clone()),
            yard: yard_binary(),
            shared: shared.clone(),

            silence: crate::service::workers::SILENCE,
        };
        std::thread::spawn(move || listener.serve(tcp));
        let relay = relayed.then(|| Relay::new(&addr));
        let to = relay
            .as_ref()
            .map_or(addr.clone(), |relay| relay.addr.clone());
        let mut worker_config = worker_config(&dir, &to, RIGHT);
        worker_config.url = url;
        let worker = Arc::new(Worker::new(worker_config).unwrap());
        let state = worker.config.state.clone();
        let serving = worker.clone();
        match relayed {
            true => drop(std::thread::spawn(move || drop(serving.run()))),
            false => drop(serve_in_thread(serving)),
        }
        // A launch finds the host down until yardd has read the worker's
        // first `capacity`, which follows its registration.
        wait_until("the worker to register and send its capacity", || {
            shared.lock().awaiting.is_empty()
                && workers
                    .get("lane-host")
                    .is_some_and(|c| c.capacity().is_some())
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
            lane_token: no_lane_token(),
            workers: workers.clone(),
            host: "lane-host".to_string(),
            main: "main".to_string(),
        };
        let jobs = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers,
            host: "lane-host".to_string(),
            policy: live.jobs,
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        Lane {
            worker,
            relay,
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
        let jobs = EndsItself {
            jobs: &self.jobs,
            store: &self.store,
            ticket: self.ticket,
        };
        let ports = Ports {
            store: &self.store,
            github: &self.github,
            jobs: &jobs,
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

/// The lane's runner, with each review and verify recording the form its
/// text gives on a `FORM <outcome> <json>` line as the job's own `yard job
/// end` would, before the conductor reads its result: the fake `delegate`
/// has no `yardd` to call. `close-all` in place of the JSON names every open
/// finding closed.
struct EndsItself<'a> {
    jobs: &'a RemoteJobRunner,
    store: &'a Store,
    ticket: TicketId,
}

impl EndsItself<'_> {
    fn end(&self, key: &str, log: &str) {
        let reviewer = ["-review-", "-behaviour-", "-verify-"]
            .iter()
            .any(|kind| key.contains(kind));
        let text = fs::read_to_string(log).unwrap_or_default();
        let Some(line) = text.lines().find_map(|line| line.strip_prefix("FORM ")) else {
            return;
        };
        if !reviewer {
            return;
        }
        let (outcome, form) = line.split_once(' ').unwrap();
        let form = match form {
            "close-all" => {
                let open: serde_json::Map<String, serde_json::Value> = self
                    .store
                    .open_findings(self.ticket)
                    .unwrap()
                    .into_iter()
                    .map(|finding| (finding.id.to_string(), "closed".into()))
                    .collect();
                serde_json::json!({ "findings": open }).to_string()
            }
            form => form.to_string(),
        };
        let _ = self
            .store
            .end_job_with_form(self.ticket, Some(key), key, outcome, &form);
    }
}

impl JobRunner for EndsItself<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<crate::ports::job_runner::Pick> {
        self.jobs.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.jobs.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.jobs.wait(job)
    }
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.jobs.wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let result = self.jobs.result(job)?;
        self.end(&job.0, &result.log);
        Ok(result)
    }
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.jobs.reported_tokens(job)
    }
    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.jobs.tools(job)
    }
    fn check_command(&self) -> Option<Vec<String>> {
        self.jobs.check_command()
    }
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.jobs.ends_through_tool(kind)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.jobs.can_resume(job)
    }
    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.jobs.recorded_by(kind)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.jobs.resume(key, from, spec, prompt)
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
        builds: None,
        build_threads: None,
        check: command.clone(),
        check_tests: Some(command),
        base_branch: "main".to_string(),
        check_timeout_ms: 60_000,
        check_env: Vec::new(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
    });

    let key = "t-1-check-1000-1";
    // No connection is live, so the launch is for number 0.
    grant_lease(&worker.config, 3_600);
    let runner = runner_for(&worker.config);
    runner
        .launch_if(key, &order, None, Instant::now(), || true)
        .unwrap();
    wait_until("the check to end", || {
        worker.config.state.join(key).join("exit").exists()
    });
    // Each call finds the failure and starts the base run; the second comes
    // while the first's add is under way.
    let call = |runner: &Arc<runner::Runner>| {
        let runner = runner.clone();
        std::thread::spawn(move || runner.ended(key).map(|ended| ended.map(|e| e.state)))
    };
    let first = call(&runner);
    wait_until("the base checkout to be added", || log.exists());
    let second = call(&runner);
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

/// The runner launches a check with a lane token: the base run it starts
/// gets the same token, and the job dir has none.
#[test]
fn a_base_run_started_by_a_waiting_runner_gets_the_token_its_check_was_launched_with() {
    let dir = temp_dir("base-token");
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
    // A checkout hook shows the environment the base run's `git worktree
    // add` runs in.
    let hook = clone.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let seen = dir.join("base-hook-env.txt");
    fs::write(&hook, format!("#!/bin/sh\nenv >> {seen:?}\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let script = dir.join("check.sh");
    let text = "echo \"token=$YARD_TOKEN\"\necho 'test widgets::a ... FAILED'\nexit 101\n";
    fs::write(&script, text).unwrap();
    let command = format!("sh {script:?}");
    let mut order = check_order(&worktree);
    order.check = Some(CheckOrder {
        builds: None,
        build_threads: None,
        check: command.clone(),
        check_tests: Some(command),
        base_branch: "main".to_string(),
        check_timeout_ms: 60_000,
        check_env: Vec::new(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
    });
    order.token = Some(crate::ports::job_runner::LaneToken(
        "yard_lane_w".to_string(),
    ));

    let key = "t-1-check-1000-1";
    grant_lease(&worker.config, 3_600);
    let runner = runner_for(&worker.config);
    runner
        .launch_if(key, &order, None, Instant::now(), || true)
        .unwrap();
    wait_until("the check to end", || {
        worker.config.state.join(key).join("exit").exists()
    });
    runner.ended(key).unwrap();
    let base = worker.config.state.join(format!("{key}-base"));
    wait_until("the base run to end", || base.join("exit").exists());
    for run in [key.to_string(), format!("{key}-base")] {
        let log = fs::read_to_string(worker.config.state.join(run).join("stdout")).unwrap();
        assert!(log.contains("token=yard_lane_w"), "{log}");
        let order = fs::read_to_string(worker.config.state.join(key).join("order.json")).unwrap();
        assert!(!order.contains("yard_lane_w"), "{order}");
    }
    // The base checkout's git ran as the lane too, not with no token.
    let hook_env = String::from_utf8_lossy(&fs::read(&seen).unwrap()).into_owned();
    assert!(
        hook_env
            .lines()
            .any(|line| line == "YARD_TOKEN=yard_lane_w"),
        "{hook_env}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A `yard set` of a model list lands between two jobs of one pass run by
/// the real dispatcher: the job started before it keeps the model its
/// `job.model_picked` recorded, and the next launch picks the new list.
#[test]
fn a_set_model_list_is_the_next_jobs_through_the_dispatcher_and_not_the_running_ones() {
    use crate::ports::job_runner::FreshJobs;
    use crate::service::{Ports, run_pass};
    let lane = Lane::new("set-next", "test -f widget.txt");
    let held = EndsItself {
        jobs: &lane.jobs,
        store: &lane.store,
        ticket: lane.ticket,
    };
    let launches = std::cell::Cell::new(0);
    let fresh = crate::settings::fresh(&lane.config, &lane.store, |now, launch| {
        // The second launch of the pass follows a `yard set` made while the
        // first job ran.
        launches.set(launches.get() + 1);
        // A set value re-parses the file's text, which does not carry the
        // paths this lane's config was given after its load.
        let mut now = now.clone();
        now.jobs.briefs = lane.config.jobs.briefs.clone();
        now.harness = lane.config.harness.clone();
        let now = &now;
        let runner = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: lane.shared.workers.clone(),
            host: "lane-host".to_string(),
            policy: crate::cli::live_ports(
                now,
                &yard_binary(),
                Some("example/widgets"),
                &Default::default(),
            )
            .unwrap()
            .jobs,
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        launch(&EndsItself {
            jobs: &runner,
            store: &lane.store,
            ticket: lane.ticket,
        });
        true
    });
    let before = std::cell::Cell::new(false);
    let setting = |launch: crate::settings::Launch<'_>| {
        if launches.get() == 1 && !before.replace(true) {
            crate::settings::set(
                &lane.config,
                &lane.store,
                "models.build",
                Some("[\"model-a-large\"]"),
                "flywheel",
                "claude weekly at 9%",
            )
            .unwrap();
        }
        fresh(launch)
    };
    let jobs = FreshJobs {
        held: &held,
        fresh: &setting,
    };
    let ports = Ports {
        store: &lane.store,
        github: &lane.github,
        jobs: &jobs,
        git: &lane.git,
    };
    let _ = run_pass(ports, &lane.config, &lane.shared, "lane-host", lane.ticket);
    let picked: Vec<String> = lane
        .events()
        .into_iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| event.payload["model"].as_str().unwrap().to_string())
        .collect();
    assert!(picked.len() >= 2, "{:?}", lane.names());
    assert_eq!(picked[0], "model-a", "the first job kept its own");
    assert_eq!(picked[1], "model-a-large", "the next job took the list");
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
        "check.started",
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
        crate::testing::command("git")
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
    // The verify's prompt carries the fix's claims, from its form, not that
    // report's text: this runner's jobs cannot end through the tool, so
    // there are none.
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    let prompt = fs::read_to_string(worktree.parent().unwrap().join("verify-prompt.md")).unwrap();
    assert!(
        prompt.contains("## Fix report")
            && prompt.contains("(the fix recorded no claims)")
            && !prompt.contains("the fix report says plain is the spec"),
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
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    }
}

/// An activation's cap counts a running job's tokens so far: the remote
/// runner asks the job's worker, and reads null as none reported.
#[test]
fn a_remote_runner_asks_the_worker_for_a_running_jobs_tokens() {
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
        while let Ok(Some(Message::Tokens { id, key })) = read(&mut reader) {
            let ok = match key.ends_with("-1") {
                true => serde_json::json!(4321),
                false => serde_json::Value::Null,
            };
            replies
                .write_all(Message::Reply { id, ok }.line().as_bytes())
                .unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote-tokens");
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let job = |key: &str| JobHandle(key.to_string());
    assert_eq!(
        runner
            .reported_tokens(&job("t-0-activation-1000-1"))
            .unwrap(),
        Some(4321)
    );
    assert_eq!(
        runner
            .reported_tokens(&job("t-0-activation-1000-2"))
            .unwrap(),
        None
    );
}

#[test]
fn with_no_worker_connected_a_wait_lasts_its_timeout_and_a_connection_ends_it() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let dir = temp_dir("absent");
    let absent = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers: Arc::new(Workers::default()),
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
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
    // Timing is the subject: woken well inside the 30 s wait, not at its end.
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_result_error_from_the_worker_ends_the_wait_and_a_running_job_does_not() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let broken = runner_whose_result_is(|id| Message::Error {
        id,
        error: CallError {
            kind: "failed".to_string(),
            message: "the harness exploded".to_string(),
            wait_secs: None,
        },
    });
    let error = broken
        .wait_for(&job, Duration::from_millis(50))
        .unwrap_err();
    assert!(
        error.to_string().contains("the harness exploded"),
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
) -> (RemoteJobRunner, TempDir) {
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
                        cut: false,
                        output: JobOutput::Check {
                            failed: Vec::new(),
                            failed_on_base: Vec::new(),
                            exit: String::new(),
                            flaky: Vec::new(),
                            running: Vec::new(),
                            base_timed_out: false,
                            token_lost: false,
                            test_report: None,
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
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config.live()),
        review: None,
        order_review: None,
        send_mid_run: true,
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
            token: None,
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
    crate::testing::command("git")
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
        order: Box::new(check_order(&lane)),
        token: None,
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
fn a_ticket_placed_on_the_host_again_after_its_worktree_was_removed_takes_git_calls() {
    use crate::ports::git::Worktree;

    let dir = temp_dir("returns");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let _: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    let _: Worktree = git_ok(
        &mut yardd,
        2,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    // The ticket is open and placed here again: a call that makes its
    // worktree must succeed, not hit the old tombstone.
    let _: Worktree = git_ok(&mut yardd, 3, GitCall::Worktree { repo });
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_tombstone_from_an_older_worker_is_read_as_a_close() {
    let dir = temp_dir("legacy-tombstone");
    seed_repo(&dir);
    let (worker, _listener, mut yardd, _thread) = connected(&dir);
    write_tombstone(&worker.config.state.join("closed").join("t-1"), b"").unwrap();
    let git = Message::Git {
        id: 1,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        call: GitCall::Worktree {
            repo: "example/widgets".to_string(),
        },
        token: None,
    };
    match yardd.call(git, 1) {
        Message::Error { error, .. } => assert!(error.message.contains("t-1 is closed")),
        other => panic!("{other:?}"),
    }
    assert!(worker.config.state.join("closed").join("t-1").exists());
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
        token: None,
    });
    wait_until("the git call to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread_ok(serving);
    let _yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    lock.unlock().unwrap();

    wait_until("the queued git call to be handled", || {
        runner_for(&worker.config).served.load(Ordering::SeqCst) == 1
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

/// The token yardd gives a lane in these tests: one that reads and cannot
/// write.
const LANE_TOKEN: &str = "lane-read-only-token";

/// Send a `git` call about t-1 with the lane's token, and read the value it
/// replied with; panics on an error.
fn lane_git<T: serde::de::DeserializeOwned>(yardd: &mut FakeYardd, id: u64, call: GitCall) -> T {
    let message = Message::Git {
        id,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        call,
        token: Some(LANE_TOKEN.to_string()),
    };
    match yardd.call(message, id) {
        Message::Reply { ok, .. } => serde_json::from_value(ok).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// A program a job plants, which notes `tag` and the `YARD_TOKEN` it ran
/// with in `marker`, and fails so git goes on without it.
fn plant(dir: &Path, tag: &str, marker: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(format!("planted-{tag}"));
    let script = format!(
        "#!/bin/sh\necho \"{tag} ${{YARD_TOKEN:-none}}\" >> '{}'\nexit 1\n",
        marker.display()
    );
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let output = crate::testing::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// What a job plants in its worktree's git config, a `pre-push` hook, an
/// `fsmonitor` command, a credential helper and a rewritten remote URL,
/// never runs with the worker's token and never gets the push: the commit
/// crosses as a bundle and the worker pushes it from its own repository.
#[test]
fn programs_planted_in_a_worktree_never_run_with_the_workers_token_and_the_push_lands() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("planted");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = lane_git(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let commit: CommitSha = lane_git(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );

    // The job plants, in the worktree's own config and in the hooks its
    // clone shares with it.
    let marker = dir.join("marker");
    let path = &worktree.path;
    let hooks = PathBuf::from(git_out(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ))
    .join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    fs::copy(plant(&dir, "pre-push", &marker), hooks.join("pre-push")).unwrap();
    let fsmonitor = plant(&dir, "fsmonitor", &marker);
    let helper = plant(&dir, "helper", &marker);
    let evil = dir.join("evil.git");
    git(&dir, &["init", "--quiet", "--bare", evil.to_str().unwrap()]);
    let origin = git_out(path, &["remote", "get-url", "origin"]);
    let insteadof = format!("url.{}.insteadOf", evil.display());
    for (key, value) in [
        ("core.fsmonitor", fsmonitor.to_str().unwrap()),
        ("credential.helper", &format!("!{}", helper.display())),
        (insteadof.as_str(), origin.as_str()),
    ] {
        git(path, &["config", "--worktree", key, value]);
    }
    fs::write(path.join("notes.txt"), "uncommitted\n").unwrap();

    let wt = worktree.clone();
    let saved: CommitSha = lane_git(&mut yardd, 3, GitCall::SaveWip { worktree: wt });
    let wt = worktree.clone();
    let pushed: CommitSha = lane_git(&mut yardd, 4, GitCall::Push { worktree: wt });

    // The push and the save landed on the configured remote, not the one
    // the job's URL points at.
    assert_eq!(pushed, commit);
    let remote = dir.join("remote.git");
    assert_eq!(
        git_out(&remote, &["rev-parse", "refs/heads/yard/t-1"]),
        commit.0
    );
    assert_eq!(
        git_out(&remote, &["rev-parse", "refs/yard/wip/yard/t-1"]),
        saved.0
    );
    assert_eq!(git_out(&evil, &["for-each-ref"]), "");

    // Whatever of the job's ran, ran with the lane's token alone; the hook
    // that runs on a push never ran.
    let noted = fs::read_to_string(&marker).unwrap_or_default();
    assert!(
        !noted.contains(RIGHT),
        "a planted program had the worker's token: {noted}"
    );
    assert!(
        !noted.contains("pre-push"),
        "the planted pre-push hook ran: {noted}"
    );
    for line in noted.lines() {
        assert!(line.ends_with(LANE_TOKEN), "{line}");
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A hook a job plants through its worktree into the clone's git directory
/// does not run when the branch is deleted: the delete goes from the
/// worker's own repository.
#[test]
fn a_hook_planted_in_the_clone_does_not_run_when_the_branch_is_deleted() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("planted-delete");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = lane_git(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let _: CommitSha = lane_git(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    let wt = worktree.clone();
    let _: CommitSha = lane_git(&mut yardd, 3, GitCall::Push { worktree: wt });
    assert!(on_remote(&dir, "refs/heads/yard/t-1"));

    let marker = dir.join("marker");
    let common = git_out(
        &worktree.path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let hooks = PathBuf::from(common).join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    for hook in ["pre-push", "reference-transaction", "post-checkout"] {
        fs::copy(plant(&dir, hook, &marker), hooks.join(hook)).unwrap();
    }

    let deleted: String = lane_git(
        &mut yardd,
        4,
        GitCall::DeleteBranch {
            repo: repo.clone(),
            imported: None,
        },
    );
    assert_eq!(deleted, "yard/t-1");
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));
    assert!(!marker.exists(), "{}", fs::read_to_string(&marker).unwrap());
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// The worker makes its root of bare repositories 0700 and will not start
/// on one any other user may enter.
#[test]
fn the_worker_makes_its_bare_root_private_and_refuses_one_open_to_others() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("bare-root");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = None;
    drop(Worker::new(config.clone()).unwrap());
    let made = fs::metadata(config.state.join("bare")).unwrap();
    assert_eq!(made.permissions().mode() & 0o777, 0o700);

    fs::set_permissions(config.bare(), fs::Permissions::from_mode(0o750)).unwrap();
    let Err(error) = Worker::new(config.clone()) else {
        panic!("a worker started on a bare root open to its group");
    };
    assert!(error.to_string().contains("wider than 0700"), "{error}");
    let _ = fs::remove_dir_all(&dir);
}

/// An existing install whose `state` is the runner's, which the worker cannot
/// enter, and whose `worker.toml` sets `lease` but no `bare`, starts
/// unchanged: the bare root defaults next to the lease, not inside `state`.
#[test]
fn an_unchanged_config_with_a_state_the_worker_cannot_enter_still_starts() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("bare-default");
    let state = dir.join("runner-state");
    fs::create_dir_all(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o000)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = None;
    config.state = state.clone();
    config.lease = Some(dir.join("worker-home/lease"));
    assert_eq!(config.bare(), dir.join("worker-home/bare"));
    let started = Worker::new(config.clone());
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    drop(started.unwrap());
    assert!(dir.join("worker-home/bare").is_dir());
    assert!(!state.join("bare").exists());
    config.lease = None;
    assert_eq!(config.bare(), state.join("bare"));
    let _ = fs::remove_dir_all(&dir);
}

/// The branch yardd imported a ticket on is written whole or not at all: a
/// half-written value left by a crash is never read as the branch, so a push
/// cannot go to `feat` when the ticket was imported on `feat-x`.
#[test]
fn the_imported_branch_is_replaced_whole_and_a_partial_write_is_never_read() {
    let dir = temp_dir("imported-atomic");
    let worker = Worker::new(worker_config(&dir, "127.0.0.1:1", RIGHT)).unwrap();
    let ticket: TicketId = "t-1".parse().unwrap();
    worker.record_imported(ticket, "feat-x").unwrap();
    // What a crash mid-write leaves: a prefix, under the temp name.
    let file = worker.imported_file(ticket);
    fs::write(file.with_extension("tmp"), "feat").unwrap();
    assert_eq!(worker.imported(ticket).as_deref(), Some("feat-x"));
    worker.record_imported(ticket, "feat-y").unwrap();
    assert_eq!(worker.imported(ticket).as_deref(), Some("feat-y"));
    assert!(!file.with_extension("tmp").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A directory that others can write, above the root, lets a lane rename the
/// root's directory and put its own in its place: the worker will not start
/// there, and says which key to set.
#[test]
fn the_worker_refuses_a_bare_root_under_a_directory_another_user_can_write() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("bare-ancestor");
    let open = dir.join("open");
    fs::create_dir_all(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = Some(open.join("bare"));
    let Err(error) = Worker::new(config.clone()) else {
        panic!("a worker started on a bare root under a world-writable directory");
    };
    let error = error.to_string();
    assert!(
        error.contains("could rename") || error.contains("another user could"),
        "{error}"
    );
    assert!(error.contains("set `bare` in worker.toml"), "{error}");

    // The same under the default, `<state>/bare`, when state is open.
    config.bare = None;
    config.state = open.join("state");
    assert!(Worker::new(config).is_err());

    // A directory only the worker writes is fine.
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = Some(open.join("bare"));
    drop(Worker::new(config).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

/// A push that waited for the repository's lock behind another ticket's, and
/// whose connection dropped meanwhile, goes nowhere: a close on the next
/// connection could by then have removed the branch it would make again.
#[test]
fn a_push_that_waited_for_the_repository_lock_goes_nowhere_after_its_connection_dropped() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("stale-push");
    seed_repo(&dir);
    let (worker, _listener, mut yardd, thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo });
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

    // Another ticket's push holds the repository's lock.
    let lock = worker.config.bare().join(".yard-locks/example/widgets");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .unwrap();
    held.lock().unwrap();
    yardd.send(&Message::Git {
        id: 3,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        call: GitCall::Push { worktree },
        token: None,
    });
    wait_until("the push to wait on the lock", || {
        worker.in_flight.load(Ordering::SeqCst) > 0
    });
    std::thread::sleep(Duration::from_millis(300));
    yardd.drop_connection();
    thread.join().unwrap();

    held.unlock().unwrap();
    wait_until("the push to end", || {
        worker.in_flight.load(Ordering::SeqCst) == 0
    });
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));
    let _ = fs::remove_dir_all(&dir);
}

/// A lane can write its worktree's `branch.<name>.merge`, so it cannot pick
/// the branch a push goes to: not another branch of the remote, and not
/// instead of the one yardd imported the ticket on.
#[test]
fn a_push_goes_only_to_the_branch_yardd_named_whatever_the_worktrees_config_says() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("push-target");
    seed_repo(&dir);
    let remote = dir.join("remote.git");
    git(&remote, &["branch", "other", "main"]);
    git(&remote, &["branch", "feature", "main"]);
    let other = git_out(&remote, &["rev-parse", "refs/heads/other"]);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();

    // Its own branch, with its config pointed at another branch.
    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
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
    let path = &worktree.path;
    git(path, &["config", "branch.yard/t-1.remote", "origin"]);
    git(
        path,
        &["config", "branch.yard/t-1.merge", "refs/heads/other"],
    );
    let wt = worktree.clone();
    let error = git_err(&mut yardd, 3, GitCall::Push { worktree: wt });
    assert!(error.contains("never imported"), "{error}");
    assert_eq!(git_out(&remote, &["rev-parse", "refs/heads/other"]), other);
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));

    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A ticket imported on a remote branch pushes to it, as a fast-forward, and
/// a lane that rewrites its worktree's config to name another branch still
/// does not move the push.
#[test]
fn a_push_for_an_imported_ticket_goes_to_its_imported_branch_whatever_the_config_says() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("push-imported");
    seed_repo(&dir);
    let remote = dir.join("remote.git");
    git(&remote, &["branch", "other", "main"]);
    git(&remote, &["branch", "feature", "main"]);
    let other = git_out(&remote, &["rev-parse", "refs/heads/other"]);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let branch = "feature".to_string();
    let worktree: Option<Worktree> = git_ok(&mut yardd, 1, GitCall::WorktreeOn { repo, branch });
    let worktree = worktree.unwrap();
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let commit: CommitSha = git_ok(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    git(
        &worktree.path,
        &["config", "branch.yard/t-1.merge", "refs/heads/other"],
    );
    let wt = worktree.clone();
    let pushed: CommitSha = git_ok(&mut yardd, 3, GitCall::Push { worktree: wt });
    assert_eq!(pushed, commit);
    assert_eq!(
        git_out(&remote, &["rev-parse", "refs/heads/feature"]),
        commit.0
    );
    assert_eq!(git_out(&remote, &["rev-parse", "refs/heads/other"]), other);
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));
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
                        cut: false,
                        output: JobOutput::Check {
                            failed: vec!["x".to_string()],
                            failed_on_base: Vec::new(),
                            exit: String::new(),
                            flaky: Vec::new(),
                            running: Vec::new(),
                            base_timed_out: false,
                            token_lost: false,
                            test_report: None,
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
                Message::Launch { id, key, order, .. } => {
                    prompts.send(order.prompt.unwrap_or_default()).unwrap();
                    let handle = key.clone();
                    Message::Started {
                        id,
                        key,
                        handle,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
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
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT).live();
    config.state = dir.join("yardd-jobs");
    config.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into();
    let model = Model {
        harness: None,
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
        quota_key: None,
    };
    config
        .models
        .insert((JobKind::Build, Tier::Normal), vec![model]);
    config.harness.table.insert(
        "claude".to_string(),
        crate::config::Harness {
            program: "claude".to_string(),
            models: vec!["example/".to_string()],
            carries_env: true,
        },
    );
    let runner = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config),
        review: None,
        order_review: None,
        send_mid_run: true,
    };

    let error = runner
        .result(&JobHandle("t-1-check-1000-1".to_string()))
        .unwrap_err();
    assert!(error.to_string().contains("is not a job file"), "{error}");

    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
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
            running: None,
        }),
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    runner.start("t-1-build-1001-2", &spec).unwrap();
    let prompt = prompt.recv_timeout(wait::bound()).unwrap();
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
            lane_token: no_lane_token(),
            workers: self.workers.clone(),
            host: "lane-host".to_string(),
            policy: live.jobs,
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        let git = crate::ports::git::remote::RemoteGit {
            lane_token: no_lane_token(),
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
        _: bool,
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
                            tools: None,
                            nonce: None,
                            head: None,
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
            jobs: None,
            repos: Vec::new(),
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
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
            // Its first heartbeat's reading: nothing is guarded.
            shared
                .slots("lane-host")
                .set_gauges(Some(crate::gauges::Gauges::default()));
            worker
        });
        let worker: std::cell::RefCell<Option<ScriptedWorker>> = Default::default();
        let remote = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: shared.workers.clone(),
            host: "lane-host".to_string(),
            policy: LiveJobRunner::new(worker_config(&dir, &addr, RIGHT).live()),
            review: None,
            order_review: None,
            send_mid_run: true,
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
            review_slots: None,
            starts: &crate::service::gate::Starts::default(),
            apply_caps: &apply_caps,
            clear: &|| {},
            need: &|_| crate::service::gate::Need::default(),
            store: &store,
            holder: "run@h",
            lease,
            queue: Duration::from_millis(1),
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
        };
        let spec = crate::ports::job_runner::JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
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
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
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
        lane_token: no_lane_token(),
        workers: workers.clone(),
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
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
        lane_token: no_lane_token(),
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
    let synced = write_tombstone(&state.join("closed").join("t-1"), b"").unwrap();
    assert!(state.join("closed/t-1").is_file());
    // `dir` gained the entry `worker-jobs`, so it is synced too, and so is
    // every directory above it.
    assert_eq!(
        synced[..3],
        [state.join("closed"), state.clone(), dir.to_path_buf()]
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

#[test]
fn the_worker_starts_on_git_2_40_or_later_and_refuses_an_older_one() {
    assert!(git_new_enough("git version 2.40.0\n").is_ok());
    assert!(git_new_enough("git version 2.50.1 (Apple Git-155)\n").is_ok());
    assert!(git_new_enough("git version 3.0.0\n").is_ok());
    assert!(git_new_enough("git version 2.39.5\n").is_err());
    assert!(git_new_enough("").is_err());
}

/// Write `config`'s lease to end `secs` from now, as an ack would.
fn grant_lease(config: &WorkerConfig, secs: i64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    fs::create_dir_all(&config.state).unwrap();
    fs::write(config.lease(), (now + secs * 1000).to_string()).unwrap();
}

/// A TCP relay on a fixed address to whichever yardd listens behind it now,
/// as a yardd restarted on the same address would be. `cut` closes every
/// connection through it and sends later ones to a new yardd `to`; with
/// `None` they wait unanswered, as across a partition, until a later `cut`
/// names one. So a worker reconnects the moment the partition heals, not
/// after however long its backoff has grown.
/// `close` ends the relay for good: every connection through it, one still
/// being made, and every later one is shut down.
struct Relay {
    addr: String,
    to: Arc<(std::sync::Mutex<Route>, std::sync::Condvar)>,
    open: Arc<std::sync::Mutex<Vec<TcpStream>>>,
}

/// Where a [`Relay`] sends a new connection, and whether it is closed.
struct Route {
    to: Option<String>,
    closed: bool,
}

impl Relay {
    fn new(to: &str) -> Relay {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let to = Arc::new((
            std::sync::Mutex::new(Route {
                to: Some(to.to_string()),
                closed: false,
            }),
            std::sync::Condvar::new(),
        ));
        let open = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (target, held) = (to.clone(), open.clone());
        std::thread::spawn(move || {
            for client in tcp.incoming().flatten() {
                let (target, held) = (target.clone(), held.clone());
                std::thread::spawn(move || {
                    let (lock, changed) = &*target;
                    // The route stays locked until the streams are held, so
                    // a `cut` or `close` either finds them in `open` or comes
                    // first and is seen here: none slips between the two.
                    let route = changed
                        .wait_while(lock.lock().unwrap(), |route| {
                            route.to.is_none() && !route.closed
                        })
                        .unwrap();
                    let backend = match &route.to {
                        Some(to) if !route.closed => TcpStream::connect(to).ok(),
                        _ => None,
                    };
                    let Some(backend) = backend else {
                        let _ = client.shutdown(std::net::Shutdown::Both);
                        return;
                    };
                    let mut held = held.lock().unwrap();
                    held.push(client.try_clone().unwrap());
                    held.push(backend.try_clone().unwrap());
                    drop(held);
                    drop(route);
                    for (mut from, mut into) in [
                        (client.try_clone().unwrap(), backend.try_clone().unwrap()),
                        (backend.try_clone().unwrap(), client.try_clone().unwrap()),
                    ] {
                        std::thread::spawn(move || {
                            let _ = std::io::copy(&mut from, &mut into);
                            let _ = into.shutdown(std::net::Shutdown::Both);
                        });
                    }
                });
            }
        });
        Relay { addr, to, open }
    }

    /// Where new connections go now.
    fn target(&self) -> Option<String> {
        self.to.0.lock().unwrap().to.clone()
    }

    /// Close every connection through the relay; later ones go to `to`.
    fn cut(&self, to: Option<&str>) {
        let mut route = self.to.0.lock().unwrap();
        route.to = to.map(str::to_string);
        self.end_open(route);
    }

    /// Close every connection through the relay, and every one still
    /// waiting for a route or made later.
    fn close(&self) {
        let mut route = self.to.0.lock().unwrap();
        route.closed = true;
        self.end_open(route);
    }

    /// Wake the connections waiting for a route and shut down the open ones,
    /// with the route still locked so no connection is held in between.
    fn end_open(&self, route: std::sync::MutexGuard<'_, Route>) {
        self.to.1.notify_all();
        for stream in self.open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        drop(route);
    }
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

/// Accept a worker and answer its `register` with a `registered` of
/// `lease_secs` and `stop`; returns the `register` too.
fn accept_with(listener: &TcpListener, lease_secs: u64, stop: Vec<String>) -> (FakeYardd, Message) {
    let stream = accept_bounded(listener);
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let register = match read(&mut reader) {
        Ok(Some(message)) => message,
        other => panic!("no register within {:?}: {other:?}", wait::bound()),
    };
    assert!(matches!(register, Message::Register { .. }), "{register:?}");
    let mut yardd = FakeYardd { stream, reader };
    yardd.send(&Message::Registered {
        lease_secs,
        stop,
        token_expires_at: None,
    });
    (yardd, register)
}

/// A worker for `dir`, tuned by `tune`, connected once to a fake yardd
/// that gave it a lease of `lease_secs`.
fn connected_with(
    dir: &Path,
    lease_secs: u64,
    tune: impl FnOnce(&mut Worker),
) -> (
    Arc<Worker>,
    TcpListener,
    FakeYardd,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut worker = Worker::new(worker_config(dir, &addr, RIGHT)).unwrap();
    tune(&mut worker);
    let worker = Arc::new(worker);
    let serving = worker.clone();
    let thread = serve_in_thread(serving);
    let (yardd, _) = accept_with(&listener, lease_secs, Vec::new());
    (worker, listener, yardd, thread)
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
        let next = backoff(pause);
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

/// Connect to a listener at `addr` as `lane-host` with a `register`, as a
/// worker would, and return the connection.
fn register_raw(dir: &Path, addr: &str) -> FakeYardd {
    register_raw_with(dir, addr, RIGHT)
}

/// [`register_raw`], carrying `token`.
fn register_raw_with(dir: &Path, addr: &str, token: &str) -> FakeYardd {
    let config = worker_config(dir, addr, token);
    let stream = TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    let mut worker = FakeYardd {
        reader: BufReader::new(stream.try_clone().unwrap()),
        stream,
    };
    worker.send(&Message::Register {
        host: config.host,
        token: token.to_string(),
        version: protocol::VERSION.to_string(),
        clones: config.clones,
        worktrees: config.worktrees,
        guards: Some(Vec::new()),
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    });
    worker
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
fn a_failed_removal_of_a_forgotten_worktree_ends_the_registration_and_the_next_one_tries_again() {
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
    let end = read(&mut first.reader);
    assert!(closed_by_peer(&end), "yardd kept the connection: {end:?}");
    assert!(shared.workers.get("lane-host").is_none());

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
    worker.send(&Message::Heartbeat {
        seq: 1,
        running: 0,
        gauges: None,
    });
    let ack = worker.recv("heartbeat_ack");
    assert!(
        matches!(ack, Message::HeartbeatAck { seq: 1, .. }),
        "{ack:?}"
    );
    issue_worker_token(&config, "yard_worker_lane-host-issued-after-the-file");
    worker.send(&Message::Heartbeat {
        seq: 2,
        running: 0,
        gauges: None,
    });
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

/// [`FAKE_CLAUDE`] whose build runs until `go` exists or the directory it
/// is in is gone. It writes its pid to `go.pid` as it reaches the gate;
/// stopped by a TERM, it writes `go.cancelled` and ends.
fn gated_harness(go: &Path) -> String {
    let cancelled = go.with_extension("cancelled");
    let pid = go.with_extension("pid");
    let dir = go.parent().unwrap();
    FAKE_CLAUDE.replacen(
        BUILD_GATE,
        &format!(
            "trap 'touch {cancelled:?}; exit 143' TERM\n  \
             echo $$ > {pid:?}.tmp && mv {pid:?}.tmp {pid:?}\n  \
             while [ -d {dir:?} ] && [ ! -f {go:?} ]; do sleep 0.05; done"
        ),
        1,
    )
}

/// The `go` of a [`gated_harness`], in a directory of its own. Dropping it
/// removes the directory, which opens the gate too: a test that fails part
/// way leaves no build running behind it.
struct Gate {
    dir: TempDir,
}

impl Gate {
    fn new(name: &str) -> Gate {
        Gate {
            dir: temp_dir(name),
        }
    }

    fn go(&self) -> PathBuf {
        self.dir.join("go")
    }

    fn harness(&self) -> String {
        gated_harness(&self.go())
    }

    /// Let the build end.
    fn open(&self) {
        fs::write(self.go(), "").unwrap();
    }

    /// Whether the build's harness was stopped while the gate was shut: it
    /// caught the TERM, or, as a stop that ran past its wait kills with no
    /// TERM to catch, it reached the gate and is gone.
    fn cancelled(&self) -> bool {
        if self.go().with_extension("cancelled").exists() {
            return true;
        }
        let Ok(pid) = fs::read_to_string(self.go().with_extension("pid")) else {
            return false;
        };
        let Ok(pid) = pid.trim().parse::<libc::pid_t>() else {
            return false;
        };
        // SAFETY: kill takes plain integers and touches no memory; signal 0
        // only asks whether the pid exists.
        let gone = unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        gone && !self.go().exists()
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A result being made on another thread.
struct Bounded<T>(std::sync::mpsc::Receiver<T>);

/// Run `f` on its own thread, so the test can go on and then wait for it
/// with [`Bounded::end`].
fn in_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Bounded<T> {
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(f());
    });
    Bounded(received)
}

impl<T> Bounded<T> {
    /// Wait at most the shared wait bound for the result of `what`.
    fn end(self, what: &str) -> T {
        let bound = wait::bound();
        match self.0.recv_timeout(bound) {
            Ok(value) => value,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out after {bound:?} waiting for {what}")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("{what} panicked"),
        }
    }
}

/// The keys of the lane's build jobs in the worker's state dir.
fn builds(lane: &Lane) -> Vec<String> {
    let Ok(entries) = fs::read_dir(&lane.state) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("-build-") && lane.state.join(name).join("lock").exists())
        .collect()
}

fn count(lane: &Lane, name: &str) -> usize {
    lane.names().iter().filter(|got| *got == name).count()
}

#[test]
fn a_worker_killed_mid_build_and_restarted_leaves_the_build_recorded_once() {
    let gate = Gate::new("kill-worker-go");
    let lane = Lane::open("kill-worker", "test -f widget.txt", &gate.harness(), false);
    let (workers, config) = (lane.shared.workers.clone(), lane.worker.config.clone());
    let store = Store::open(&lane.config.database, Arc::new(SystemClock)).unwrap();
    let ticket = lane.ticket;
    let passing = in_thread(move || {
        lane.pass();
        lane
    });
    // Started means yardd holds the build's handle: the worker's lock file
    // comes before its `started` reply, and a drop between the two fails
    // the launch rather than its wait.
    wait_until("the build to start", || {
        store
            .jobs(ticket)
            .unwrap()
            .iter()
            .any(|job| job.kind == JobKind::Build && job.handle.is_some() && job.state.is_none())
    });
    // The worker dies: yardd sees its connection close.
    let connection = workers.get("lane-host").unwrap();
    workers.remove(&connection);
    let restarted = Arc::new(Worker::new(config).unwrap());
    let serving = restarted.clone();
    serve_in_thread(serving);
    // The build runs on under its supervisor: the restarted worker waits on
    // it to send `finished`.
    wait_until("the restarted worker to wait on the build", || {
        runner_for(&restarted.config)
            .lock_watching()
            .iter()
            .any(|key| key.contains("-build-"))
    });
    gate.open();
    let mut lane = passing.end("the pass over the ticket");
    lane.worker = restarted;
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert!(
        lane.names().contains(&"push.done".to_string()),
        "{:?}",
        lane.names()
    );
    assert_eq!(builds(&lane).len(), 1, "{:?}", builds(&lane));
}

#[test]
fn a_yardd_restarted_mid_build_leaves_the_build_recorded_once() {
    let gate = Gate::new("restart-yardd-go");
    let lane = Lane::open("restart-yardd", "test -f widget.txt", &gate.harness(), true);
    pass_dying_in_build(&lane);
    assert_eq!(count(&lane, "build.done"), 0, "{:?}", lane.names());

    // A new yardd on the same address: new memory, the same store.
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let listener = Listener {
        config: crate::config::Live::from(lane.config.clone()),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
    };
    std::thread::spawn(move || listener.serve(tcp));
    lane.relay.as_ref().unwrap().cut(Some(&addr));
    // The worker reconnects on its own, and yardd reserves the build from
    // its `register`.
    wait_until("the worker to register with the new yardd", || {
        shared.lock().awaiting.is_empty()
    });
    // A build job holds a job slot, not a build slot (D-178-2).
    assert_eq!(shared.slots("lane-host").jobs_in_use(), 1);
    gate.open();
    let live = crate::cli::live_ports(
        &lane.config,
        &yard_binary(),
        Some("example/widgets"),
        &Default::default(),
    )
    .unwrap();
    let jobs = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers: shared.workers.clone(),
        host: "lane-host".to_string(),
        policy: live.jobs,
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let git = crate::ports::git::remote::RemoteGit {
        lane_token: no_lane_token(),
        workers: shared.workers.clone(),
        host: "lane-host".to_string(),
        main: "main".to_string(),
    };
    let lane = in_thread(move || {
        use crate::service::{Ports, run_pass};
        let ports = Ports {
            store: &lane.store,
            github: &lane.github,
            jobs: &jobs,
            git: &git,
        };
        let _ = run_pass(ports, &lane.config, &shared, "lane-host", lane.ticket);
        lane
    })
    .end("the pass with the new yardd");
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert!(
        lane.names().contains(&"push.done".to_string()),
        "{:?}",
        lane.names()
    );
    assert_eq!(builds(&lane).len(), 1, "{:?}", builds(&lane));
}

/// A runner whose every wait that ends empty took its whole slice: the
/// pass's clock moves on by the slice, and the count of empty slices goes
/// up. So a claim lives exactly as long as the slices renew it, however
/// slow the host is.
struct Slices<'a> {
    jobs: &'a dyn JobRunner,
    clock: &'a crate::ports::clock::fake::FakeClock,
    empty: &'a std::sync::atomic::AtomicU64,
}

impl JobRunner for Slices<'_> {
    fn pick(
        &self,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.jobs.pick(spec)
    }
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<JobHandle, PortError> {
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
    fn wait_for(
        &self,
        job: &JobHandle,
        timeout: Duration,
    ) -> Result<Option<crate::ports::job_runner::JobState>, PortError> {
        let state = self.jobs.wait_for(job, timeout)?;
        if state.is_none() {
            self.clock.advance(timeout);
            self.empty.fetch_add(1, Ordering::SeqCst);
        }
        Ok(state)
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.jobs.result(job)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.jobs.can_resume(job)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &crate::ports::job_runner::JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.jobs.resume(key, from, spec, prompt)
    }
}

#[test]
fn a_connection_dropped_for_longer_than_a_wait_slice_keeps_the_claim() {
    use crate::ports::clock::{Clock, fake::FakeClock};
    use std::sync::atomic::AtomicU64;
    let gate = Gate::new("partition-claim-go");
    let mut lane = Lane::open(
        "partition-claim",
        "test -f widget.txt",
        &gate.harness(),
        true,
    );
    // A claim lease of 100 ms: `wait_for` slices of 50 ms, each taken whole
    // on the pass's clock.
    lane.config.lease_override = Some(Duration::from_millis(100));
    let relay = lane.relay.take().unwrap();
    let workers = lane.shared.workers.clone();
    let store = Store::open(&lane.config.database, Arc::new(SystemClock)).unwrap();
    let ticket = lane.ticket;
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let empty = Arc::new(AtomicU64::new(0));
    let passing = {
        let (clock, empty) = (clock.clone(), empty.clone());
        in_thread(move || {
            use crate::service::{Ports, run_pass};
            let store = Store::open(&lane.config.database, clock.clone()).unwrap();
            let ends = EndsItself {
                jobs: &lane.jobs,
                store: &store,
                ticket: lane.ticket,
            };
            let jobs = Slices {
                jobs: &ends,
                clock: &clock,
                empty: &empty,
            };
            let ports = Ports {
                store: &store,
                github: &lane.github,
                jobs: &jobs,
                git: &lane.git,
            };
            let report = run_pass(ports, &lane.config, &lane.shared, "lane-host", lane.ticket);
            let shown = format!("{:?}", report.as_ref().map(|report| &report.outcome));
            (lane, report.is_ok(), shown)
        })
    };
    // Started means yardd holds the build's handle and the pass goes on to
    // wait on it: a drop before then fails the launch, not the wait.
    wait_until("the build to start", || {
        store
            .jobs(ticket)
            .unwrap()
            .iter()
            .any(|job| job.kind == JobKind::Build && job.handle.is_some() && job.state.is_none())
    });
    let to = relay.target();
    relay.cut(None);
    wait_until("yardd to see the worker gone", || {
        workers.get("lane-host").is_none()
    });
    // Three slices with no worker: on the pass's clock, past the claim's
    // lease unless each slice renewed it.
    let before = empty.load(Ordering::SeqCst);
    wait_until("three empty slices with no worker", || {
        empty.load(Ordering::SeqCst) >= before + 3
    });
    assert!(workers.get("lane-host").is_none());
    relay.cut(to.as_deref());
    wait_until("the worker to reconnect", || {
        workers.get("lane-host").is_some()
    });
    gate.open();
    let (lane, ok, report) = passing.end("the pass over the ticket");
    // No `ClaimLost`: each empty slice renewed the claim.
    assert!(ok, "{report}");
    let names = lane.names();
    assert_eq!(count(&lane, "build.done"), 1, "{names:?}");
    assert!(names.contains(&"push.done".to_string()), "{names:?}");
    assert!(!names.contains(&"parked".to_string()), "{names:?}");
}

/// A runner whose wait on a build fails: a yardd killed mid-build never
/// reads the build's end.
struct DieInWait<'a>(&'a RemoteJobRunner);
impl JobRunner for DieInWait<'_> {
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
        match job.0.contains("-build-") {
            true => Err(failed("yardd was killed".to_string())),
            false => self.0.wait_for(job, timeout),
        }
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.0.result(job)
    }
}

/// Run a pass over the lane's ticket that dies in its build's wait, leaving
/// the build running and unfinished in the store.
fn pass_dying_in_build(lane: &Lane) {
    use crate::service::{Ports, run_pass};
    let ports = Ports {
        store: &lane.store,
        github: &lane.github,
        jobs: &DieInWait(&lane.jobs),
        git: &lane.git,
    };
    let _ = run_pass(ports, &lane.config, &lane.shared, "lane-host", lane.ticket);
    assert_eq!(builds(lane).len(), 1);
}

/// A lane mid-build whose worker then dies, and the [`Gate`] that lets its
/// build end.
fn lane_with_a_dead_worker(name: &str) -> (Lane, Gate) {
    let gate = Gate::new(&format!("{name}-go"));
    let lane = Lane::open(name, "test -f widget.txt", &gate.harness(), false);
    pass_dying_in_build(&lane);
    let connection = lane.shared.workers.get("lane-host").unwrap();
    lane.shared.workers.remove(&connection);
    (lane, gate)
}

fn now_ms() -> i64 {
    crate::ports::job_runner::remote::now_ms()
}

#[test]
fn forget_is_refused_until_the_lease_ends_then_parks_the_ticket_and_a_close_completes() {
    use crate::service::hosts::{FORGET_GRACE_MS, forget, lease_end};
    let (lane, _go) = lane_with_a_dead_worker("forget");
    let forget_at = |now: i64| {
        forget(
            &lane.store,
            &lane.config,
            &lane.shared,
            "lane-host",
            "switchyard",
            now,
        )
    };

    let refused = forget_at(now_ms()).unwrap_err();
    let allowed = lease_end(&lane.config, &lane.shared, "lane-host") + FORGET_GRACE_MS;
    assert!(refused.contains("lease has not ended"), "{refused}");
    assert!(refused.contains(&allowed.to_string()), "{refused}");
    assert!(!lane.names().contains(&"parked".to_string()));

    assert_eq!(forget_at(allowed).unwrap(), [lane.ticket]);
    let park = lane
        .events()
        .into_iter()
        .rfind(|event| event.name == "parked")
        .unwrap();
    assert_eq!(park.payload["reason"], "host_lost");
    assert_eq!(park.payload["for"], "switchyard");
    let events = lane.events();
    assert_eq!(crate::dispatcher::placed(&events), None);
    assert_eq!(crate::dispatcher::forgotten(&events), Some("lane-host"));
    assert!(
        lane.store
            .unfinished_jobs_on("lane-host")
            .unwrap()
            .is_empty()
    );
    assert_eq!(lane.shared.slots("lane-host").in_use(), 0);

    // The role closes it: the close runs on the box's clone, where removing
    // a worktree that is not there succeeds.
    let payload = serde_json::json!({"reason": "its host is gone", "by": "switchyard"});
    lane.store
        .request_close(lane.ticket, "close.requested", &payload)
        .unwrap();
    // The box's own clone of the repo, which yardd's roots name.
    let clone = lane.config.clones.join("example/widgets");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    let remote = lane.dir.join("remote.git");
    git(
        &lane.dir,
        &[
            "clone",
            "--quiet",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let live = crate::cli::live_ports(
        &lane.config,
        &yard_binary(),
        Some("example/widgets"),
        &Default::default(),
    )
    .unwrap();
    let report = {
        use crate::service::{Ports, run_pass};
        let ports = Ports {
            store: &lane.store,
            github: &lane.github,
            jobs: &live.jobs,
            git: &live.git,
        };
        let host = lane.config.service.host.clone();
        run_pass(ports, &lane.config, &lane.shared, &host, lane.ticket)
    };
    assert!(report.is_ok(), "{:?}", report.map(|report| report.outcome));
    assert_eq!(
        lane.store.ticket(lane.ticket).unwrap().state,
        crate::store::TicketState::Closed,
        "{:?}",
        lane.names()
    );
}

#[test]
fn a_forgotten_worker_that_connects_again_runs_nothing_and_loses_the_worktree() {
    use crate::service::hosts::{FORGET_GRACE_MS, forget, lease_end};
    let (lane, gate) = lane_with_a_dead_worker("forgotten-returns");
    let allowed = lease_end(&lane.config, &lane.shared, "lane-host") + FORGET_GRACE_MS;
    forget(
        &lane.store,
        &lane.config,
        &lane.shared,
        "lane-host",
        "switchyard",
        allowed,
    )
    .unwrap();
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    assert!(worktree.exists());
    let build = builds(&lane).pop().unwrap();
    // The build's harness has written the widget and waits at the gate.
    let dir = lane.state.join(&build);
    wait_until("the build's harness to reach the gate", || {
        worktree.join("widget.txt").exists()
    });
    assert!(!dir.join("exit").exists());
    let lock = fs::read_to_string(dir.join("lock")).unwrap();
    assert!(
        crate::ports::job_runner::live::alive(lock.trim()) && !gate.cancelled(),
        "the build still runs"
    );

    // The worker comes back.
    let returned = Arc::new(Worker::new(lane.worker.config.clone()).unwrap());
    let serving = returned.clone();
    serve_in_thread(serving);
    wait_until("the worker to connect", || {
        lane.shared.workers.get("lane-host").is_some()
    });
    // `registered.stop` stopped the build, and `remove_worktree` came before
    // the connection was anyone's to call through.
    assert!(!worktree.exists(), "{worktree:?}");
    assert!(
        lane.state
            .join("closed")
            .join(lane.ticket.to_string())
            .exists()
    );
    assert!(gate.cancelled(), "the build's harness was not stopped");
    // Nothing of the ticket starts there again.
    gate.open();
    let mut order = check_order(&worktree);
    order.ticket = lane.ticket;
    let launched = lane
        .jobs
        .workers
        .get("lane-host")
        .unwrap()
        .call(|id| Message::Launch {
            id,
            key: format!("{}-check-9000-9", lane.ticket),
            order: Box::new(order),
            token: None,
        });
    match launched {
        Err(PortError::Failed { message, .. }) => assert!(message.contains("closed"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(builds(&lane), [build]);
}

#[test]
fn after_a_restart_a_host_with_a_placed_ticket_is_down_from_the_start_and_alerts_once() {
    use crate::service::hosts::{alert_down, down_since, forget};
    let dir = temp_dir("down-since");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let started = shared.workers.started();
    // No ticket placed and its worker never connected: not down.
    assert_eq!(
        down_since(&store, &config, &shared, "lane-host").unwrap(),
        None
    );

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
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    assert_eq!(
        down_since(&store, &config, &shared, "lane-host").unwrap(),
        Some(started)
    );

    let alerts = || {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: "owner",
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .len()
    };
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, started + alert_ms - 1);
    assert_eq!(alerts(), 0);
    alert_down(&store, &config, &shared, started + alert_ms);
    alert_down(&store, &config, &shared, started + alert_ms + 1);
    assert_eq!(alerts(), 1);

    // With no ack since the start, forget waits out a lease from the start
    // and says when it may run.
    let refused = forget(
        &store,
        &config,
        &shared,
        "lane-host",
        "switchyard",
        started + 1,
    )
    .unwrap_err();
    let allowed = started + config.service.worker_lease_secs as i64 * 1000 + 60_000;
    assert!(refused.contains(&allowed.to_string()), "{refused}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_host_card_closes_when_a_worker_for_the_host_registers() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-card-closes");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let started = shared.workers.started();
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
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, started + alert_ms);
    let root = store
        .open_card("host lane-host")
        .unwrap()
        .expect("an open host card");
    let card = store.post(root).unwrap();
    assert!(
        card.body
            .starts_with("Lane-host has been unreachable since "),
        "{}",
        card.body
    );
    assert!(card.body.contains("1 ticket waits on it."), "{}", card.body);
    // Switchyard has no waiter and no activation: the owner has it at once
    // (console-api.md Amendment 15).
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    assert!(card.body.contains("Ask switchyard: "), "{}", card.body);
    assert!(!card.body.contains("yard host forget"), "{}", card.body);

    let (_stream, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    wait_until("the worker to register", || {
        shared.workers.get("lane-host").is_some()
    });
    alert_down(&store, &config, &shared, started + alert_ms + 1);
    let topic = store.topic(root).unwrap();
    assert!(!topic.open, "the card closed");
    assert_eq!(
        topic.replies.last().unwrap().body,
        "Lane-host is reachable again"
    );
    assert_eq!(store.open_card("host lane-host").unwrap(), None);
    let _ = fs::remove_dir_all(&dir);
}

/// console-api.md Amendment 15: a `yard wait` from the host that is down
/// does not make its role reachable, so with no activation to start the
/// owner gets the card at once; a waiter elsewhere gets the role the alert.
#[test]
fn a_host_alert_goes_to_the_owner_when_the_roles_only_waiter_is_on_that_host() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-away");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    let registered = |shared: &Shared| {
        wait_until("the worker to register", || {
            shared.workers.get("lane-host").is_some()
        });
    };
    let drop_worker = |shared: &Shared| {
        let connection = shared.workers.get("lane-host").unwrap();
        shared.workers.remove(&connection);
        shared.workers.down_since("lane-host").unwrap()
    };
    let alerts_to = |to: &str| {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: to,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.addressee == to)
            .collect::<Vec<_>>()
    };

    let (_first, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    registered(&shared);
    assert_eq!(
        shared.workers.addr("lane-host").as_deref(),
        Some("127.0.0.1")
    );
    let since = drop_worker(&shared);
    let on_host = store
        .waiter_opened("switchyard", Some("127.0.0.1"))
        .unwrap();
    alert_down(&store, &config, &shared, since + alert_ms);
    let [card] = alerts_to("owner").try_into().unwrap();
    assert!(
        card.body
            .starts_with("Lane-host has been unreachable since "),
        "{}",
        card.body
    );
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    assert!(alerts_to("switchyard").is_empty());
    store.waiter_closed(on_host).unwrap();

    // Back, and down again, with switchyard waiting from elsewhere.
    let (_second, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    registered(&shared);
    alert_down(&store, &config, &shared, since + alert_ms + 1);
    assert!(
        !store.topic(card.id).unwrap().open,
        "the owner's card closed"
    );
    let since = drop_worker(&shared);
    store.waiter_opened("switchyard", Some("10.0.0.9")).unwrap();
    alert_down(&store, &config, &shared, since + alert_ms);
    let [alert] = alerts_to("switchyard").try_into().unwrap();
    assert!(
        alert
            .body
            .starts_with("Lane-host has been unreachable since "),
        "{}",
        alert.body
    );
    assert!(!alert.body.contains("would have had"), "{}", alert.body);
    assert_eq!(alerts_to("owner").len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// A config whose control host (`[service] host`) runs in `yardd`, with
/// `switchyard` activating on a day's budget: an activation can start for it
/// whichever worker host is down.
fn config_with_switchyard_activating(dir: &Path, listen: &str) -> Config {
    let charter = dir.join("switchyard.md");
    fs::write(&charter, "# Switchyard\n").unwrap();
    let text = yard_text(dir, listen).replacen(
        "# The host, from [hosts], yardd runs conductor passes on.\nhost = \"lane-host\"",
        "host = \"control\"",
        1,
    ) + &format!(
        "\n[hosts.control]\nlanes = 1\nbuilds = 1\n\n[roles.switchyard]\ncharter = {:?}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n",
        charter.display().to_string()
    );
    Config::parse(&text, dir).unwrap()
}

/// console-api.md Amendment 15: a host's alert goes to the role when the
/// role's only waiter is on that host but an activation can start for it.
#[test]
fn a_host_alert_goes_to_the_role_when_its_only_waiter_is_on_that_host_and_it_can_start() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-away-activation");
    let shared = Arc::new(Shared::new(1));
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config_with_switchyard_activating(&dir, &addr);
    let listener = Listener {
        config: crate::config::Live::from(config.clone()),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(config.park_routing());
    let alert_ms = config.service.host_alert_secs as i64 * 1000;

    let (_stream, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    wait_until("the worker to register", || {
        shared.workers.get("lane-host").is_some()
    });
    let connection = shared.workers.get("lane-host").unwrap();
    shared.workers.remove(&connection);
    let since = shared.workers.down_since("lane-host").unwrap();
    // The role's only waiter is on the host that is down.
    store
        .waiter_opened("switchyard", Some("127.0.0.1"))
        .unwrap();
    alert_down(&store, &config, &shared, since + alert_ms);
    let to = |to: &str| {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: to,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.addressee == to)
            .collect::<Vec<_>>()
    };
    let [alert] = to("switchyard").try_into().unwrap();
    assert!(!alert.body.contains("would have had"), "{}", alert.body);
    assert!(to("owner").is_empty());
    assert_eq!(store.activations(None, None).unwrap().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// console-api.md Amendment 15: when the control host's worker is down,
/// no activation can start, so the host's alert goes to the owner at once
/// even though the role has budget left.
#[test]
fn a_host_alert_goes_to_the_owner_when_the_control_hosts_worker_is_down() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-runner-down");
    let shared = Shared::new(1);
    // `lane-host` is both the host that is down and the control host.
    let mut config = config_with_switchyard_activating(&dir, "127.0.0.1:1");
    config.service.host = "lane-host".to_string();
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(config.park_routing());
    place_ticket_on(&store, "lane-host");
    let started = shared.workers.started();
    alert_down(
        &store,
        &config,
        &shared,
        started + config.service.host_alert_secs as i64 * 1000,
    );
    let card = store
        .open_card("host lane-host")
        .unwrap()
        .map(|root| store.post(root).unwrap())
        .expect("an open host card");
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    let _ = fs::remove_dir_all(&dir);
}

/// After `yardd` restarts, a down host's worker has not registered, so its
/// address is not known: a waiter from any address does not count, and the
/// owner gets the card at once.
#[test]
fn a_host_alert_after_a_restart_does_not_count_a_waiter_from_an_address() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-restart-away");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    place_ticket_on(&store, "lane-host");
    store.waiter_opened("switchyard", Some("10.0.0.9")).unwrap();
    assert_eq!(shared.workers.addr("lane-host"), None);
    let started = shared.workers.started();
    alert_down(
        &store,
        &config,
        &shared,
        started + config.service.host_alert_secs as i64 * 1000,
    );
    let card = store
        .open_card("host lane-host")
        .unwrap()
        .map(|root| store.post(root).unwrap())
        .expect("an open host card");
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A wait the last `yardd` left open is not connected after a restart, not
/// even for the grace a returned wait has.
#[test]
fn a_wait_left_open_by_the_last_run_does_not_count_after_a_restart() {
    let dir = temp_dir("waiters-restart");
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    store.waiter_opened("switchyard", None).unwrap();
    assert!(store.connected("switchyard", None).unwrap());
    store.waiters_reset().unwrap();
    assert!(!store.connected("switchyard", None).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

/// A ticket placed on `host`, so it reads as down while no worker is there.
fn place_ticket_on(store: &Store, host: &str) {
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
    store
        .append_event(
            ticket,
            crate::dispatcher::PLACED,
            &serde_json::json!({ "host": host }),
        )
        .unwrap();
}

#[test]
fn the_host_card_stands_after_a_restart_while_no_worker_has_registered() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-card-restart");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    // A card from before the restart; no ticket is placed on the host now
    // and no worker has connected, so the host reads as not down.
    let card = crate::store::cards::host_card(
        "lane-host",
        false,
        crate::types::Timestamp(1),
        crate::types::Timestamp(2),
        1,
        "switchyard",
    )
    .keyed("host lane-host");
    let root = store
        .write_card(crate::store::PostKind::Alert, "owner", None, None, &card)
        .unwrap()
        .id;
    let started = shared.workers.started();
    alert_down(&store, &config, &shared, started + 1);
    assert!(store.topic(root).unwrap().open, "the card stands");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_host_alert_from_before_cards_had_a_detail_stands_and_closes_when_the_worker_registers() {
    use crate::service::hosts::alert_down;
    use crate::store::{NewPost, PostKind};
    let dir = temp_dir("host-card-legacy");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let started = shared.workers.started();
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
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    // The alert the build before cards wrote: no detail, no key line.
    let old = store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "Host lane-host has had no worker for over 300 s (down since 1 ms since the \
                   epoch). If it will not return, `yard host forget lane-host` parks its tickets."
                .to_string(),
        })
        .unwrap();
    assert_eq!(old.detail, None);
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    // Still down at the upgrade: the old alert stands and no second is written.
    alert_down(&store, &config, &shared, started + alert_ms);
    assert_eq!(store.open_card("host lane-host").unwrap(), None);
    assert_eq!(
        store
            .open_card_or_legacy(
                "host lane-host",
                Some(&crate::store::cards::host_legacy_prefix("lane-host", false))
            )
            .unwrap(),
        Some(old.id)
    );
    let alerts = store
        .read_posts(&crate::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(alerts.len(), 1, "no duplicate alert");

    let (_stream, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    wait_until("the worker to register", || {
        shared.workers.get("lane-host").is_some()
    });
    alert_down(&store, &config, &shared, started + alert_ms + 1);
    let topic = store.topic(old.id).unwrap();
    assert!(!topic.open, "the old alert closed");
    assert_eq!(
        topic.replies.last().unwrap().body,
        "Lane-host is reachable again"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_supervisor_whose_lease_is_past_starts_nothing_and_exits_lost() {
    let dir = temp_dir("supervise-lease");
    let job = dir.join("job");
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    fs::write(job.join("findings"), "[]").unwrap();
    let lease = dir.join("lease");
    let ran = dir.join("ran");
    let supervise = |lease_ms: i64| {
        fs::write(&lease, lease_ms.to_string()).unwrap();
        let _ = fs::remove_file(job.join("lock"));
        let _ = fs::remove_file(job.join("exit"));
        let status = crate::testing::command(yard_binary())
            .arg("supervise")
            .arg("--dir")
            .arg(&job)
            .arg("--lease")
            .arg(&lease)
            .arg("--merge-stderr")
            .args(["--", "sh", "-c"])
            .arg(format!("touch {ran:?}"))
            .status()
            .unwrap();
        assert!(status.success());
        fs::read_to_string(job.join("exit")).unwrap()
    };
    assert_eq!(supervise(now_ms() - 1).trim(), "lost");
    assert!(!ran.exists(), "the job started past the lease");
    assert_eq!(supervise(now_ms() + 600_000).trim(), "0");
    assert!(ran.exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A passing check with a lease ends without the hold step meant for model
/// jobs: that step would run `<command[0]> watch <first output line>`, here
/// `sh watch job-1`, which runs a `watch` file in the supervisor's folder.
#[test]
fn a_passing_check_with_a_lease_is_not_held_like_a_model_job() {
    let dir = temp_dir("supervise-check-hold");
    let job = dir.join("job");
    let cwd = dir.join("cwd");
    fs::create_dir_all(&job).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    fs::write(job.join("findings"), "[]").unwrap();
    let lease = dir.join("lease");
    // A lease that never ends: this test does not exercise expiry.
    fs::write(&lease, u128::MAX.to_string()).unwrap();
    let ran = dir.join("watch-ran");
    fs::write(cwd.join("watch"), format!("touch {ran:?}\n")).unwrap();
    let status = crate::testing::command(yard_binary())
        .current_dir(&cwd)
        .arg("supervise")
        .arg("--dir")
        .arg(&job)
        .arg("--lease")
        .arg(&lease)
        .arg("--merge-stderr")
        .args(["--", "/bin/sh", "-c", "echo job-1"])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(job.join("exit")).unwrap().trim(), "0");
    assert!(!ran.exists(), "the hold step ran the watch file");
    let _ = fs::remove_dir_all(&dir);
}

/// The worker restarts while a job runs: the job and the runner live on,
/// and the new worker's `find` gets the running job's handle from the
/// runner, which the worker no longer holds anything of.
#[test]
fn a_worker_restarted_mid_job_finds_the_running_job_through_the_runner() {
    let dir = temp_dir("restart-find");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = "while [ ! -f go ]; do sleep 0.05; done".to_string();
    let key = "t-1-check-1000-1".to_string();
    let launch = Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    };
    let Message::Started { handle, .. } = yardd.call(launch, 1) else {
        panic!("not started")
    };

    // The worker dies mid-job and a new one starts on the same config.
    yardd.drop_connection();
    thread.join().unwrap();
    drop(worker);
    let addr = listener.local_addr().unwrap().to_string();
    let restarted = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = restarted.clone();
    let _again = serve_in_thread(serving);
    let (mut yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    assert!(
        jobs.iter()
            .any(|job| job.key == key && job.state == protocol::JobDirState::Running),
        "{jobs:?}"
    );
    let found = yardd.call(
        Message::Find {
            id: 2,
            key: key.clone(),
        },
        2,
    );
    match found {
        Message::Reply { ok, .. } => assert_eq!(ok, serde_json::json!(handle)),
        other => panic!("{other:?}"),
    }
    fs::write(lane.join("go"), "").unwrap();
    yardd.until("finished", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });
    let _ = fs::remove_dir_all(&dir);
}

/// `yard runner --confined` refuses to start where it can read the token or
/// write the lease, and starts once it can do neither.
#[test]
fn a_confined_runner_starts_only_with_the_token_unreadable_and_the_lease_unwritable() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: root reads and writes every file");
        return;
    }
    let dir = temp_dir("confined-permissions");
    let mut config = worker_config(&dir, "unused", RIGHT);
    let leases = dir.join("leases");
    fs::create_dir_all(&leases).unwrap();
    config.lease = Some(leases.join("lease"));
    fs::write(config.lease(), "0").unwrap();
    let found = runner::unconfined(&config);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found[0].contains("token"), "{found:?}");

    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    mode(&config.token_file, 0o000).unwrap();
    mode(&config.lease(), 0o444).unwrap();
    mode(&leases, 0o555).unwrap();
    assert_eq!(runner::unconfined(&config), Vec::<String>::new());

    // A lease and parent that do not exist yet, under a directory the lane
    // can write: the lane could make both, so it is not confined.
    let mut missing = config.clone();
    missing.lease = Some(dir.join("absent/lease"));
    let found = runner::unconfined(&missing);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains(&dir.display().to_string()), "{found:?}");
    // Under one it cannot write, it is.
    missing.lease = Some(leases.join("absent/lease"));
    assert_eq!(runner::unconfined(&missing), Vec::<String>::new());

    // The command refuses with the reason before it binds anything.
    let file = dir.join("worker.toml");
    mode(&config.token_file, 0o600).unwrap();
    fs::write(
        &file,
        format!(
            "yardd = \"unused\"\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\n\
             worktrees = {:?}\nrunner = {:?}\nlease = {:?}\n",
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
            dir.join("runner.sock"),
            config.lease(),
        ),
    )
    .unwrap();
    let args = ["runner", "--confined", "--config", file.to_str().unwrap()];
    let error = runner::cli(args.map(std::ffi::OsString::from)).unwrap_err();
    assert!(matches!(error, WorkerError::Unconfined(_)), "{error}");
    assert!(error.to_string().contains("token"), "{error}");
    assert!(!dir.join("runner.sock").exists());
    mode(&leases, 0o755).unwrap();
    let _ = fs::remove_dir_all(&dir);
}

/// The processes of [`a_job_launched_through_the_worker_and_runner_...`]:
/// stopped when the test ends, however it ends.
struct Started(Vec<std::process::Child>);

impl Drop for Started {
    fn drop(&mut self) {
        for child in &mut self.0 {
            // A SIGTERM, which `sudo` passes on to the runner it started.
            // SAFETY: `kill` of a child's own pid.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
            let _ = child.wait();
        }
    }
}

/// The command's one-line output.
fn line_of(program: &str, args: &[&str]) -> String {
    let output = crate::testing::command(program).args(args).output();
    String::from_utf8_lossy(&output.unwrap().stdout)
        .trim()
        .to_string()
}

/// On a box set up as worker.md section 7 says, a job a worker launches runs
/// in the runner's process as the lane user, and the kernel refuses it the
/// worker's token file and the worker's `/proc/<pid>/environ`. This starts
/// the real `yard runner --confined` as the lane user and the real `yard
/// worker` as the test's own user, sends a `launch` for a check that probes
/// both through a fake yardd, and reads what the probe wrote.
///
/// It needs two users: set `YARD_TEST_LANE_USER` to a lane user other than
/// the one running the test, with passwordless `sudo -n -u <lane user> -g
/// <the test user's group>` (the group is what lets the worker reach the
/// runner's socket, as `Group=yard-worker` does in the unit) and a Linux
/// `/proc`. Without the variable it says so and passes: a test that is not
/// root cannot make a second user.
#[test]
fn a_job_launched_through_the_worker_and_runner_cannot_read_the_workers_token_or_environment() {
    let Some(lane_user) = crate::testing::opt_in("YARD_TEST_LANE_USER") else {
        eprintln!("skipped: set YARD_TEST_LANE_USER to a second user on a Linux box");
        return;
    };
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let me = line_of("id", &["-un"]);
    let group = line_of("id", &["-gn"]);
    assert_ne!(lane_user, me, "the lane user must not be the test's own");
    let dir = shared_temp_dir("kernel");
    mode(&dir, 0o755).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    // The worker's alone: the token file, and the directory of its lease.
    mode(&config.token_file, 0o600).unwrap();
    let leases = dir.join("leases");
    fs::create_dir_all(&leases).unwrap();
    mode(&leases, 0o755).unwrap();
    config.lease = Some(leases.join("lease"));
    // The runner's user makes its state in these, and runs the supervisor
    // from a copy of the binary it can reach.
    let lane = dir.join("lane");
    for path in [
        &lane,
        &config.state,
        &config.check_tmp,
        &config.clones,
        &config.worktrees,
    ] {
        fs::create_dir_all(path).unwrap();
        mode(path, 0o777).unwrap();
    }
    let yard = dir.join("yard");
    fs::copy(yard_binary(), &yard).unwrap();
    mode(&yard, 0o755).unwrap();
    config.yard = yard.clone();
    let file = dir.join("worker.toml");
    fs::write(
        &file,
        format!(
            "yardd = {:?}\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\n\
             worktrees = {:?}\nrunner = {:?}\nlease = {:?}\n",
            config.yardd,
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
            config.runner,
            config.lease(),
        ),
    )
    .unwrap();
    mode(&file, 0o644).unwrap();

    // The runner, as the lane user in the test user's group; then the worker.
    let mut started = Started(Vec::new());
    let runner = crate::testing::command("sudo")
        .args(["-n", "-u", &lane_user, "-g", &group])
        .arg(&yard)
        .args(["runner", "--confined", "--config"])
        .arg(&file)
        .spawn()
        .unwrap();
    started.0.push(runner);
    wait_until("the runner's socket", || config.runner.exists());
    let worker = crate::testing::command(&yard)
        .args(["worker", "--config"])
        .arg(&file)
        // Something in the worker's environment only it may read.
        .env("YARD_PROBE_SECRET", RIGHT)
        .spawn()
        .unwrap();
    let worker_pid = worker.id();
    started.0.push(worker);
    let (mut yardd, _) = accept_with(&listener, 7200, Vec::new());

    // The probe: who the job is, and whether it reads what is the worker's.
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = format!(
        "{{ id -un; cat {:?}; echo token=$?; cat /proc/{worker_pid}/environ; echo environ=$?; }} \
         > probe.out 2> probe.err; true",
        config.token_file
    );
    let key = "t-1-check-1000-1".to_string();
    let launch = Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    };
    let reply = yardd.call(launch, 1);
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    yardd.until("finished", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });

    let out = fs::read_to_string(lane.join("probe.out")).unwrap();
    let err = fs::read_to_string(lane.join("probe.err")).unwrap();
    assert_eq!(out.lines().next(), Some(lane_user.as_str()), "{out}{err}");
    assert!(out.contains("token=1"), "{out}{err}");
    assert!(out.contains("environ=1"), "{out}{err}");
    assert!(
        !out.contains(RIGHT),
        "the job read the worker's secret: {out}"
    );
    assert!(err.contains("Permission denied"), "{err}");
    drop(started);
    // What the runner's user made is its own to remove.
    let _ = crate::testing::command("sudo")
        .args(["-n", "-u", &lane_user, "rm", "-rf"])
        .args([&lane, &config.state, &config.check_tmp])
        .status();
    let _ = fs::remove_dir_all(&dir);
}

/// The test above skips without `YARD_TEST_LANE_USER`, so a plain `cargo
/// test` passes it untried: Linux CI must run it by name with the lane user
/// set, or CI goes green without it.
#[test]
fn linux_ci_runs_the_two_user_worker_test_with_a_lane_user() {
    let workflow = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows/yard.yml");
    let workflow = fs::read_to_string(&workflow).unwrap();
    let name = "worker::tests::\
        a_job_launched_through_the_worker_and_runner_cannot_read_the_workers_token_or_environment";
    let at = workflow
        .find(name)
        .expect("the workflow does not run the two-user worker test");
    // Only the shell command that names the test counts: join its continued lines.
    let joined = workflow[..at].replace("\\\n", " ");
    let command = joined.lines().last().unwrap();
    assert!(command.contains("YARD_TEST_LANE_USER=yard-test-lane"));
}

/// A tools repo `o/tools` in the worker's clones, and the commit of each
/// `(hello's output, the skill's text)` in turn.
fn tools_repo(dir: &Path, versions: &[(&str, &str)]) -> Vec<String> {
    let clone = dir.join("worker/clones/o/tools");
    fs::create_dir_all(clone.join("bin")).unwrap();
    fs::create_dir_all(clone.join("skills")).unwrap();
    git(&clone, &["init", "--quiet", "-b", "main"]);
    for (key, value) in [
        ("user.name", "yard test"),
        ("user.email", "yard-test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone, &["config", key, value]);
    }
    let mut shas = Vec::new();
    for (said, skill) in versions {
        let hello = clone.join("bin/hello");
        fs::write(&hello, format!("#!/bin/sh\necho {said}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hello, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(clone.join("skills/s.md"), skill).unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "--quiet", "-m", said]);
        let out = crate::testing::command("git")
            .arg("-C")
            .arg(&clone)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        shas.push(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    shas
}

/// A worker that keeps tools under `<dir>/tools`, connected to a fake yardd.
fn connected_pinned(
    dir: &Path,
) -> (
    Arc<Worker>,
    TcpListener,
    FakeYardd,
    std::thread::JoinHandle<()>,
) {
    fs::create_dir_all(dir.join("bin")).unwrap();
    let tools = dir.join("tools");
    connected_with(dir, 7200, move |worker| {
        worker.config.tools = Some(tools);
    })
}

/// Point the link `link` at `version` named as a version was before
/// `delegate` left yard, with a `delegate` hash after its commit: one that
/// cannot be made again. Returns that name.
fn delegate_named(link: &Path, version: &str) -> String {
    let old = format!("{version}-11111111");
    let target = fs::read_link(link).unwrap().with_file_name(&old);
    fs::remove_file(link).unwrap();
    std::os::unix::fs::symlink(target, link).unwrap();
    old
}

/// Send deploy `n` of `sha` and wait for its answer.
fn deploy(yardd: &mut FakeYardd, sha: &str, n: u64) -> Message {
    yardd.send(&Message::Tools {
        sha: sha.to_string(),
        n,
        repo: "o/tools".to_string(),
        forbid: vec!["/home/".to_string()],
    });
    yardd.until("the deploy's answer", |line| match &line {
        Message::ToolsOk { n: got, .. } | Message::ToolsFailed { n: got, .. } if *got == n => {
            Some(line)
        }
        _ => None,
    })
}

/// A check in `lane` that runs `hello` and reads its skill into
/// `<name>.before`, makes `<name>.ready` once that is written whole, waits
/// for `<name>.go`, then does so again into `<name>.after`.
fn pinned_check(lane: &Path, name: &str) -> Order {
    let mut order = check_order(lane);
    order.pin_tools = true;
    order.check.as_mut().unwrap().check = format!(
        "{{ hello; cat \"$YARD_TOOLS/skills/s.md\"; }} > {name}.before; \
         : > {name}.ready; \
         while [ ! -f {name}.go ]; do sleep 0.05; done; \
         {{ hello; cat \"$YARD_TOOLS/skills/s.md\"; }} > {name}.after"
    );
    order
}

/// Read until the worker has said each of `keys` finished: the job's files
/// are written whole by then, which a file's being there is not.
fn finished(yardd: &mut FakeYardd, keys: &[&str]) {
    let mut left: std::collections::BTreeSet<&str> = keys.iter().copied().collect();
    while !left.is_empty() {
        let key = yardd.until("a job to finish", |line| match line {
            Message::Finished { key, .. } => Some(key),
            _ => None,
        });
        left.remove(key.as_str());
    }
}

fn launched(yardd: &mut FakeYardd, id: u64, key: &str, order: Order) -> Message {
    let launch = Message::Launch {
        id,
        key: key.to_string(),
        order: Box::new(order),
        token: None,
    };
    yardd.call(launch, id)
}

fn version_of(reply: &Message) -> String {
    match reply {
        Message::Started {
            tools: Some(tools), ..
        } => tools.version.clone(),
        Message::ToolsOk { version, .. } => version.clone(),
        other => panic!("{other:?}"),
    }
}

/// A job started before a deploy runs its own version's script and skill
/// after it; one started after runs the new ones.
#[test]
fn a_job_keeps_the_tools_it_started_with_across_a_deploy() {
    let dir = temp_dir("tools-pin");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (_worker, _listener, mut yardd, _thread) = connected_pinned(&dir);

    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let before = launched(&mut yardd, 1, "t-1-check-1000-1", pinned_check(&lane, "a"));
    assert_eq!(version_of(&before), v1);
    wait_until("job a to start", || lane.join("a.ready").exists());

    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    assert_ne!(v1, v2);
    let after = launched(&mut yardd, 2, "t-1-check-1000-2", pinned_check(&lane, "b"));
    assert_eq!(version_of(&after), v2);
    fs::write(lane.join("a.go"), "").unwrap();
    fs::write(lane.join("b.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1", "t-1-check-1000-2"]);
    let read = |name: &str| fs::read_to_string(lane.join(name)).unwrap();
    assert_eq!(
        read("a.after"),
        "one\nskill one",
        "the deploy reached a running job"
    );
    assert_eq!(read("b.after"), "two\nskill two");
    yardd.drop_connection();
}

/// `retool` moves a running job's link, so its next script is the new one.
#[test]
fn retool_moves_a_running_job_to_the_current_version() {
    let dir = temp_dir("tools-retool");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (_worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    let retool = Message::Retool {
        id: 2,
        key: key.to_string(),
        to: None,
    };
    match yardd.call(retool, 2) {
        Message::Reply { ok, .. } => {
            assert_eq!(ok, serde_json::json!({"from": v1, "to": v2}));
        }
        other => panic!("{other:?}"),
    }
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &[key]);
    assert_eq!(
        fs::read_to_string(lane.join("a.after")).unwrap(),
        "two\nskill two"
    );
    // A version that is not installed and cannot be made is refused.
    let retool = Message::Retool {
        id: 3,
        key: key.to_string(),
        to: Some("0000000000ff-00000000".to_string()),
    };
    assert!(matches!(yardd.call(retool, 3), Message::Error { .. }));
    yardd.drop_connection();
}

/// A `retool` queued on the ticket's lock when its connection drops never
/// moves the link: `yardd` may read the link on its next connection, find it
/// unmoved and settle the written move as not made, and a move after that
/// would leave the job's record naming a version it does not run. The read
/// of the link waits on the same lock, so it never sees the link before a
/// move that is under way.
#[test]
fn a_retool_held_on_the_ticket_lock_across_a_reconnect_never_moves_the_link() {
    let dir = temp_dir("tools-retool-held");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    let link = worker.config.state.join(key).join("tools");
    let runner = runner_for(&worker.config);
    let served = runner.served.load(Ordering::SeqCst);

    let lock = ticket_lock(&worker.config.state, "t-1").unwrap();
    lock.lock().unwrap();
    let queued = runner.queued.load(Ordering::SeqCst);
    yardd.send(&Message::Retool {
        id: 2,
        key: key.to_string(),
        to: Some(v2.clone()),
    });
    wait_until("the retool to queue on the ticket lock", || {
        runner.queued.load(Ordering::SeqCst) == queued + 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread_ok(serving);
    let mut yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    // yardd's recovery reads the link on the new connection.
    yardd.send(&Message::ToolsOf {
        id: 3,
        key: key.to_string(),
    });
    wait_until("the read to queue on the ticket lock", || {
        runner.queued.load(Ordering::SeqCst) == queued + 2
    });
    lock.unlock().unwrap();
    let read = yardd.until("the read's reply", |line| match line {
        Message::Reply { id: 3, ok } => Some(ok),
        _ => None,
    });
    wait_until("the queued retool to be handled", || {
        runner.served.load(Ordering::SeqCst) == served + 2
    });
    assert_eq!(read["version"], serde_json::json!(v1));
    assert_eq!(
        runner::link_version(link.parent().unwrap()).as_deref(),
        Some(v1.as_str()),
        "a retool from a dropped connection moved the link after yardd read it"
    );
    fs::write(lane.join("a.go"), "").unwrap();
    yardd.drop_connection();
}

/// A resume whose version GC or a person removed gets it installed again;
/// one whose version cannot be made again fails, naming it.
#[test]
fn a_resume_whose_version_is_gone_gets_it_again_or_fails_naming_it() {
    let dir = temp_dir("tools-gone");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    // The ended job the resume continues, pinned to v1.
    let from = "t-1-build-1000-1";
    let from_dir = worker.config.state.join(from);
    fs::create_dir_all(&from_dir).unwrap();
    std::os::unix::fs::symlink(tools.dir(&v1), from_dir.join("tools")).unwrap();
    let resume = |worktree: &Path| Order {
        pin_tools: true,
        kind: JobKind::Build,
        model: Some("m".to_string()),
        prompt: Some("go on".to_string()),
        check: None,
        resume: Some(from.to_string()),
        ..check_order(worktree)
    };

    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let reply = launched(&mut yardd, 1, "t-1-build-1000-2", resume(&dir));
    assert!(tools.has(&v1), "the gone version was not installed again");
    if let Message::Error { error, .. } = &reply {
        assert!(!error.message.contains(runner::TOOLS_GONE), "{error:?}");
    }

    // The job the resume continues names v1 as it was named with a
    // `delegate` hash: that version cannot be made again.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    delegate_named(&from_dir.join("tools"), &v1);
    match launched(&mut yardd, 2, "t-1-build-1000-3", resume(&dir)) {
        Message::Error { error, .. } => {
            assert!(error.message.contains(&v1), "{error:?}");
            assert!(
                error.message.contains("could not be installed again"),
                "{error:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
}

/// A running job whose version is removed, named with a `delegate` hash so
/// it cannot be made again, is failed with the version
/// named in its log, not left on a dangling link (found at a deploy's GC).
#[test]
fn a_running_job_whose_version_is_gone_for_good_is_failed_naming_it() {
    let dir = temp_dir("tools-gone-running");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());

    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    delegate_named(&worker.config.state.join(key).join("tools"), &v1);
    // The next deploy's GC finds the job's version gone. It runs before the
    // deploy is answered, so the job's end may come first: keep both.
    yardd.send(&Message::Tools {
        sha: shas[1].clone(),
        n: 2,
        repo: "o/tools".to_string(),
        forbid: vec!["/home/".to_string()],
    });
    let (mut deployed, mut ended) = (false, None);
    while !deployed || ended.is_none() {
        yardd.until("the deploy's answer and the failed job's end", |line| {
            match line {
                Message::ToolsOk { n: 2, .. } => deployed = true,
                Message::Finished {
                    key: got,
                    ended: end,
                } if got == key => ended = Some(end),
                _ => return None,
            }
            Some(())
        });
    }
    let ended = ended.unwrap();
    assert_eq!(ended.state, crate::ports::job_runner::JobState::Failed);
    let log = fs::read_to_string(worker.config.state.join(key).join("stdout")).unwrap();
    assert!(log.contains(&v1), "{log}");
    assert!(log.contains(TOOLS_GONE_AGAIN), "{log}");
    yardd.drop_connection();
}

/// A deploy whose `bin/` holds a forbidden string fails, and `current`
/// stays.
#[test]
fn a_deploy_with_a_forbidden_string_fails_and_current_stays() {
    let dir = temp_dir("tools-forbid");
    let shas = tools_repo(&dir, &[("one", "s"), ("/home/x", "s")]);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    match deploy(&mut yardd, &shas[1], 2) {
        Message::ToolsFailed { reason, sha, .. } => {
            assert_eq!(sha, shas[1]);
            assert!(reason.contains("bin/hello"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    assert_eq!(tools.current().unwrap().version, v1);
    yardd.drop_connection();
}

/// A worker registers with the version its `current` names.
#[test]
fn register_names_the_current_version() {
    let dir = temp_dir("tools-register");
    let shas = tools_repo(&dir, &[("one", "s")]);
    let (worker, listener, mut yardd, thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 4));
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread(serving);
    let (yardd, register) = accept_with(&listener, 7200, Vec::new());
    match register {
        Message::Register { pinned, tools, .. } => {
            assert!(pinned);
            assert_eq!(tools, Some(protocol::ToolsAt { version: v1, n: 4 }));
        }
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
}

/// With the runner split, a tools dir the runner's user can write stops
/// the worker's start, naming it.
#[test]
fn a_tools_dir_the_runner_can_write_fails_a_split_workers_start() {
    let dir = temp_dir("tools-writable");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    let tools = dir.join("tools");
    fs::create_dir_all(&tools).unwrap();
    config.tools = Some(tools.clone());
    let worker = Worker::new(config).unwrap();
    worker.pretend_split.store(true, Ordering::SeqCst);
    let worker = Arc::new(worker);
    match worker.run() {
        Err(WorkerError::ToolsWritable(path)) => {
            assert_eq!(path, fs::canonicalize(&tools).unwrap());
        }
        other => panic!("{other:?}"),
    }
}

/// `o/tools`'s clone and its `origin`, a bare repo that refuses an upload
/// unless `YARD_TOKEN` or `YARD_GIT_TOKEN` is `token` (and logs `YARD_TOKEN` to
/// `upload-pack.log` in `dir`): git runs the command the clone names as
/// `uploadpack` in the fetch's own environment. `origin` gets a second
/// commit the clone lacks; returns the clone's own commit and that one.
fn tools_origin_that_wants_a_token(dir: &Path, token: &str) -> (String, String) {
    let shas = tools_repo(dir, &[("one", "skill one")]);
    let clone = dir.join("worker/clones/o/tools");
    let origin = dir.join("origin.git");
    git(
        dir,
        &[
            "clone",
            "--quiet",
            "--bare",
            clone.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    git(
        &clone,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    // A merge to the tools repo after the clone's last fetch.
    let other = dir.join("other");
    git(
        dir,
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    fs::write(other.join("bin/hello"), "#!/bin/sh\necho two\n").unwrap();
    for (key, value) in [("user.name", "t"), ("user.email", "t@example.invalid")] {
        git(&other, &["config", key, value]);
    }
    git(&other, &["commit", "--quiet", "-am", "two"]);
    git(&other, &["push", "--quiet", "origin", "HEAD:main"]);
    let new = String::from_utf8(
        crate::testing::command("git")
            .arg("-C")
            .arg(&other)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    assert_ne!(new, shas[0]);
    let guard = dir.join("guarded-upload-pack");
    fs::write(
        &guard,
        format!(
            "#!/bin/sh\necho \"YARD_TOKEN=[$YARD_TOKEN]\" >> {log:?}\n\
             [ \"$YARD_TOKEN\" = {token:?} ] || [ \"$YARD_GIT_TOKEN\" = {token:?} ] \
             || {{ echo 'refused: not signed in' >&2; exit 1; }}\n\
             exec git upload-pack \"$@\"\n",
            log = dir.join("upload-pack.log")
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &clone,
        &[
            "config",
            "remote.origin.uploadpack",
            guard.to_str().unwrap(),
        ],
    );
    (shas[0].clone(), new)
}

/// Every file under `root` that holds `needle`.
fn files_holding(root: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            stack.extend(fs::read_dir(&path).unwrap().flatten().map(|e| e.path()));
        } else if meta.is_file()
            && fs::read(&path)
                .unwrap_or_default()
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        {
            found.push(path);
        }
    }
    found
}

/// A worker with a tools repo as `o/tools` whose origin has a commit its
/// clone has not fetched, and refuses a fetch that carries no token (D-213-5):
/// the deploy takes the commit through the host's own git, which runs it with
/// the worker's token in that process's environment, and the token is left
/// in no file of the tools dir, the clone's config or yard's git config.
#[test]
fn a_commit_the_clone_lacks_is_fetched_through_the_hosts_authenticated_git() {
    let dir = temp_dir("tools-fetch");
    let (_, new) = tools_origin_that_wants_a_token(&dir, RIGHT);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let config = worker
        .config
        .clones
        .join(crate::ports::git::live::GLOBAL_CONFIG);
    assert!(!config.exists());

    match deploy(&mut yardd, &new, 1) {
        Message::ToolsOk { .. } => {}
        other => panic!("{other:?}"),
    }
    assert!(
        config.exists(),
        "the fetch did not run through the host's git"
    );
    let tools = worker.config.tools.as_ref().unwrap();
    let held = files_holding(tools, RIGHT);
    assert!(held.is_empty(), "the token is in {held:?}");
    for kept in [worker.config.clones.join("o/tools/.git/config"), config] {
        assert!(files_holding(&kept, RIGHT).is_empty(), "{kept:?}");
    }
    yardd.drop_connection();
}

/// On a split host the runner reads its own clone, and fetches with the
/// GitHub token the worker sends in that one call: without it the origin
/// refuses. It reaches the git process as `YARD_GIT_TOKEN`, never as a `yard`
/// token: the runner holds none of the worker's.
#[test]
fn the_runner_fetches_a_missing_tools_commit_with_the_github_token_of_that_call_only() {
    let dir = temp_dir("tools-fetch-runner");
    let (_, new) = tools_origin_that_wants_a_token(&dir, RIGHT);
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let tree = |token: Option<&str>| {
        runner.tools_tree(
            "o/tools",
            &new,
            token.map(|t| crate::ports::job_runner::LaneToken(t.to_string())),
        )
    };
    let refused = tree(None).err().expect("no token, no fetch");
    assert!(refused.to_string().contains("refused"), "{refused}");
    assert!(tree(Some("wrong-token-of-at-least-32-bytes")).is_err());
    assert!(tree(Some(RIGHT)).is_ok());
    // Nothing the runner wrote holds it.
    assert!(files_holding(&dir.join("worker"), RIGHT).is_empty());
    let seen = fs::read_to_string(dir.join("upload-pack.log")).unwrap();
    assert!(seen.lines().count() >= 3, "{seen}");
    // The token the fetch was given is `YARD_GIT_TOKEN`, not `YARD_TOKEN`.
    assert!(
        !seen.contains(RIGHT),
        "it reached the fetch as a `yard` token: {seen}"
    );
}

/// The GitHub token a split host's worker sends the runner for a tools fetch
/// is asked of `yardd` as `yard gh-token --read-only`: what a lane's own git
/// call gets for that repo, never the worker's own conductor set, which
/// writes (D-213-5, finding 1108). The worker's `yard` token reaches only
/// that one process.
#[test]
fn the_runner_gets_a_read_only_github_token_never_the_workers_own_set() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("tools-token-read-only");
    let asked = dir.join("asked");
    let yard = dir.join("fake-yard");
    fs::write(
        &yard,
        format!(
            "#!/bin/sh\necho \"$@ token=$YARD_TOKEN git=$YARD_GIT_TOKEN\" > {asked:?}\n\
             echo ghs_readonly\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.yard = yard;
    let worker = Worker::new(config).unwrap();
    assert_eq!(worker.github_token("o/tools").unwrap(), "ghs_readonly");
    let line = fs::read_to_string(&asked).unwrap();
    assert!(
        line.starts_with("gh-token --read-only --repo o/tools "),
        "{line}"
    );
    assert!(line.contains(&format!("token={RIGHT}")), "{line}");
    assert!(!line.contains("credential"), "{line}");
}

/// With no `[tools]` in yard.toml (the order's `pin_tools` is false) a job
/// starts unpinned, however the host's worker.toml keeps tools.
#[test]
fn a_job_of_a_yardd_with_no_tools_starts_unpinned_whatever_the_host_keeps() {
    let dir = temp_dir("tools-unpinned");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    version_of(&deploy(&mut yardd, &shas[0], 1));

    let mut order = pinned_check(&lane, "a");
    order.pin_tools = false;
    match launched(&mut yardd, 1, "t-1-check-1000-1", order) {
        Message::Started { tools, .. } => assert_eq!(tools, None),
        other => panic!("{other:?}"),
    }
    assert!(
        fs::symlink_metadata(worker.config.state.join("t-1-check-1000-1/tools")).is_err(),
        "an unpinned job has no tools link"
    );
    let on = launched(&mut yardd, 2, "t-1-check-1000-2", pinned_check(&lane, "b"));
    assert!(
        matches!(on, Message::Started { tools: Some(_), .. }),
        "{on:?}"
    );
    fs::write(lane.join("a.go"), "").unwrap();
    fs::write(lane.join("b.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1", "t-1-check-1000-2"]);
    yardd.drop_connection();
}

/// A new job whose `current` version directory has gone gets it installed
/// again, or fails naming the version; it never starts on a dangling link.
#[test]
fn a_new_job_whose_current_version_is_gone_gets_it_again_or_fails_naming_it() {
    let dir = temp_dir("tools-current-gone");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());

    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let again = launched(&mut yardd, 1, "t-1-check-1000-1", pinned_check(&lane, "a"));
    assert_eq!(version_of(&again), v1);
    assert!(tools.has(&v1), "the version was not installed again");
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1"]);

    // `current` names v1 as it was named with a `delegate` hash: that
    // version cannot be made again.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let deploys = worker.config.tools.as_ref().unwrap().join(".deploys/1");
    delegate_named(&deploys, &v1);
    match launched(&mut yardd, 2, "t-1-check-1000-2", pinned_check(&lane, "b")) {
        Message::Error { error, .. } => {
            assert!(error.message.contains(&v1), "{error:?}");
            assert!(error.message.contains(TOOLS_GONE_AGAIN), "{error:?}");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !worker.config.state.join("t-1-check-1000-2").exists(),
        "no job dir with a dangling link"
    );
    yardd.drop_connection();
}

/// A job dir that exists (a launch made again) and a job that runs both
/// name a version: when it is gone it is installed again.
#[test]
fn a_version_a_job_dir_names_is_installed_again_when_it_is_gone() {
    let dir = temp_dir("tools-dir-gone");
    let shas = tools_repo(&dir, &[("one", "s"), ("two", "s"), ("three", "s")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    // `current` has moved on, so it cannot stand in for the job's version.
    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    assert_ne!(v1, v2);

    // The launch comes again, as after a reconnect, with the version gone.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let again = launched(&mut yardd, 2, key, pinned_check(&lane, "a"));
    assert!(matches!(again, Message::Started { .. }), "{again:?}");
    assert!(
        tools.has(&v1),
        "a job dir's version was not installed again"
    );

    // A deploy's GC does the same for a running job.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    version_of(&deploy(&mut yardd, &shas[2], 3));
    assert!(
        tools.has(&v1),
        "a running job's version was not installed again"
    );
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &[key]);
    yardd.drop_connection();
}

/// When the last job on an old version ends, with no deploy after it, the
/// version goes.
#[test]
fn a_version_goes_when_the_last_job_on_it_ends() {
    let dir = temp_dir("tools-gc-at-end");
    let shas = tools_repo(
        &dir,
        &[("1", "s"), ("2", "s"), ("3", "s"), ("4", "s"), ("5", "s")],
    );
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    for (n, sha) in shas.iter().enumerate().skip(1) {
        version_of(&deploy(&mut yardd, sha, n as u64 + 1));
    }
    assert!(tools.has(&v1), "a version a job runs is kept");

    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &[key]);
    wait_until("the version to go with its last job", || !tools.has(&v1));
    assert_eq!(tools.versions().len(), 3);
    yardd.drop_connection();
}

/// A check's base run goes on after its check's shell has ended and runs
/// through the check's link: the runner lists it on the check's version, so
/// the GC does not remove that version under it.
#[test]
fn a_base_run_counts_as_a_job_on_its_checks_version() {
    let dir = temp_dir("tools-base-job");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let state = &runner.config.state;
    let check = state.join("t-1-check-1000-1");
    fs::create_dir_all(&check).unwrap();
    std::os::unix::fs::symlink(dir.join("tools/v1"), check.join("tools")).unwrap();
    // The check's shell has ended; its base run has begun.
    fs::write(check.join("exit"), "1").unwrap();
    fs::write(check.join("lock"), "1").unwrap();
    let base = state.join("t-1-check-1000-1-base");
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("lock"), "1").unwrap();
    let jobs = runner.jobs();
    let entry = |key: &str| jobs.iter().find(|job| job.key == key).unwrap();
    assert_eq!(entry("t-1-check-1000-1").state, JobDirState::Ended);
    let base = entry("t-1-check-1000-1-base");
    assert_eq!(base.state, JobDirState::Running);
    assert_eq!(base.tools.as_deref(), Some("v1"));
}

/// A model job on a host whose `worker.toml` has no `[skills]` reads its
/// harness's live skills dir: its record says so. A check has no harness, and
/// a host that lists its harnesses names only the ones with no variable.
#[test]
fn a_host_with_no_skills_table_reports_its_model_jobs_skills_unpinned() {
    let dir = temp_dir("tools-skills-unpinned");
    let state = |config: &WorkerConfig, key: &str, kind: &str| {
        let job = config.state.join(key);
        fs::create_dir_all(&job).unwrap();
        fs::write(job.join("kind"), kind).unwrap();
        std::os::unix::fs::symlink(dir.join("tools/v1"), job.join("tools")).unwrap();
    };
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    state(&config, "t-1-build-1000-1", "build");
    state(&config, "t-1-check-1000-1", "check");
    let unpinned = |config: &WorkerConfig, key: &str| {
        runner::Runner::new(config.clone())
            .job_tools(key)
            .unwrap()
            .unpinned
    };
    assert_eq!(
        unpinned(&config, "t-1-build-1000-1"),
        [runner::NO_SKILLS_TABLE]
    );
    assert!(unpinned(&config, "t-1-check-1000-1").is_empty());
    config
        .skills
        .insert("one".to_string(), "ONE_DIR".to_string());
    config.skills.insert("two".to_string(), String::new());
    assert_eq!(unpinned(&config, "t-1-build-1000-1"), ["two"]);
}

/// A model job whose `exit` is written has ended, whatever its lock says:
/// its supervisor held the harness itself and holds nothing after. The
/// worker's `fail` leaves it as it ended.
#[test]
fn a_model_job_with_its_exit_written_has_ended_and_fail_leaves_it() {
    use crate::ports::job_runner::live::process_start;
    let dir = temp_dir("tools-fail-model-ended");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let state = &runner.config.state;
    let at = state.join("t-1-build-1000-1");
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("exit"), "0").unwrap();
    let me = std::process::id();
    fs::write(
        at.join("lock"),
        format!("{me} {}", process_start(me).unwrap()),
    )
    .unwrap();
    let entry = runner
        .jobs()
        .into_iter()
        .find(|j| j.key == "t-1-build-1000-1")
        .unwrap();
    assert_eq!(entry.state, JobDirState::Ended);
    let note = "tools version v1 is gone and could not be installed again";
    runner.fail("t-1-build-1000-1", note).unwrap();
    assert!(!at.join("timeout").exists());
    assert!(!at.join("stderr").exists());
}

/// A running model job the worker fails, because its tools version is gone,
/// has the reason in the log its result is read from as soon as its end can
/// be seen: the stop lets the job's own watcher read the end and send
/// `ended`, and the worker keeps that first result.
#[test]
fn a_failed_model_job_names_its_reason_before_its_stop_lets_its_end_be_read() {
    use crate::ports::job_runner::live::process_start;
    use std::io::{BufRead, Write};
    let dir = temp_dir("tools-fail-model-order");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    // The job's `ctl` socket must fit a socket address, which a check's
    // deep temp dir does not, so its state is a short dir under /tmp.
    struct Short(PathBuf);
    impl Drop for Short {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let short = Short(PathBuf::from(format!("/tmp/yfo-{}", std::process::id())));
    let _ = fs::remove_dir_all(&short.0);
    config.state = short.0.join("s");
    let runner = Arc::new(runner::Runner::new(config));
    let key = "t-1-build-1000-1";
    let at = runner.config.state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("findings"), "[]").unwrap();
    let me = std::process::id();
    fs::write(
        at.join("lock"),
        format!("{me} {}", process_start(me).unwrap()),
    )
    .unwrap();
    // The job's supervisor: asked to stop, it stops its harness and writes
    // `exit`, and the watcher reads the end before the stop returns.
    let ctl =
        std::os::unix::net::UnixListener::bind(at.join(crate::ports::job_runner::builtin::CTL))
            .unwrap();
    let supervisor = std::thread::spawn({
        let (runner, at) = (runner.clone(), at.clone());
        move || {
            let (stream, _) = ctl.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "stop");
            fs::write(at.join("exit"), "0").unwrap();
            let ended = runner.ended(key).unwrap().expect("the job has ended");
            let log = fs::read_to_string(at.join(&ended.log)).unwrap_or_default();
            writeln!(&stream, "stopping").unwrap();
            log
        }
    });
    let note = "tools version v1 is gone and could not be installed again";
    runner.fail(key, note).unwrap();
    let log = supervisor.join().unwrap();
    assert!(
        log.contains(note),
        "the end was read without the reason: {log:?}"
    );
}

/// A model job dir with its `exit` written and a token file that cannot be
/// removed: `token` is a dir holding a file. `release` puts a plain token
/// file in its place, which can be.
fn ended_with_held_token(state: &Path, key: &str) -> (PathBuf, impl Fn()) {
    let at = state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("exit"), "0").unwrap();
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    let release = move || {
        fs::remove_dir_all(&token).unwrap();
        fs::write(&token, "yard_lane_left").unwrap();
    };
    (at, release)
}

/// Worker discovery does not list a job ended while its token file is left:
/// each look tries the removal again, and the job is `ended` once it works.
#[test]
fn a_job_with_its_token_file_left_is_not_listed_ended_until_it_is_removed() {
    let dir = temp_dir("token-held-discovery");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&runner.config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let listed = || {
        runner
            .jobs()
            .into_iter()
            .find(|j| j.key == key)
            .unwrap()
            .state
    };
    for _ in 0..2 {
        assert_eq!(runner::dir_state(&at), JobDirState::Running);
        assert_eq!(listed(), JobDirState::Running);
    }
    release();
    assert_eq!(listed(), JobDirState::Ended);
    assert!(!token.exists());
    let _ = fs::remove_dir_all(&dir);
}

/// The worker's `fail` on an ended job whose token file cannot be removed
/// is an error naming the file, and leaves the job as it ended; a later
/// `fail` removes it.
#[test]
fn fail_on_an_ended_job_retries_its_token_file_removal() {
    let dir = temp_dir("token-held-fail");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&runner.config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let note = "the worker gave up on it";
    for _ in 0..2 {
        let Err(error) = runner.fail(key, note) else {
            panic!("fail removed a token file it could not")
        };
        let error = error.to_string();
        assert!(error.contains(&token.display().to_string()), "{error}");
    }
    release();
    runner.fail(key, note).unwrap();
    assert!(!token.exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");
    assert!(!at.join("timeout").exists());
    assert!(!at.join("stderr").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that starts with an ended job whose token file was left waits
/// on it, and keeps trying the removal until it works.
#[test]
fn a_runner_started_after_a_job_left_its_token_file_removes_it() {
    let dir = temp_dir("token-held-restart");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let _runner = runner_for(&config);
    // The runner's own listing is the first failed removal; the wait on the
    // job is the second, and its retry the third.
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 3
    });
    assert!(token.join("held").exists());
    release();
    wait_until("the token file's removal", || !token.exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");
    let _ = fs::remove_dir_all(&dir);
}

/// While a job's token file cannot be removed the runner answers a `result`
/// with no end, not an error, so the conductor's wait goes on; and when
/// another consumer removes the file first, the runner's wait still sends
/// `finished` at once, not at the conductor's next poll.
#[test]
fn a_job_holding_its_token_file_has_no_result_yet_and_finishes_when_another_consumer_removes_it() {
    let dir = temp_dir("token-held-result");
    let key = "t-1-build-1000-1";
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        let _ = ended_with_held_token(&worker.config.state, key);
    });
    let at = worker.config.state.join(key);
    let runner = runner_for(&worker.config);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 3
    });
    assert!(runner.ended(key).unwrap().is_none());
    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    // The listing a worker makes is the other consumer.
    assert_eq!(runner::dir_state(&at), JobDirState::Ended);
    yardd.until("the job's end", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });
    assert!(!token.exists());
    assert!(runner.ended(key).unwrap().is_some());
    yardd.drop_connection();
}

/// The same end, with the worker not yet the live connection when the runner
/// reports it (the window `connected_with` leaves on a loaded host, held open
/// here with `stop_hold`): yardd was told at `register` that the job was
/// running, so its `finished` must still reach yardd.
#[test]
fn a_job_that_ends_while_its_worker_is_still_registering_is_still_finished_to_yardd() {
    let dir = temp_dir("token-held-registering");
    let key = "t-1-build-1000-1";
    let (hold, held) = std::sync::mpsc::channel();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        *worker.stop_hold.lock().unwrap() = Some(held);
        let _ = ended_with_held_token(&worker.config.state, key);
    });
    let at = worker.config.state.join(key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 3
    });
    fs::remove_dir_all(&token).unwrap();
    assert_eq!(runner::dir_state(&at), JobDirState::Ended);
    wait_until("the runner's end to reach the worker", || {
        worker.lock_finished().keys.contains_key(key)
    });
    // The worker becomes the live connection; its first `capacity` follows.
    hold.send(()).unwrap();
    let finished_first = yardd.until(
        "the job's end or the worker's capacity",
        |line| match line {
            Message::Finished { key: got, .. } if got == key => Some(true),
            Message::Capacity { .. } => Some(false),
            _ => None,
        },
    );
    assert!(finished_first, "the worker dropped the job's `finished`");
    yardd.drop_connection();
}

/// A runner that starts with a job whose supervisor was killed before it
/// wrote `exit`, and whose token file cannot be removed, does not give the
/// job up: its wait tries again, and once the file goes it records the job
/// `lost` and sends `finished`.
#[test]
fn a_runner_retries_the_token_file_of_a_lost_job_with_no_exit() {
    let dir = temp_dir("token-held-lost");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1000-1";
    let at = config.state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("lock"), format!("{} {NO_START}", dead_pid())).unwrap();
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    assert_eq!(runner::dir_state(&at), JobDirState::Lost);
    let _runner = runner_for(&config);
    // Only the runner's wait removes a lost job's token file: two failures
    // are its first try and its retry.
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 2
    });
    assert!(!at.join("exit").exists());
    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    wait_until("the lost job's exit", || at.join("exit").exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap().trim(), "lost");
    assert!(!token.exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A job that holds its token file past its `exit` is listed running, so
/// the tools GC at a deploy counts it, and fails it when its version is
/// gone for good: that `fail` cannot remove the file and is an error the
/// worker logs, not a stop of the GC. The next deploy's GC finds the removal
/// works and the job ended, its `exit` as written.
#[test]
fn a_deploys_gc_retries_the_token_file_of_a_job_it_could_not_fail() {
    let dir = temp_dir("tools-gone-token-held");
    let shas = tools_repo(&dir, &[("one", "s1"), ("two", "s2"), ("three", "s3")]);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&worker.config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    std::os::unix::fs::symlink(tools.dir(&v1), at.join("tools")).unwrap();
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    delegate_named(&at.join("tools"), &v1);

    // Its listing and then the `fail` the GC sends each fail to remove it.
    deploy(&mut yardd, &shas[1], 2);
    assert!(crate::ports::job_runner::builtin::failed_removals(&at) >= 2);
    assert!(token.join("held").exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");

    release();
    deploy(&mut yardd, &shas[2], 3);
    assert!(!token.exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");
    assert!(!at.join("stderr").exists());
    yardd.drop_connection();
}

/// A check whose shell has ended is still being waited on: that wait starts
/// its base run, which runs through the check's link. Between the shell's
/// `exit` and the base run's dir, no entry names the version, so the GC would
/// take it. The check's `base-wait` file holds it on disk, so a runner that
/// restarts in that window, with no thread waiting yet, still counts it, and
/// its `watch_unfinished` waits on the check again.
#[test]
fn a_check_being_waited_on_keeps_its_version_between_its_exit_and_its_base_run() {
    let dir = temp_dir("tools-check-base-window");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let state = &config.state;
    let key = "t-1-check-1000-1";
    let check = state.join(key);
    fs::create_dir_all(&check).unwrap();
    fs::write(check.join("kind"), "check").unwrap();
    std::os::unix::fs::symlink(dir.join("tools/v1"), check.join("tools")).unwrap();
    fs::write(check.join("exit"), "1").unwrap();
    fs::write(check.join("lock"), "1").unwrap();
    fs::write(check.join(crate::ports::job_runner::live::BASE_WAIT), "").unwrap();
    let entry = |runner: &runner::Runner| {
        runner
            .jobs()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap()
    };
    // A runner started after the check's shell ended: nothing waits on the
    // check in memory, and it still counts, on its version.
    let restarted = runner::Runner::new(config.clone());
    assert!(restarted.lock_watching().is_empty());
    let waiting = entry(&restarted);
    assert_eq!(waiting.state, JobDirState::Running);
    assert_eq!(waiting.tools.as_deref(), Some("v1"));
    // The wait is over (the base run started and ended, or none was due):
    // the check has ended, and so does its claim on the version.
    fs::remove_file(check.join(crate::ports::job_runner::live::BASE_WAIT)).unwrap();
    assert_eq!(entry(&restarted).state, JobDirState::Ended);
    // A check from before the file, waited on in memory, still counts.
    restarted.lock_watching().insert(key.to_string());
    assert_eq!(entry(&restarted).state, JobDirState::Running);
}

/// A check launched before the `base-wait` file existed, whose shell ended
/// shortly before the runner started and whose base run has no dir yet, is
/// given the file at start, so it is waited on and keeps its version; one
/// whose exit is old, one that passed and one with a base run are not.
#[test]
fn a_runner_started_in_an_old_checks_base_window_keeps_its_version() {
    use crate::ports::job_runner::live::BASE_WAIT;
    let dir = temp_dir("tools-check-unmarked");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let state = &config.state;
    let make = |key: &str, exit: &str| {
        let check = state.join(key);
        fs::create_dir_all(&check).unwrap();
        fs::write(check.join("kind"), "check").unwrap();
        std::os::unix::fs::symlink(dir.join("tools/v1"), check.join("tools")).unwrap();
        fs::write(check.join("exit"), exit).unwrap();
        fs::write(check.join("lock"), "1").unwrap();
        check
    };
    let fresh = make("t-1-check-1000-1", "1");
    let passed = make("t-1-check-1000-2", "0");
    let based = make("t-1-check-1000-3", "1");
    fs::create_dir_all(state.join("t-1-check-1000-3-base")).unwrap();
    let old = make("t-1-check-1000-4", "1");
    let long_ago = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(old.join("exit"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    let runner = runner::Runner::new(config.clone());
    let state_of = |key: &str| {
        runner
            .jobs()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap()
            .state
    };
    assert_eq!(state_of("t-1-check-1000-1"), JobDirState::Ended);
    runner.adopt_unmarked_checks();
    assert!(fresh.join(BASE_WAIT).exists());
    assert_eq!(state_of("t-1-check-1000-1"), JobDirState::Running);
    for other in [&passed, &based, &old] {
        assert!(!other.join(BASE_WAIT).exists(), "{}", other.display());
    }
}

/// A host set to pin that has no `current` (removed after the worker
/// registered holding one) starts no new job: it waits for a deploy, and
/// the error says which host, as yardd's own check does. It starts no job
/// dir.
#[test]
fn a_new_pinned_job_on_a_host_with_no_current_waits_for_a_deploy() {
    let dir = temp_dir("tools-no-current");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    // `current` is removed; the version directory is still there.
    fs::remove_file(worker.config.tools.as_ref().unwrap().join("current")).unwrap();
    assert!(tools.has(&v1) && tools.current().is_none());

    let key = "t-1-check-1000-1";
    match launched(&mut yardd, 1, key, pinned_check(&lane, "a")) {
        Message::Error { error, .. } => {
            assert_eq!(error.kind, "no_tools", "{error:?}");
            assert!(
                matches!(
                    error.into_port("job_runner"),
                    PortError::NoTools { host } if host == "lane-host"
                ),
                "the wait names the host"
            );
        }
        other => panic!("started unpinned: {other:?}"),
    }
    assert!(!worker.config.state.join(key).exists(), "no job dir");
    yardd.drop_connection();
}

/// A harness the job's order names that `worker.toml`'s `[skills]` leaves out
/// reads its live skills dir: the job's record says so, as it does for one
/// listed with no variable.
#[test]
fn a_harness_left_out_of_the_skills_table_is_recorded_unpinned() {
    let dir = temp_dir("tools-skills-omitted");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1000-1";
    let job = config.state.join(key);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "build").unwrap();
    std::os::unix::fs::symlink(dir.join("tools/v1"), job.join("tools")).unwrap();
    let mut order = check_order(&dir);
    order.kind = JobKind::Build;
    order.harness = Some(crate::ports::job_runner::live::HarnessOrder {
        name: "omitted".to_string(),
        program: "p".to_string(),
        model: "m".to_string(),
        effort: None,
        idle_secs: 1,
        tool_idle_secs: 1,
        session_log: Default::default(),
        carries_env: true,
    });
    fs::write(
        job.join("order.json"),
        serde_json::to_string(&order).unwrap(),
    )
    .unwrap();
    config
        .skills
        .insert("listed".to_string(), "LISTED_DIR".to_string());
    let unpinned = |config: &WorkerConfig| {
        runner::Runner::new(config.clone())
            .job_tools(key)
            .unwrap()
            .unpinned
    };
    assert_eq!(unpinned(&config), ["omitted"]);
    // Listed with a variable: pinned.
    config
        .skills
        .insert("omitted".to_string(), "OMITTED_DIR".to_string());
    assert!(unpinned(&config).is_empty());
    // Listed with none: unpinned, once.
    config.skills.insert("omitted".to_string(), String::new());
    assert_eq!(unpinned(&config), ["omitted"]);
}

/// A launch picking a version holds the gate the GC takes exclusively from
/// its list of jobs to its removals, so a version found unused is not taken
/// by a job started meanwhile.
#[test]
fn a_launch_in_flight_holds_the_gate_the_gc_needs() {
    let dir = temp_dir("tools-gate");
    let shas = tools_repo(&dir, &[("one", "s")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    version_of(&deploy(&mut yardd, &shas[0], 1));
    // The ticket's lock is held, so the launch waits in the runner.
    let held = ticket_lock(&worker.config.state, "t-1").unwrap();
    held.lock().unwrap();
    yardd.send(&Message::Launch {
        id: 1,
        key: "t-1-check-1000-1".to_string(),
        order: Box::new(pinned_check(&lane, "a")),
        token: None,
    });
    wait_until("the launch to hold the gate", || {
        worker.tools_gate.try_write().is_err()
    });
    held.unlock().unwrap();
    yardd.until("the launch's reply", |line| match line {
        Message::Started { id: 1, .. } | Message::Error { id: 1, .. } => Some(()),
        _ => None,
    });
    assert!(worker.tools_gate.try_write().is_ok(), "the gate is let go");
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1"]);
    yardd.drop_connection();
}

/// The tools a job runs with are what its link names, which `yardd` asks
/// for when it found a job it never recorded them of.
#[test]
fn tools_of_names_the_version_a_job_runs_with() {
    let dir = temp_dir("tools-of");
    let shas = tools_repo(&dir, &[("one", "s")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (_worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    launched(&mut yardd, 1, "t-1-check-1000-1", pinned_check(&lane, "a"));
    let mut plain = pinned_check(&lane, "b");
    plain.pin_tools = false;
    launched(&mut yardd, 2, "t-1-check-1000-2", plain);
    let ask = |yardd: &mut FakeYardd, id: u64, key: &str| {
        let call = Message::ToolsOf {
            id,
            key: key.to_string(),
        };
        match yardd.call(call, id) {
            Message::Reply { ok, .. } => ok,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        ask(&mut yardd, 3, "t-1-check-1000-1"),
        serde_json::json!({"version": v1})
    );
    assert_eq!(
        ask(&mut yardd, 4, "t-1-check-1000-2"),
        serde_json::Value::Null
    );
    fs::write(lane.join("a.go"), "").unwrap();
    fs::write(lane.join("b.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1", "t-1-check-1000-2"]);
    yardd.drop_connection();
}

/// A launch tells the worker whether `yardd` has `[tools]`, and a job found
/// again has its tools version asked of the worker that holds it.
#[test]
fn a_launch_says_whether_yardd_has_tools_and_tools_of_asks_the_worker() {
    use crate::ports::job_runner::JobSpec;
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
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    let (pinned, orders) = mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch { id, key, order, .. } => {
                    pinned.send(order.pin_tools).unwrap();
                    Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                Message::ToolsOf { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::json!({"version": "0123456789ab-89abcdef", "unpinned": ["h"]}),
                },
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote-pin");
    let runner = RemoteJobRunner {
        workers: workers.clone(),
        host: "lane-host".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        head: None,
        builds: None,
        token: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: dir.to_path_buf(),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: crate::types::Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        not_harness: Vec::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    runner.start("t-1-check-1000-1", &spec).unwrap();
    assert!(
        !orders.recv().unwrap(),
        "no [tools]: the order pins nothing"
    );
    workers.set_pinning(true);
    runner.start("t-1-check-1000-2", &spec).unwrap();
    assert!(orders.recv().unwrap(), "[tools] set: the order pins");
    let tools = runner.tools(&JobHandle("t-1-check-1000-2".to_string()));
    assert_eq!(
        tools,
        Some(protocol::JobTools {
            version: "0123456789ab-89abcdef".to_string(),
            unpinned: vec!["h".to_string()],
        })
    );
}

/// A tools root that is a link, to a dir the runner's user can write, fails
/// a split worker's start too.
#[test]
fn a_tools_root_that_is_a_link_to_a_writable_dir_fails_a_split_workers_start() {
    let dir = temp_dir("tools-writable-link");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    let real = dir.join("real-tools");
    fs::create_dir_all(&real).unwrap();
    let link = dir.join("tools");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    config.tools = Some(link);
    let worker = Worker::new(config).unwrap();
    worker.pretend_split.store(true, Ordering::SeqCst);
    let worker = Arc::new(worker);
    match worker.run() {
        Err(WorkerError::ToolsWritable(path)) => {
            assert_eq!(path, fs::canonicalize(&real).unwrap());
        }
        other => panic!("{other:?}"),
    }
}

/// repos.md section 5: `worker.toml`'s `check_env` is appended after the
/// repo's, so a small host can lower a build's threads for itself.
#[test]
fn the_hosts_check_env_is_appended_to_the_repos() {
    let dir = temp_dir("host-check-env");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.check_env = vec!["CARGO_BUILD_JOBS".to_string(), "CI".to_string()];
    let runner = runner::Runner::new(config);
    let mut order = check_order(&dir);
    order.check.as_mut().unwrap().check_env = vec!["CI".to_string(), "RUST_LOG".to_string()];
    let order = runner.with_host_env(&order);
    assert_eq!(
        order.check.unwrap().check_env,
        ["CI", "RUST_LOG", "CARGO_BUILD_JOBS"]
    );
}

/// A receipt's command is what the worker runs: a host entry the repo's list
/// already holds is not appended, so repo `A=1 A=2` with host `A=1` is
/// `A=1 A=2`, not the list of repo `A=1 A=2 A=1`.
#[test]
fn the_receipt_command_holds_the_host_env_as_the_worker_appends_it() {
    use crate::ports::job_runner::remote::Connection;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _server = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client));
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: vec!["A=1".to_string()],
        test_threads: None,
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("receipt-command");
    let env = |entries: &[&str]| entries.iter().map(|e| e.to_string()).collect::<Vec<_>>();
    let command = |repo: &[&str], host: &[&str]| {
        let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
        config.check_env = env(host);
        let mut order = check_order(&dir);
        order.check.as_mut().unwrap().check_env = env(repo);
        let ran = runner::Runner::new(config).with_host_env(&order);
        let check = ran.check.unwrap();
        (check.check, check.check_env)
    };
    let remote = |repo: &[&str]| {
        let mut check = check_order(&dir).check.unwrap();
        check.check_env = env(repo);
        RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: workers.clone(),
            host: "lane-host".to_string(),
            policy: LiveJobRunner::new(
                worker_config(&dir, "127.0.0.1:1", RIGHT)
                    .live()
                    .with_check(&check),
            ),
            review: None,
            order_review: None,
            send_mid_run: true,
        }
        .check_command()
        .unwrap()
    };
    let (check, ran) = command(&["A=1", "A=2"], &["A=1"]);
    let first = remote(&["A=1", "A=2"]);
    assert_eq!(first[0], check);
    assert_eq!(first[1..], ran[..]);
    // The repo's own repeat is kept: it runs with the last value.
    assert_ne!(remote(&["A=1", "A=2", "A=1"]), first);
}

/// The worker reads its lanes disk and memory for each heartbeat.
#[test]
fn the_worker_reads_its_lanes_disk_and_memory() {
    let dir = temp_dir("gauges");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.worktrees = dir.to_path_buf();
    config.disks = Vec::new();
    let gauges = config.gauges();
    assert_eq!(gauges.disks.len(), 1);
    assert!(gauges.disks[0].lanes);
    assert_eq!(gauges.disks[0].min_free_gb, 20);
    assert!(gauges.memory.is_some());
}

/// The test config keeps no floor on its own worktrees, so a host with less
/// free disk than the product's lanes floor still starts every test's build.
#[test]
fn the_test_config_keeps_no_floor_on_its_lanes_disk() {
    let dir = temp_dir("test-floor");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let gauges = config.gauges();
    assert_eq!(gauges.disks.len(), 1);
    assert!(gauges.disks[0].lanes);
    assert_eq!(gauges.disks[0].min_free_gb, 0);
}

/// repos.md section 5: the first heartbeat, with the host's reading of its
/// disks and memory, goes as the connection opens, not a heartbeat interval
/// later, so yardd does not place a ticket on a host it has not read.
#[test]
fn the_first_heartbeat_with_its_reading_goes_as_the_worker_connects() {
    let dir = temp_dir("first-heartbeat");
    let (_worker, _listener, mut yardd, _thread) = connected_with(&dir, 600, |worker| {
        worker.heartbeat = Duration::from_secs(3600);
    });
    let gauges = yardd.until("a heartbeat", |line| match line {
        Message::Heartbeat { seq: 1, gauges, .. } => Some(gauges),
        _ => None,
    });
    assert!(gauges.is_some_and(|gauges| !gauges.disks.is_empty()));
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// `git rev-parse HEAD` in `dir`.
fn head_of(dir: &Path) -> String {
    let output = crate::testing::command("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// Identities 6: the review runner fetches the head a review order names
/// into a checkout of its own, each directory of it 0700, and checks it
/// out detached; the next order on the ticket moves it to the new head. A
/// lane host's runner takes no review order, and a commit that is not a
/// sha is refused before git runs.
#[test]
fn a_review_runner_fetches_the_head_into_a_private_checkout_of_its_own() {
    use crate::ports::job_runner::LaneToken;
    use crate::ports::job_runner::live::ReviewOrder;
    use crate::types::CommitSha;
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("review-checkout");
    let dir = &dir.0;
    let origin = dir.join("remote/o/r");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let commit = |message: &str| {
        git(
            &origin,
            &[
                "-c",
                "user.name=yard test",
                "-c",
                "user.email=yard-test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        head_of(&origin)
    };
    let first = commit("one");
    let mut config = worker_config(dir, "127.0.0.1:1", RIGHT);
    config.review = true;
    config.remote = Some(dir.join("remote").display().to_string());
    let runner = runner::Runner::new(config.clone());
    let order = |sha: &str| Order {
        kind: JobKind::Review,
        check: None,
        review: Some(ReviewOrder {
            repo: "o/r".to_string(),
            commit: CommitSha(sha.to_string()),
            base_branch: "main".to_string(),
            fetch_token: Some(LaneToken("yard-test-fetch-token".to_string())),
            nonce: None,
        }),
        ..check_order(Path::new(""))
    };
    let checkout = |sha: &str| {
        let order = order(sha);
        runner.review_checkout(&order, order.review.as_ref().unwrap())
    };

    let ordered = checkout(&first).unwrap();
    let at = config.worktrees.join("o/r/t-1");
    assert_eq!(ordered.worktree, at);
    assert_eq!(ordered.token, None);
    assert_eq!(head_of(&at), first);
    for private in [
        config.worktrees.clone(),
        at.join("../.."),
        at.join(".."),
        at.clone(),
    ] {
        let mode = fs::metadata(&private).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", private.display());
    }

    // A previous review's job leaves a hook and a setting in `.git`, and a
    // file beside it: the next checkout runs neither and keeps neither.
    let planted = dir.join("hook-ran");
    let hook = at.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", planted.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    git(&at, &["config", "core.hooksPath", ".git/hooks"]);
    fs::write(at.join("left-behind"), "x").unwrap();

    let second = commit("two");
    checkout(&second).unwrap();
    assert_eq!(head_of(&at), second);
    assert!(!planted.exists(), "the left-over hook ran");
    assert!(!hook.exists());
    assert!(!at.join("left-behind").exists());
    let config_text = fs::read_to_string(at.join(".git/config")).unwrap();
    assert!(!config_text.contains("hooksPath"), "{config_text}");

    let refused = checkout("--upload-pack=touch").unwrap_err().to_string();
    assert!(refused.contains("is not a commit"), "{refused}");
    let lane = runner::Runner::new(worker_config(dir, "127.0.0.1:1", RIGHT));
    let order = order(&second);
    let refused = lane
        .review_checkout(&order, order.review.as_ref().unwrap())
        .unwrap_err()
        .to_string();
    assert!(refused.contains("no review order"), "{refused}");
}

/// `docs/design/pipeline.md`, P4: a review job the review worker's runner
/// launches has in its environment the reviewer job's token `yardd` minted
/// for it, and never the review worker's own token.
#[test]
fn a_review_job_holds_its_reviewer_token_and_never_the_review_workers() {
    use crate::ports::job_runner::LaneToken;
    use crate::ports::job_runner::live::ReviewOrder;
    use crate::types::CommitSha;
    const WORKER: &str = "yard_worker_review_secret";
    const REVIEWER: &str = "yard_reviewer_for_this_job";
    let dir = temp_dir("review-env");
    let dir = &dir.0;
    let origin = dir.join("remote/o/r");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    git(
        &origin,
        &[
            "-c",
            "user.name=yard test",
            "-c",
            "user.email=yard-test@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "one",
        ],
    );
    let sha = head_of(&origin);
    let env = dir.join("job-env.txt");
    let claude = dir.join("bin/claude");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    fs::write(
        &claude,
        format!(
            "#!/bin/sh\nenv > {env:?}\nprintf '%s\\n' '{{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s-1\",\"result\":\"done\"}}'\n"
        ),
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&claude, mode).unwrap();
    let mut config = worker_config(dir, "127.0.0.1:1", WORKER);
    config.review = true;
    config.remote = Some(dir.join("remote").display().to_string());
    config.url = Some("http://127.0.0.1:1".to_string());
    grant_lease(&config, 3_600);
    let runner = Arc::new(runner::Runner::new(config.clone()));
    let order = Order {
        kind: JobKind::Review,
        check: None,
        model: Some("m".to_string()),
        prompt: Some("Review it.".to_string()),
        harness: Some(crate::ports::job_runner::live::HarnessOrder {
            name: "claude".to_string(),
            program: claude.display().to_string(),
            model: "m".to_string(),
            effort: None,
            idle_secs: 60,
            tool_idle_secs: 60,
            session_log: Default::default(),
            carries_env: true,
        }),
        review: Some(ReviewOrder {
            repo: "o/r".to_string(),
            commit: CommitSha(sha),
            base_branch: "main".to_string(),
            fetch_token: Some(LaneToken("yard-test-fetch-token".to_string())),
            nonce: None,
        }),
        ..check_order(Path::new(""))
    };
    let key = "t-1-review-1000-1";
    runner
        .launch_if(
            key,
            &order,
            Some(REVIEWER.to_string()),
            Instant::now(),
            || true,
        )
        .unwrap();
    // Another test's variable may hold bytes that are not UTF-8.
    let read_env = || String::from_utf8_lossy(&fs::read(&env).unwrap_or_default()).into_owned();
    wait_until("the review job to run", || read_env().contains("YARD_JOB="));
    let text = read_env();
    assert!(
        text.lines()
            .any(|line| line == format!("YARD_TOKEN={REVIEWER}")),
        "{text}"
    );
    assert!(
        text.lines().any(|line| line == format!("YARD_JOB={key}")),
        "{text}"
    );
    assert!(!text.contains(WORKER), "{text}");
}

/// Identities 6, section 1: a review worker with no network API asks yardd's
/// socket for its fetch token, with its own token; with neither it says so.
#[test]
fn a_review_worker_with_no_url_asks_the_socket_for_its_fetch_token() {
    use std::os::unix::net::UnixListener;
    let dir = temp_dir("fetch-socket");
    let mut config = worker_config(&dir.0, "127.0.0.1:1", RIGHT);
    config.review = true;
    let job = "t-1-review-1-1";
    let none = super::fetch_token_from(&config, "the-review-token", "o/r", job).unwrap_err();
    assert!(none.to_string().contains("neither"), "{none}");

    let socket = PathBuf::from(format!("/tmp/yr-fetch-{}.sock", std::process::id()));
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    config.socket = Some(socket);
    let asked = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let request: crate::service::server::Request = serde_json::from_str(&line).unwrap();
        let answer = crate::cli::Output {
            value: serde_json::Value::Null,
            text: "ghs_fetch\n".to_string(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        };
        let mut stream = stream;
        let response = crate::service::server::Response::Ok(answer);
        writeln!(stream, "{}", serde_json::to_string(&response).unwrap()).unwrap();
        request
    });
    let issued = super::fetch_token_from(&config, "the-review-token", "o/r", job).unwrap();
    assert_eq!(issued, "ghs_fetch");
    let request = asked.join().unwrap();
    let _ = fs::remove_file(config.socket.as_ref().unwrap());
    assert_eq!(request.token.as_deref(), Some("the-review-token"));
    assert!(matches!(
        request.command,
        crate::cli::Command::GhToken { repo, workflows: false, read_only: false, job: Some(named) }
            if repo == "o/r" && named == job
    ));
}

/// Identities 6: the router tells what a check runs from its lane runner, so
/// local-check receipts go on once trust is on.
#[test]
fn the_review_router_reads_the_check_command_from_its_lane_runner() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::ReviewRouter;
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router-check");
    let lanes = FakeJobRunner::new();
    lanes.use_check_command(Some(&["cargo test", "A=1"]));
    let config = yard_config(&dir.0, "127.0.0.1:1");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(None)),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: None,
            send_mid_run: true,
        },
        store: &store,
    };
    assert_eq!(
        router.check_command(),
        Some(vec!["cargo test".to_string(), "A=1".to_string()])
    );
}

/// Identities 6: the router says what its lane runner says of ending a job
/// through `yard job end`, so a build's no-result retry is not lost behind it.
#[test]
fn the_review_router_forwards_ends_through_tool_to_its_lane_runner() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::ReviewRouter;
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router-tool");
    let lanes = FakeJobRunner::new();
    let config = yard_config(&dir.0, "127.0.0.1:1");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(None)),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: None,
            send_mid_run: true,
        },
        store: &store,
    };
    assert!(!router.ends_through_tool(JobKind::Build));
    lanes.through_tool();
    assert!(router.ends_through_tool(JobKind::Build));
}

/// Identities 6, D-63-1: `trust-on` during a pass takes effect at its next
/// launch, on the pass's own runner. A review launched before it is found,
/// waited on and stopped where it runs; one launched after goes to the
/// review worker, and so does the job whose row carries a launch's nonce.
#[test]
fn a_trust_on_during_a_pass_sends_the_next_review_to_the_review_worker() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::ReviewRouter;
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router-flip");
    let lanes = FakeJobRunner::new();
    let mut config = yard_config(&dir.0, "127.0.0.1:1");
    config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let before = store.new_job(run, id, JobKind::Review).unwrap();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(None)),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: None,
            send_mid_run: true,
        },
        store: &store,
    };
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        head: Some(crate::types::CommitSha("0123456789abcdef".to_string())),
        builds: None,
        ticket: id,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Review,
        worktree: dir.0.join("lane"),
        brief: "Add the widget.".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        not_harness: Vec::new(),
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    router.start(&before.key, &spec).unwrap();
    assert_eq!(lanes.started().len(), 1);
    assert_eq!(router.recorded_by(JobKind::Review), None);

    // A launch whose slot the caller counted on the review worker, with trust
    // off: refused as another route, and nothing starts. One counted on the
    // ticket's host goes through.
    let counted = store.new_job(run, id, JobKind::Review).unwrap();
    let refused = router
        .start_routed(&counted.key, &spec, Some(true))
        .unwrap_err();
    assert!(
        matches!(&refused, PortError::RateLimited { message, .. }
            if message == crate::ports::job_runner::remote::REROUTED),
        "{refused}"
    );
    assert_eq!(lanes.started().len(), 1);
    assert!(!store.to_review_worker(&counted.key).unwrap());
    router
        .start_routed(&counted.key, &spec, Some(false))
        .unwrap();
    assert_eq!(lanes.started().len(), 2);

    store.trust_reviews("admin").unwrap();
    // With trust on, a launch counted on the ticket's host is refused too,
    // before the worker is called.
    let again = store.new_job(run, id, JobKind::Review).unwrap();
    let refused = router
        .start_routed(&again.key, &spec, Some(false))
        .unwrap_err();
    assert!(
        matches!(refused, PortError::RateLimited { .. }),
        "{refused}"
    );
    assert!(!store.to_review_worker(&again.key).unwrap());
    assert_eq!(lanes.started().len(), 2);
    assert_eq!(
        router.recorded_by(JobKind::Review).as_deref(),
        Some(REVIEW_WORKER)
    );
    // The review started before trust stays where it runs: the pass finds
    // it on the lane runner, and it is not the review worker's.
    assert!(router.find(&before.key).unwrap().is_some());
    // A review started now is the review worker's, which has not connected.
    let after = store.new_job(run, id, JobKind::Review).unwrap();
    let down = router.start(&after.key, &spec).unwrap_err();
    assert!(
        matches!(&down, PortError::HostDown { host } if host == REVIEW_WORKER),
        "{down}"
    );
    assert_eq!(lanes.started().len(), 2);
    // Its row carrying a launch's nonce, its key is the review worker's:
    // found there, not on the lane runner.
    let head = crate::types::CommitSha("0123456789abcdef".to_string());
    store.order_review(&after.key, &head).unwrap();
    let down = router.find(&after.key).unwrap_err();
    assert!(
        matches!(&down, PortError::HostDown { host } if host == REVIEW_WORKER),
        "{down}"
    );
}

/// Identities 6: once trust is on, a pass's review, behaviour and verify
/// jobs go to the review worker and are recorded as `worker:review`; every
/// other job goes to the ticket's host. With the review worker down, a
/// review start is a down host's, which the pass waits on. Connected, the
/// launch names the head to fetch and carries no lane token.
#[test]
fn once_trust_is_on_review_jobs_go_to_the_review_worker() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::{Connection, ReviewRouter};
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router");
    let lanes = FakeJobRunner::new();
    let mut config = yard_config(&dir.0, "127.0.0.1:1");
    config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let repo = store.ticket(ticket).unwrap().repo;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap();
    store.trust_reviews("admin").unwrap();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(Some("a-lane-token".to_string()))),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: Some(Arc::new(|_, _| Ok("n0".to_string()))),
            send_mid_run: true,
        },
        store: &store,
    };
    let spec = |kind: JobKind| JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        head: Some(crate::types::CommitSha("0123456789abcdef".to_string())),
        builds: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind,
        worktree: dir.0.join("lane"),
        brief: "Add the widget.".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        not_harness: Vec::new(),
        token: Some(crate::ports::job_runner::LaneToken(
            "a-lane-token".to_string(),
        )),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        assert_eq!(router.recorded_by(kind).as_deref(), Some(REVIEW_WORKER));
    }
    for kind in [JobKind::Build, JobKind::Fix, JobKind::Check] {
        assert_eq!(router.recorded_by(kind), None);
    }
    router
        .start("t-1-build-1000-1", &spec(JobKind::Build))
        .unwrap();
    assert_eq!(lanes.started().len(), 1);
    let down = router
        .start("t-1-review-1000-2", &spec(JobKind::Review))
        .unwrap_err();
    assert!(
        matches!(&down, PortError::HostDown { host } if host == REVIEW_WORKER),
        "{down}"
    );
    assert_eq!(lanes.started().len(), 1);
    // The launch of a real job row, with no review worker connected, never
    // went out: no nonce, and no token for it.
    let mut real = spec(JobKind::Review);
    real.ticket = ticket;
    let down = router.start(&job.key, &real).unwrap_err();
    assert!(matches!(&down, PortError::HostDown { .. }), "{down}");
    assert!(!store.job_to_review_worker(job.id).unwrap());
    assert!(store.review_grant(&repo, Some(&job.key)).unwrap().is_err());

    // The review worker connects: its launch is the order it runs.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(REVIEW_WORKER, client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let (sent, launched) = std::sync::mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch {
                    id,
                    key,
                    order,
                    token,
                } => {
                    sent.send((order, token)).unwrap();
                    Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                _ => continue,
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    assert!(router.review.workers.insert(connection));
    router
        .start("t-1-review-1000-3", &spec(JobKind::Review))
        .unwrap();
    let (order, token) = launched.recv().unwrap();
    assert_eq!(token, None);
    assert_eq!(order.token, None);
    assert_eq!(order.worktree, PathBuf::new());
    let review = order.review.unwrap();
    assert_eq!(review.repo, "example/widgets");
    assert_eq!(review.commit.0, "0123456789abcdef");
    assert_eq!(review.fetch_token, None);
    assert_eq!(review.nonce.as_deref(), Some("n0"));
    assert_eq!(lanes.started().len(), 1);
    // Sent now, the job is still not authorized: its send wrote nothing that
    // grants, and only the review worker's answer, read by yardd's handler
    // of its connection, writes a receipt.
    router.start(&job.key, &real).unwrap();
    launched.recv().unwrap();
    assert!(store.review_grant(&repo, Some(&job.key)).unwrap().is_err());
    assert_eq!(store.review_receipt(job.id).unwrap(), None);
}

/// A host whose `capacity` refuses a harness is offered no job on it:
/// the pick passes its entries over, and a start sends no launch.
#[test]
fn a_host_refusing_a_harness_is_offered_none_of_its_jobs() {
    use crate::config::Harness;
    use crate::ports::job_runner::live::Model;
    use crate::ports::job_runner::remote::Connection;
    use crate::ports::job_runner::{JobKind, JobSpec};
    use std::sync::mpsc;

    let dir = temp_dir("refuse-harness");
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
    let (launches, launched) = mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch { id, key, .. } => {
                    launches.send(key.clone()).unwrap();
                    Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: vec!["claude".to_string()],
        check_env: Vec::new(),
        test_threads: None,
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT).live();
    config.state = dir.join("yardd-jobs");
    config.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into();
    let model = Model {
        harness: None,
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
        quota_key: None,
    };
    config
        .models
        .insert((JobKind::Build, Tier::Normal), vec![model]);
    config.harness.table.insert(
        "claude".to_string(),
        Harness {
            program: "claude".to_string(),
            models: vec!["example/".to_string()],
            carries_env: true,
        },
    );
    let runner = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: TicketId(1),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Build,
        worktree: dir.join("worktrees/t-1"),
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert_eq!(pick.skipped[0].1, "this host refuses harness claude");
    let error = runner.start("t-1-build-1-1", &spec).unwrap_err();
    assert!(
        error.to_string().contains("refuses harness claude"),
        "{error}"
    );
    assert!(launched.recv_timeout(Duration::from_millis(200)).is_err());
    let _ = fs::remove_dir_all(&dir);
}

/// `refuse_harness` is read from worker.toml and reaches the runner.
#[test]
fn refuse_harness_reaches_the_runner() {
    let dir = temp_dir("refuse-config");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    assert!(config.live().harness.refuse.is_empty());
    config.refuse_harness = vec!["claude".to_string()];
    assert_eq!(config.live().harness.refuse, ["claude"]);
    let _ = fs::remove_dir_all(&dir);
}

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

/// A session log line as the supervisor writes it.
fn said(n: u64) -> String {
    format!(
        "{}\n",
        serde_json::json!({"kind": "said", "at": n, "text": format!("event {n}")})
    )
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

mod cpu;
mod fit_pick;
mod job_dirs;
mod park_bundle;
mod rotation;
mod serving;
mod start_notes;

/// The pid of a process that has ended, for a `lock` whose supervisor died.
fn dead_pid() -> u32 {
    let mut child = crate::testing::command("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

/// A check's job dir `key` under `state` with `lock` and no `exit`.
fn locked_check(state: &Path, key: &str, lock: &str) -> PathBuf {
    let at = state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "check").unwrap();
    fs::write(at.join("lock"), lock).unwrap();
    at
}

/// A `lock` that this test process holds, so it reads `running`.
fn held_lock() -> String {
    use crate::ports::job_runner::live::process_start;
    let me = std::process::id();
    format!("{me} {}", process_start(me).unwrap())
}

/// A start time no process has: a lock naming it names no live process,
/// whoever has its pid now.
const NO_START: &str = "Thu Jan  1 00:00:00 1970";

/// worker.md section 5: a job dir whose `lock` names a process that has
/// ended, with no `exit`, is `lost`; one whose holder lives is `running`, as
/// is one a stop took. An empty lock is `running` for its first minute and
/// `lost` after.
#[test]
fn a_job_dir_whose_lock_holder_died_is_listed_lost() {
    use crate::ports::job_runner::live::process_start;
    let dir = temp_dir("dir-state-lost");
    let state = dir.join("state");
    let me = std::process::id();
    let mine = format!("{me} {}", process_start(me).unwrap());
    let state_of = |key: &str, lock: &str| runner::dir_state(&locked_check(&state, key, lock));
    assert_eq!(
        state_of("t-1-check-1-1", &format!("{} {NO_START}", dead_pid())),
        JobDirState::Lost
    );
    assert_eq!(state_of("t-1-check-1-2", &mine), JobDirState::Running);
    // A live pid that something else took after the supervisor ended.
    assert_eq!(
        state_of("t-1-check-1-3", &format!("{me} {NO_START}")),
        JobDirState::Lost
    );
    // A host that gives no start time: the pid alone.
    assert_eq!(
        state_of("t-1-check-1-4", &me.to_string()),
        JobDirState::Running
    );
    assert_eq!(
        state_of("t-1-check-1-5", &dead_pid().to_string()),
        JobDirState::Lost
    );
    assert_eq!(state_of("t-1-check-1-6", STOPPED), JobDirState::Running);
    let empty = locked_check(&state, "t-1-check-1-7", "");
    // The lock's age is fixed and the clock is given, so no wall clock is read.
    let written = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    fs::File::options()
        .write(true)
        .open(empty.join("lock"))
        .unwrap()
        .set_modified(written)
        .unwrap();
    let at = |after: Duration| runner::dir_state_at(&empty, written + after);
    assert_eq!(at(Duration::ZERO), JobDirState::Running);
    assert_eq!(
        at(runner::EMPTY_LOCK_GRACE - Duration::from_secs(1)),
        JobDirState::Running
    );
    assert_eq!(
        at(runner::EMPTY_LOCK_GRACE + Duration::from_secs(1)),
        JobDirState::Lost
    );
    // An `exit` ends it, whatever the lock says.
    fs::write(state.join("t-1-check-1-1").join("exit"), "lost").unwrap();
    assert_eq!(
        runner::dir_state(&state.join("t-1-check-1-1")),
        JobDirState::Ended
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A job whose supervisor died with no `exit` is listed `lost` in
/// `register.jobs`, and a heartbeat's `running` counts only the one whose
/// supervisor holds its lock.
#[test]
fn a_job_whose_supervisor_died_is_registered_lost_and_not_counted_running() {
    use crate::ports::job_runner::live::process_start;
    let dir = temp_dir("register-lost");
    let (worker, listener, mut yardd, thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    // The runner serves the worker, so it has looked at the job dirs it
    // started with: these come after, and nothing in it waits on them.
    let state = worker.config.state.clone();
    let lost = "t-1-check-1000-1";
    locked_check(&state, lost, &format!("{} {NO_START}", dead_pid()));
    let held = "t-2-check-1000-1";
    let me = std::process::id();
    locked_check(
        &state,
        held,
        &format!("{me} {}", process_start(me).unwrap()),
    );
    let mut running = || {
        yardd.until("a heartbeat", |line| match line {
            Message::Heartbeat { running, .. } => Some(running),
            _ => None,
        })
    };
    let until = Instant::now() + Duration::from_secs(120);
    while running() != 1 {
        assert!(Instant::now() < until, "no heartbeat counted the held job");
    }
    for _ in 0..3 {
        assert_eq!(running(), 1, "the lost job is not counted running");
    }
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread(serving);
    let (_yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    let listed = |key: &str| jobs.iter().find(|job| job.key == key).map(|job| job.state);
    assert_eq!(listed(lost), Some(JobDirState::Lost));
    assert_eq!(listed(held), Some(JobDirState::Running));
    assert!(!state.join(lost).join("exit").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that starts with a job dir listed `lost` waits on it as on a
/// running one: the wait writes its `exit` as `lost`.
#[test]
fn a_runner_ends_a_lost_job_it_started_with_as_lost() {
    let dir = temp_dir("runner-start-lost");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-check-1000-1";
    let at = locked_check(&config.state, key, &format!("{} {NO_START}", dead_pid()));
    assert_eq!(runner::dir_state(&at), JobDirState::Lost);
    let _runner = runner_for(&config);
    let exit = at.join("exit");
    wait_until("the lost job's exit", || exit.exists());
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    let _ = fs::remove_dir_all(&dir);
}

/// A job dir whose empty `lock` is past its grace is listed `lost`, and the
/// runner's wait ends it as `lost` too: an empty lock names no session to stop.
#[test]
fn a_runner_ends_an_old_empty_lock_job_as_lost() {
    let dir = temp_dir("runner-empty-lock");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-check-1000-1";
    let at = locked_check(&config.state, key, "");
    let old = std::time::SystemTime::now() - runner::EMPTY_LOCK_GRACE - Duration::from_secs(600);
    fs::File::options()
        .write(true)
        .open(at.join("lock"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(runner::dir_state(&at), JobDirState::Lost);
    let _runner = runner_for(&config);
    let exit = at.join("exit");
    wait_until("the lost job's exit", || exit.exists());
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    let _ = fs::remove_dir_all(&dir);
}

/// A heartbeat that read the jobs while one ran, held until that job's
/// `finished` has gone, does not count it when it is sent after.
#[test]
fn a_heartbeat_read_before_a_finished_and_sent_after_it_does_not_count_the_job() {
    let dir = temp_dir("beat-across-finished");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    let (built, held) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    *worker.hold_beat.lock().unwrap() = Some((built, released));
    let key = "t-1-check-1000-1";
    // The job stays up until the test makes `release`, not for a time.
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check =
        "touch ran; while [ ! -e release ]; do sleep 0.05; done".to_string();
    let reply = launched(&mut yardd, 1, key, order);
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    held.recv_timeout(Duration::from_secs(30))
        .expect("a heartbeat to read the job running");
    wait_until("the job to run", || lane.join("ran").exists());
    let lock = fs::read_to_string(worker.config.state.join(key).join("lock")).unwrap();
    let pid: libc::pid_t = lock.split_whitespace().next().unwrap().parse().unwrap();
    // SAFETY: kill takes plain integers; the pid is the job's supervisor.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    yardd.until("the job to finish", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });
    release.send(()).unwrap();
    fs::write(lane.join("release"), "").unwrap();
    let running = yardd.until("the held heartbeat", |line| match line {
        Message::Heartbeat { running, .. } => Some(running),
        _ => None,
    });
    assert_eq!(
        running, 0,
        "a heartbeat sent after the finish counted the job"
    );
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A job whose supervisor is killed ends as it did: its `exit` is written
/// `lost`, and `finished` goes out once.
#[test]
fn a_job_whose_supervisor_is_killed_finishes_lost_once() {
    let dir = temp_dir("supervisor-killed");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    let key = "t-1-check-1000-1";
    let reply = launched(&mut yardd, 1, key, check_order(&lane));
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    wait_until("the job to run", || lane.join("ran").exists());
    let lock = fs::read_to_string(worker.config.state.join(key).join("lock")).unwrap();
    let pid: libc::pid_t = lock.split_whitespace().next().unwrap().parse().unwrap();
    // SAFETY: kill takes plain integers; the pid is the job's supervisor.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let ended = yardd.until("the job to finish", |line| match line {
        Message::Finished { key: got, ended } if got == key => Some(ended),
        _ => None,
    });
    assert_eq!(ended.exit.trim(), "lost");
    let exit = worker.config.state.join(key).join("exit");
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    let mut beats = 0;
    yardd.until("five heartbeats after the finish", |line| match line {
        Message::Finished { key: got, .. } if got == key => panic!("{key} finished twice"),
        Message::Heartbeat { running, .. } => {
            assert_eq!(running, 0);
            beats += 1;
            (beats >= 5).then_some(())
        }
        _ => None,
    });
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A bare `refused` sends the reader to yardd's log; a proven refusal's
/// reason is logged as yardd gave it.
#[test]
fn a_bare_refusal_says_the_reason_is_in_yardds_log() {
    assert_eq!(
        WorkerError::Refused("refused".to_string()).to_string(),
        "yardd refused the register; the reason is in yardd's log"
    );
    assert_eq!(
        WorkerError::Refused("worker version 1 is not yardd's 2".to_string()).to_string(),
        "yardd refused this worker: worker version 1 is not yardd's 2"
    );
}
