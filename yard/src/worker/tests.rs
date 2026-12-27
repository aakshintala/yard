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
    // The worker refuses a bare root below a directory others can write, and
    // many tests make their own `worker/` with create_dir_all, which a
    // group-writable umask (0002) leaves 0775. Every test here runs under
    // 022, whatever umask the run began with.
    static UMASK: std::sync::Once = std::sync::Once::new();
    // SAFETY: umask cannot fail.
    UMASK.call_once(|| unsafe {
        libc::umask(0o022);
    });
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
        // Never the test machine's own.
        helper: crate::update_helper::Helper {
            dir: dir.join("yard-update"),
            ..Default::default()
        },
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
        role: None,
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
    testing::team_alerts(&testing::full("yard.db"))
        .replacen(
            "builds = 1\n",
            &format!("builds = 1\nworker_token = {:?}\n", token),
            1,
        )
        .replacen(
            "backup_keep = 6\n",
            &format!("backup_keep = 6\nworker_listen = \"{listen}\"\n"),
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

/// A ticket of `example/widgets` as a test files it.
fn ticket_ask(title: &str) -> NewTicket {
    NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        tier: Tier::Normal,
        blocked_by: Vec::new(),
    }
}

fn new_ticket(store: &Store, title: &str) -> TicketId {
    store.new_ticket(&ticket_ask(title)).unwrap().id
}

/// The spec of a first job of `kind`, with nothing a test does not set.
fn job_spec(ticket: TicketId, kind: JobKind, worktree: PathBuf) -> JobSpec {
    JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: TicketKind::Task,
        kind,
        worktree,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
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
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

/// yardd's runner for lane-host's worker, with no lane token.
fn remote_runner(workers: Arc<Workers>, policy: LiveJobRunner) -> RemoteJobRunner {
    RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy,
        review: None,
        order_review: None,
        send_mid_run: true,
    }
}

/// A worker's `capacity` with nothing but what a test sets.
fn capacity(builds: Option<u32>, refuse_harness: Vec<String>, check_env: Vec<String>) -> Message {
    Message::Capacity {
        lanes: None,
        builds,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness,
        check_env,
        test_threads: None,
        os: None,
        split: false,
    }
}

/// yardd's lanes over `lane`'s workers, as `config` sets them.
fn live_lanes(lane: &Lane, config: &Config) -> crate::service::LiveLanes {
    crate::service::LiveLanes {
        config: config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    }
}

/// A check order that marks its lane with `ran` and then sleeps.
fn check_order(lane: &Path) -> Order {
    Order {
        outputs: None,
        edit: false,
        kind: JobKind::Check,
        ticket: Some(TicketId(1)),
        worktree: lane.to_path_buf(),
        findings: Vec::new(),
        prompt: None,
        model: None,
        check: Some(CheckOrder {
            builds: None,
            build_threads: None,
            split: None,
            check: "touch ran; sleep 30".to_string(),
            check_tests: None,
            base_branch: "main".to_string(),
            check_timeout_ms: 60_000,
            check_env: Vec::new(),
            base_timeout_ms: None,
            failed_test_pattern: None,
            passed_test_pattern: None,
            cache_max_gb: None,
            running_test_pattern: None,
            test_report: None,
            phase: None,
            failed_first: Vec::new(),
            compare_base: false,
        }),
        job_timeout_ms: None,
        resume: None,
        env: Vec::new(),
        thread_env: Vec::new(),
        start_within_secs: Some(60),
        harness: None,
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
        system: None,
        role_tools: None,
        auto_mode_settings: None,
        owner_messages: Vec::new(),
        token_limit: None,
        measure_build: false,
        resume_session: None,
        policy: None,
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
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    (config, addr)
}

/// Connect to `addr` and send a `register` for `lane-host`; return yardd's
/// first reply. The stream is returned so the caller decides when it closes.
fn register(dir: &Path, addr: &str) -> (TcpStream, Message) {
    let mut worker = register_raw_with(dir, addr, RIGHT);
    let reply = read(&mut worker.reader).unwrap().unwrap();
    (worker.stream, reply)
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
/// clone of it as `example/widgets`: copied from one made per process
/// ([`seed::from_template`]).
fn seed_repo(dir: &Path) {
    seed::from_template(dir, seed_repo_fresh);
}

/// [`seed_repo`] made with git in `dir`, as the template is.
fn seed_repo_fresh(dir: &Path) {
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
    // The worker's dir too, whatever the umask: bare_root checks every
    // directory above its root.
    for private in [root.parent().unwrap(), &root] {
        fs::set_permissions(private, fs::Permissions::from_mode(0o700)).unwrap();
    }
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
    /// The build slots' clock: it passes a start spacing at each job start.
    spacing: Arc<crate::ports::clock::fake::FakeClock>,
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
    code_host: crate::ports::github::fake::FakeCodeHost,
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
        Lane::open_split(name, check, None, harness, relayed, url)
    }

    /// [`Lane::open_at`] for a repo that may split its check into the
    /// `(check_build, check_test)` pair `split`.
    fn open_split(
        name: &str,
        check: &str,
        split: Option<(&str, &str)>,
        harness: &str,
        relayed: bool,
        url: Option<String>,
    ) -> Lane {
        Lane::open_tests(name, check, split, None, harness, relayed, url)
    }

    /// [`Lane::open_split`] for a repo whose `check_tests` is `tests`: its
    /// failed tests run again on the base.
    #[allow(clippy::too_many_arguments)]
    fn open_tests(
        name: &str,
        check: &str,
        split: Option<(&str, &str)>,
        tests: Option<&str>,
        harness: &str,
        relayed: bool,
        url: Option<String>,
    ) -> Lane {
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
        // The 30 seconds between build starts on a host that reads its CPU
        // pressure are on a fake clock that `EndsItself` moves on by one
        // spacing before it starts each job, so no test waits them out.
        let spacing = Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(0),
        ));
        shared.slots("lane-host").set_clock(spacing.clone());
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let mut config = yard_config(&dir, &addr);
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        config.harness.get_mut("claude").unwrap().program = claude.display().to_string();
        let repo = config.repos.get_mut("example/widgets").unwrap();
        repo.check = check.to_string();
        repo.check_tests = tests.map(str::to_string);
        if let Some((build, test)) = split {
            repo.check_build = Some(build.to_string());
            repo.check_test = Some(test.to_string());
        }
        let workers = shared.workers.clone();
        let listener = Listener {
            config: crate::config::Live::from(config.clone()),
            yard: yard_binary(),
            shared: shared.clone(),

            silence: crate::service::workers::SILENCE,

            register_timeout: crate::service::workers::REGISTER_TIMEOUT,
        };
        std::thread::spawn(move || listener.serve(tcp));
        let relay = relayed.then(|| Relay::new(&addr));
        let to = relay
            .as_ref()
            .map_or(addr.clone(), |relay| relay.addr.clone());
        let mut worker_config = worker_config(&dir, &to, RIGHT);
        worker_config.url = url;
        let mut worker = Worker::new(worker_config).unwrap();
        worker.backoff_min = Duration::from_millis(10);
        worker.backoff_max = Duration::from_millis(200);
        let worker = Arc::new(worker);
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

        let store = Store::open(&config.database, Arc::new(SystemClock))
            .unwrap()
            .with_routing(config.park_routing());
        let ticket = store.new_ticket(&ticket_ask("Add the widget")).unwrap().id;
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
            home: live.git,
        };
        let jobs = remote_runner(workers, live.jobs);
        Lane {
            spacing,
            worker,
            relay,
            dir,
            config,
            shared,
            store,
            jobs,
            git,
            code_host: crate::ports::github::fake::FakeCodeHost::new(),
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
            spacing: &self.spacing,
        };
        let ports = Ports {
            store: &self.store,
            code_host: &self.code_host,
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
    /// The build slots' clock, moved on a start spacing before each start.
    spacing: &'a crate::ports::clock::fake::FakeClock,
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
        self.spacing.advance(crate::gauges::START_SPACING);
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
        build: protocol::BUILD.to_string(),
        clones: config.clones,
        worktrees: config.worktrees,
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    });
    worker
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

fn now_ms() -> i64 {
    crate::ports::job_runner::remote::now_ms()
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

/// A session log line as the supervisor writes it.
fn said(n: u64) -> String {
    format!(
        "{}\n",
        serde_json::json!({"kind": "said", "at": n, "text": format!("event {n}")})
    )
}

mod confined;
mod connect;
mod cpu;
mod deploys;
mod drops;
mod edit_jobs;
mod events;
mod fit_pick;
mod git_calls;
mod heartbeat_guards;
mod host_alerts;
mod host_env;
mod job_dirs;
mod lane_runs;
mod leases;
mod lost_jobs;
mod outputs;
mod park_bundle;
mod pinned_tools;
mod refused_host;
mod restarts;
mod results;
mod review;
mod role;
mod role_jobs;
mod rotation;
mod seed;
mod serving;
mod start_notes;
mod test_hand_off;
mod tool_versions;
mod update_helper;

/// The pid of a process that has ended, for a `lock` whose supervisor died.
fn dead_pid() -> u32 {
    let mut child = crate::testing::command("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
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
