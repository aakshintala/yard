//! `yard worker`: serves `yardd`'s job calls for lanes on its host, through
//! the live job runner. It connects out to `yardd`, registers with its
//! host's token, and answers each call on its own thread. See
//! `docs/design/worker.md`.
//!
//! Calls about one ticket (`launch`, `cancel`, `git`) take that ticket's
//! lock, a file lock on `<state>/.locks/<ticket>`, so two of them never
//! interleave whichever connection carried them. A `launch` or `git` call
//! belongs to the connection that carried it: once that connection is no
//! longer the live one it does nothing when its turn at the lock comes.
//!
//! `remove_worktree` writes the tombstone `<state>/closed/<ticket>` before it
//! removes anything. After that every `git` call for the ticket but the
//! cleanup calls (the removals, `save_closed` and `delete_closed`) fails, as does a `launch`, so a late call from a dead pass
//! cannot bring the worktree or branch back.

pub mod protocol;

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;

use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::git::live::LiveGit;
use crate::ports::job_runner::live::{LiveConfig, LiveJobRunner, ORDER, Order, check_key};
use crate::ports::job_runner::supervise::{STOPPED, lease_past};
use crate::ports::job_runner::{JobHandle, JobKind, JobRunner};
use crate::types::TicketId;
use protocol::{
    CallError, Ended, FILES, Fetched, GitCall, JobDirState, JobEntry, JobFile, Message, VERSION,
};

/// How long `watch` gives a job dir's supervisor to take its lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// The most a `fetch` reply carries, whatever `max` it was asked for.
const FETCH_MAX: u64 = 4 << 20;

/// How often the worker sends a heartbeat.
pub const HEARTBEAT: Duration = Duration::from_secs(15);

/// How long the worker waits for a line from yardd before it drops the
/// connection and reconnects: three heartbeats with no ack.
pub const SILENCE: Duration = Duration::from_secs(45);

/// The first pause before a reconnect, doubled after each failed attempt up
/// to [`BACKOFF_MAX`].
pub const BACKOFF_MIN: Duration = Duration::from_secs(1);
pub const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// The pause after `last`, which a connection that registered resets.
pub fn backoff(last: Option<Duration>) -> Duration {
    last.map_or(BACKOFF_MIN, |last| (last * 2).min(BACKOFF_MAX))
}

/// Milliseconds since the epoch at `at`.
fn epoch_ms(at: SystemTime) -> u128 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis())
}

/// `worker.toml`. Every key but `lanes` and `builds` is required and an
/// unknown key is an error. A relative path is read against the file's
/// directory.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    /// `yardd`'s `[service] worker_listen` address, as `host:port`.
    pub yardd: String,
    /// This host's name in `yard.toml`'s `[hosts]`.
    pub host: String,
    /// The file holding this host's token.
    pub token_file: PathBuf,
    /// The `yard` binary, run as `yard supervise` to launch each job.
    pub yard: PathBuf,
    /// The `delegate` binary. A bare name is looked up on `PATH`.
    pub delegate: PathBuf,
    /// Where the worker keeps one dir per job.
    pub state: PathBuf,
    /// The root of the per-lane temp dirs the check runs with.
    pub check_tmp: PathBuf,
    /// The roots of this host's clones (`<clones>/owner/name`) and lane
    /// worktrees, where its `git` calls run.
    pub clones: PathBuf,
    pub worktrees: PathBuf,
    /// Optional: this host's own ceiling on lanes and on builds. Absent is
    /// no ceiling; `yardd` takes the lower of this and its own cap.
    #[serde(default)]
    pub lanes: Option<u32>,
    #[serde(default)]
    pub builds: Option<u32>,
    /// Optional: `yardd`'s network API, as `https://<host>` or `http://` to
    /// a loopback address. Set on a host other than `yardd`'s: each job and
    /// each git command runs with it as `YARD_URL`, the lane's token as
    /// `YARD_TOKEN`, and no yard config path.
    #[serde(default, deserialize_with = "api_url")]
    pub url: Option<String>,
}

fn api_url<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let url = String::deserialize(deserializer)?;
    crate::config::check_url(&url)
        .map_err(|message| D::Error::custom(format!("url: {message}")))?;
    Ok(Some(url))
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("worker config {path}: {message}")]
    Config { path: PathBuf, message: String },
    #[error("token file {path}: {source}")]
    Token {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("yardd {addr}: {source}")]
    Connect {
        addr: String,
        source: std::io::Error,
    },
    #[error("yardd refused this worker: {0}")]
    Refused(String),
    #[error("yardd: {0}")]
    Protocol(String),
    #[error("git: {0}")]
    Git(String),
    #[error("re-exec after yardd's restart: {0}")]
    Restart(std::io::Error),
}

impl WorkerConfig {
    pub fn load(path: &Path) -> Result<WorkerConfig, WorkerError> {
        let error = |message: String| WorkerError::Config {
            path: path.to_path_buf(),
            message,
        };
        let text = fs::read_to_string(path).map_err(|e| error(e.to_string()))?;
        let absolute = std::path::absolute(path).map_err(|e| error(e.to_string()))?;
        let base = absolute.parent().unwrap_or(Path::new("/"));
        WorkerConfig::parse(&text, base).map_err(|e| error(e.to_string()))
    }

    /// Parse config text, reading relative paths against `base`.
    pub fn parse(text: &str, base: &Path) -> Result<WorkerConfig, toml::de::Error> {
        let mut config: WorkerConfig = toml::from_str(text)?;
        for path in [
            &mut config.token_file,
            &mut config.yard,
            &mut config.state,
            &mut config.check_tmp,
            &mut config.clones,
            &mut config.worktrees,
        ] {
            *path = base.join(&*path);
        }
        if config.delegate.components().count() > 1 {
            config.delegate = base.join(&config.delegate);
        }
        Ok(config)
    }

    /// The live job runner's config with no repo's check settings: an order
    /// brings its own.
    fn live(&self) -> LiveConfig {
        LiveConfig {
            lease: Some(self.lease()),
            yard: self.yard.clone(),
            delegate: self.delegate.clone(),
            path: None,
            state: self.state.clone(),
            briefs: PathBuf::new(),
            models: Default::default(),
            check: "false".to_string(),
            check_tests: None,
            base_branch: "main".to_string(),
            clones: self.clones.clone(),
            worktrees: self.worktrees.clone(),
            check_tmp: self.check_tmp.clone(),
            check_env: Vec::new(),
            check_timeout: Duration::ZERO,
            job_timeout: None,
            credential_config: None,
            url: self.url.clone(),
            token: None,
        }
    }

    /// The host's lease: the time, in ms since the epoch, after which no
    /// job of this worker may run. Written on `registered` and on each
    /// `heartbeat_ack`; read by `launch` and by each `yard supervise`.
    pub fn lease(&self) -> PathBuf {
        self.state.join("lease")
    }
}

/// Whether the model job in `dir`, whose `delegate run` ended well, still
/// runs: its supervisor holds the `delegate` job until that ends, so the job
/// runs while the supervisor its `lock` names is alive.
fn holding(dir: &Path) -> bool {
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    let kind = read("kind");
    let model = !kind.trim().is_empty() && kind.trim() != JobKind::Check.to_string();
    model
        && read("exit").trim() == "0"
        && crate::ports::job_runner::live::alive(read("lock").trim())
}

/// The ticket a job key names: `t-<n>` from `t-<n>-<kind>-...`.
pub fn key_ticket(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("t-")?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    (digits > 0).then(|| &key[..2 + digits])
}

/// The job kind a store key names: `<kind>` from `t-<n>-<kind>-<ts>-<id>`.
pub fn key_kind(key: &str) -> Option<JobKind> {
    let ticket = key_ticket(key)?;
    let rest = key[ticket.len()..].strip_prefix('-')?;
    let (rest, id) = rest.rsplit_once('-')?;
    let (kind, at) = rest.rsplit_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if !digits(id) || !digits(at) {
        return None;
    }
    serde_json::from_value(serde_json::Value::String(kind.to_string())).ok()
}

/// The reload trigger of the process's worker, which `SIGHUP` raises. Each
/// [`Worker`] has its own, so workers sharing a process (tests) never take
/// each other's.
static HUP: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();

extern "C" fn on_hup(_: libc::c_int) {
    if let Some(hup) = HUP.get() {
        hup.store(true, Ordering::SeqCst);
    }
}

/// Whether `path` is a git clone: a work tree with a `.git`, or a bare repo.
fn is_clone(path: &Path) -> bool {
    path.join(".git").exists() || (path.join("HEAD").is_file() && path.join("objects").is_dir())
}

/// The `owner/name` of each clone under `clones`: each `<owner>/<name>` dir
/// that is a git clone.
pub fn repos(clones: &Path) -> Vec<String> {
    let dirs = |path: &Path| -> Vec<(String, PathBuf)> {
        let Ok(entries) = fs::read_dir(path) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| Some((entry.file_name().to_str()?.to_string(), entry.path())))
            .collect()
    };
    let mut repos: Vec<String> = dirs(clones)
        .into_iter()
        .flat_map(|(owner, path)| {
            dirs(&path)
                .into_iter()
                .filter(|(_, clone)| is_clone(clone))
                .map(move |(name, _)| format!("{owner}/{name}"))
        })
        .collect();
    repos.sort();
    repos
}

/// One worker process: its config, token and which connection is live.
pub struct Worker {
    config: WorkerConfig,
    /// The file the config came from, reread on `SIGHUP`; none in tests.
    path: Option<PathBuf>,
    /// The ceilings `capacity` sends: the config's, as last read.
    ceiling: Mutex<(Option<u32>, Option<u32>)>,
    /// Raised by `SIGHUP`: the worker rereads its config's ceilings and sends
    /// a fresh `capacity`, at once or as its next connection's first.
    hup: Arc<AtomicBool>,
    token: String,
    /// The number of the live connection; 0 while none is.
    live: AtomicU64,
    connections: AtomicU64,
    /// Calls that reached a ticket lock, and calls that have run under one and
    /// let it go. The gap between them is the calls queued on a lock.
    queued: AtomicU64,
    served: AtomicU64,
    /// The live connection's writer, by its number.
    writer: Mutex<Option<(u64, TcpStream)>>,
    /// The number of the last connection yardd registered.
    registered: AtomicU64,
    /// Keys a thread in this process is waiting on to send `finished`.
    watching: Mutex<HashSet<String>>,
    /// Calls being answered on their own threads.
    in_flight: AtomicU64,
    /// yardd sent `restart`: [`Worker::run`] returns once the connection's
    /// calls have all answered, and [`cli`] re-execs.
    restart: AtomicBool,
    /// How many times a restart's drain found a call still in flight and
    /// waited: what a test reads to know the drain is at its boundary.
    drain_waits: AtomicU64,
    /// Keys of `launch` calls whose threads have not yet started or refused
    /// their job: `register` lists them as `pending`.
    launching: Mutex<HashSet<String>>,
    /// The `lease_secs` of the latest `registered`.
    lease_secs: AtomicU64,
    /// When each heartbeat of the live connection was sent, by `seq`: its
    /// ack renews the lease from that time.
    beats: Mutex<std::collections::HashMap<u64, SystemTime>>,
    /// How often a heartbeat goes out, and how long a silent yardd is
    /// waited for; [`HEARTBEAT`] and [`SILENCE`] but in tests.
    pub heartbeat: Duration,
    pub silence: Duration,
}

impl Worker {
    pub fn new(config: WorkerConfig) -> Result<Worker, WorkerError> {
        let token =
            fs::read_to_string(&config.token_file).map_err(|source| WorkerError::Token {
                path: config.token_file.clone(),
                source,
            })?;
        Ok(Worker {
            token: token.trim().to_string(),
            path: None,
            ceiling: Mutex::new((config.lanes, config.builds)),
            hup: Arc::new(AtomicBool::new(false)),
            config,
            live: AtomicU64::new(0),
            connections: AtomicU64::new(0),
            queued: AtomicU64::new(0),
            served: AtomicU64::new(0),
            writer: Mutex::new(None),
            registered: AtomicU64::new(0),
            watching: Mutex::new(HashSet::new()),
            in_flight: AtomicU64::new(0),
            restart: AtomicBool::new(false),
            drain_waits: AtomicU64::new(0),
            launching: Mutex::new(HashSet::new()),
            lease_secs: AtomicU64::new(0),
            beats: Mutex::new(std::collections::HashMap::new()),
            heartbeat: HEARTBEAT,
            silence: SILENCE,
        })
    }

    /// Connect, register and serve until the connection drops or is refused.
    pub fn connect_once(self: &Arc<Worker>) -> Result<(), WorkerError> {
        let addr = self.config.yardd.clone();
        let stream = TcpStream::connect(&addr).map_err(|source| WorkerError::Connect {
            addr: addr.clone(),
            source,
        })?;
        self.serve(stream)
    }

    /// Serve until killed or told to restart: reconnect after each drop,
    /// pausing [`BACKOFF_MIN`] and doubling to [`BACKOFF_MAX`] while
    /// attempts fail; a connection that registered starts the pause again.
    /// `Ok` means yardd sent `restart` and every call has answered.
    pub fn run(self: &Arc<Worker>) -> Result<(), WorkerError> {
        let mut pause = None;
        loop {
            let before = self.connections.load(Ordering::SeqCst);
            let served = self.connect_once();
            if self.restarting() {
                return Ok(());
            }
            match served {
                Err(WorkerError::Refused(reason)) => return Err(WorkerError::Refused(reason)),
                Err(error) => eprintln!("yard worker: {error}"),
                Ok(()) => eprintln!("yard worker: yardd closed the connection"),
            }
            if self.registered.load(Ordering::SeqCst) > before {
                pause = None;
            }
            let next = backoff(pause);
            pause = Some(next);
            std::thread::sleep(next);
        }
    }

    /// Register on `stream` and answer its calls until it drops.
    pub fn serve(self: &Arc<Worker>, stream: TcpStream) -> Result<(), WorkerError> {
        let protocol = |e: std::io::Error| WorkerError::Protocol(e.to_string());
        let number = self.connections.fetch_add(1, Ordering::SeqCst) + 1;
        stream
            .set_read_timeout(Some(self.silence))
            .map_err(protocol)?;
        let mut writer = stream.try_clone().map_err(protocol)?;
        let sent = SystemTime::now();
        let register = Message::Register {
            host: self.config.host.clone(),
            token: self.token.clone(),
            version: VERSION.to_string(),
            clones: self.config.clones.clone(),
            worktrees: self.config.worktrees.clone(),
            jobs: self.jobs(),
        };
        writer
            .write_all(register.line().as_bytes())
            .map_err(protocol)?;
        let mut reader = BufReader::new(stream);
        let stop = match read(&mut reader).map_err(protocol)? {
            Some(Message::Registered { lease_secs, stop }) => {
                self.registered.store(number, Ordering::SeqCst);
                self.lease_secs.store(lease_secs, Ordering::SeqCst);
                // `registered` answers the `register` sent at `sent`.
                self.renew(sent);
                stop
            }
            Some(Message::Refused { reason }) => return Err(WorkerError::Refused(reason)),
            other => {
                return Err(WorkerError::Protocol(format!(
                    "expected registered: {other:?}"
                )));
            }
        };
        // Before any other call is served: stop each job yardd named, and
        // tombstone each that has not started, so it never does. One that
        // cannot be stopped ends the connection: the next `register` lists
        // it again, and no call is served meanwhile.
        for key in &stop {
            if let Err(error) = self.stop_named(key) {
                eprintln!("yard worker: stopping {key}, as yardd asked: {error}");
                return Err(WorkerError::Protocol(format!(
                    "could not stop {key}, as yardd asked: {error}"
                )));
            }
        }
        self.lock_beats().clear();
        *self.lock_writer() = Some((number, writer.try_clone().map_err(protocol)?));
        self.live.store(number, Ordering::SeqCst);
        // A `SIGHUP` while no connection was live is still owed its reread:
        // the first `capacity` of this connection must carry the new ceiling.
        if self.hup.swap(false, Ordering::SeqCst) {
            self.reload();
        }
        self.send_capacity();
        self.heartbeats(number);
        let reloads = self.reloads(number);
        self.watch_unfinished();
        // A read that times out, after `silence` with no line, ends it.
        while let Ok(Some(message)) = read(&mut reader) {
            let arrived = Instant::now();
            match message {
                Message::Restart => {
                    self.restart.store(true, Ordering::SeqCst);
                    break;
                }
                Message::HeartbeatAck { seq } => {
                    let beat = self.lock_beats().remove(&seq);
                    if let Some(sent) = beat {
                        self.renew(sent);
                    }
                    continue;
                }
                Message::Launch { ref key, .. } => {
                    self.lock_launching().insert(key.clone());
                }
                _ => {}
            }
            let worker = self.clone();
            self.in_flight.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                worker.clone().call(number, message, arrived);
                worker.in_flight.fetch_sub(1, Ordering::SeqCst);
            });
        }
        // A restart reads no more calls, and lets each one in flight write
        // its record and answer on this connection before the process goes.
        while self.restarting() && self.in_flight.load(Ordering::SeqCst) > 0 {
            self.drain_waits.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
        }
        // A reconnect is a new connection: nothing this one carried starts.
        let _ = self
            .live
            .compare_exchange(number, 0, Ordering::SeqCst, Ordering::SeqCst);
        let mut held = self.lock_writer();
        if held.as_ref().is_some_and(|(n, _)| *n == number) {
            *held = None;
        }
        drop(held);
        if let Ok(stream) = reader.get_ref().try_clone() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        // Once this returns, a `SIGHUP` is the next connection's to answer.
        let _ = reloads.join();
        Ok(())
    }

    /// Stop the job `key` that `registered.stop` names. A check's base run
    /// (`<check key>-base`) is stopped with its check, which owns it. A key
    /// that names no job kind was never launched by a worker: logged, and
    /// nothing to stop.
    fn stop_named(&self, key: &str) -> Result<(), PortError> {
        let owner = key.strip_suffix("-base").unwrap_or(key);
        match key_kind(owner) {
            Some(kind) => self.cancel(owner, kind).map(drop),
            None => {
                eprintln!("yard worker: {key} names no job kind: not stopping it");
                Ok(())
            }
        }
    }

    /// Whether yardd sent `restart`.
    pub fn restarting(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
    }

    fn lock_writer(&self) -> std::sync::MutexGuard<'_, Option<(u64, TcpStream)>> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_launching(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.launching
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_beats(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<u64, SystemTime>> {
        self.beats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Write the lease: `sent`, when yardd's answer was asked for, plus the
    /// `lease_secs` yardd gave. yardd counts its own view of the lease from
    /// its answer, which is no earlier, so the host's never ends later.
    fn renew(&self, sent: SystemTime) {
        let secs = self.lease_secs.load(Ordering::SeqCst);
        let until = epoch_ms(sent + Duration::from_secs(secs));
        let path = self.config.lease();
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let written = fs::create_dir_all(&self.config.state)
            .and_then(|()| fs::write(&temp, until.to_string()))
            .and_then(|()| fs::rename(&temp, &path));
        if let Err(error) = written {
            eprintln!("yard worker: writing {}: {error}", path.display());
        }
    }

    /// Send on the live connection; dropped when there is none.
    fn send(&self, message: &Message) {
        if let Some((_, writer)) = self.lock_writer().as_mut() {
            let _ = writer.write_all(message.line().as_bytes());
        }
    }

    /// Send this host's ceiling and the repos it has clones of.
    fn send_capacity(&self) {
        let (lanes, builds) = *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner);
        let repos = repos(&self.config.clones);
        self.send(&Message::Capacity {
            lanes,
            builds,
            repos,
        });
    }

    /// Reread the config's ceilings: on a `SIGHUP`, from the file it came
    /// from. Other keys take a restart. A config that no longer loads keeps
    /// the ceilings it had.
    fn reload(&self) {
        let Some(path) = &self.path else {
            return;
        };
        match WorkerConfig::load(path) {
            Ok(config) => {
                *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner) =
                    (config.lanes, config.builds);
            }
            Err(error) => eprintln!("yard worker: rereading the config: {error}"),
        }
    }

    /// While connection `number` is live, check each second for a `SIGHUP`
    /// and answer it with a fresh `capacity`.
    fn reloads(self: &Arc<Worker>, number: u64) -> std::thread::JoinHandle<()> {
        let worker = self.clone();
        std::thread::spawn(move || {
            while worker.live.load(Ordering::SeqCst) == number {
                std::thread::sleep(Duration::from_secs(1));
                if worker.hup.swap(false, Ordering::SeqCst) {
                    worker.reload();
                    worker.send_capacity();
                }
            }
        })
    }

    /// A heartbeat every [`HEARTBEAT`] while connection `number` is live,
    /// each with the time it went, for its ack to renew the lease from.
    fn heartbeats(self: &Arc<Worker>, number: u64) {
        let worker = self.clone();
        std::thread::spawn(move || {
            let mut seq = 0;
            loop {
                std::thread::sleep(worker.heartbeat);
                if worker.live.load(Ordering::SeqCst) != number {
                    return;
                }
                seq += 1;
                let running = worker
                    .jobs()
                    .iter()
                    .filter(|job| job.state == JobDirState::Running)
                    .count() as u32;
                worker.lock_beats().insert(seq, SystemTime::now());
                worker.send(&Message::Heartbeat { seq, running });
            }
        });
    }

    /// Every job dir under the state root and how it stands. A model job's
    /// `exit` says only how `delegate run` ended: while its supervisor still
    /// holds the `delegate` job that run started, the job runs.
    fn jobs(&self) -> Vec<JobEntry> {
        let Ok(dirs) = fs::read_dir(&self.config.state) else {
            return Vec::new();
        };
        let mut jobs: Vec<JobEntry> = dirs
            .flatten()
            .filter_map(|entry| {
                let key = entry.file_name().to_str()?.to_string();
                if key_ticket(&key).is_none() || !entry.path().is_dir() {
                    return None;
                }
                let dir = entry.path();
                let state = match (dir.join("exit").exists(), dir.join("lock").exists()) {
                    (true, true) if holding(&dir) => JobDirState::Running,
                    (true, _) => JobDirState::Ended,
                    (false, true) => JobDirState::Running,
                    (false, false) => JobDirState::Pending,
                };
                Some(JobEntry { key, state })
            })
            .collect();
        // A `launch` accepted earlier that has not yet started or refused.
        for key in self.lock_launching().iter() {
            if !jobs.iter().any(|job| job.key == *key) {
                jobs.push(JobEntry {
                    key: key.clone(),
                    state: JobDirState::Pending,
                });
            }
        }
        jobs.sort_by(|a, b| a.key.cmp(&b.key));
        jobs
    }

    /// A runner for the job under `key`, with the check settings its order
    /// recorded.
    fn runner(&self, key: &str) -> LiveJobRunner {
        let order = fs::read_to_string(self.config.state.join(key).join(ORDER)).ok();
        let order: Option<Order> = order.and_then(|text| serde_json::from_str(&text).ok());
        let config = self.config.live();
        LiveJobRunner::new(match order.and_then(|order| order.check) {
            Some(check) => config.with_check(&check),
            None => config,
        })
    }

    /// Hold `ticket`'s lock while `f` runs.
    fn locked<T>(&self, ticket: &str, f: impl FnOnce() -> T) -> Result<T, PortError> {
        let file = ticket_lock(&self.config.state, ticket)?;
        self.queued.fetch_add(1, Ordering::SeqCst);
        file.lock()
            .map_err(|e| failed(format!("locking {ticket}: {e}")))?;
        let out = f();
        let _ = file.unlock();
        self.served.fetch_add(1, Ordering::SeqCst);
        Ok(out)
    }

    fn call(self: Arc<Worker>, number: u64, message: Message, arrived: Instant) {
        let (id, answer) = match message {
            Message::Launch {
                id,
                key,
                order,
                token,
            } => {
                let launched = self.launch(number, &key, &order, token, arrived);
                self.lock_launching().remove(&key);
                (id, launched)
            }
            Message::Find { id, key } => (id, self.find(&key)),
            Message::Result { id, key } => (id, self.result(&key)),
            Message::Fetch {
                id,
                key,
                file,
                offset,
                max,
            } => (id, self.fetch(&key, &file, offset, max)),
            Message::Cancel { id, key, kind } => (id, self.cancel(&key, kind)),
            Message::Git {
                id,
                ticket,
                base_branch,
                call,
                token,
            } => (id, self.git(number, ticket, &base_branch, call, token)),
            Message::HeartbeatAck { .. } | Message::Capacity { .. } => return,
            other => {
                eprintln!("yard worker: unexpected message: {other:?}");
                return;
            }
        };
        let reply = match answer {
            Ok(Answer::Started(key, handle)) => Message::Started { id, key, handle },
            Ok(Answer::Value(ok)) => Message::Reply { id, ok },
            Err(error) => Message::Error {
                id,
                error: CallError::from_port(&error),
            },
        };
        // A reply goes back on the connection that carried the call.
        let mut held = self.lock_writer();
        if let Some((n, writer)) = held.as_mut()
            && *n == number
        {
            let _ = writer.write_all(reply.line().as_bytes());
        }
    }

    /// Start a job under the ticket's lock, unless by then connection
    /// `number` has dropped, the order's `start_within_secs` since it
    /// `arrived` have passed, the host's lease has ended, the ticket is closed
    /// or the key holds a tombstone. Once it runs, a thread waits on it and
    /// sends `finished`.
    fn launch(
        self: &Arc<Worker>,
        number: u64,
        key: &str,
        order: &Order,
        token: Option<String>,
        arrived: Instant,
    ) -> Result<Answer, PortError> {
        let ticket = order.ticket.to_string();
        if key_ticket(key) != Some(ticket.as_str()) {
            return Err(failed(format!("key {key} is not of {ticket}")));
        }
        if let Some(from) = &order.resume
            && key_ticket(from) != Some(ticket.as_str())
        {
            return Err(failed(format!(
                "launch {key}: cannot resume {from}, of another ticket"
            )));
        }
        let started = self.locked(&ticket, || {
            if self.live.load(Ordering::SeqCst) != number {
                return Err(failed(format!(
                    "launch {key}: the connection that sent it has dropped"
                )));
            }
            if let Some(within) = order.start_within_secs
                && arrived.elapsed() > Duration::from_secs(within)
            {
                return Err(failed(format!(
                    "launch {key}: the order was not started within its {within} s"
                )));
            }
            if lease_past(&self.config.lease()) {
                return Err(failed(format!(
                    "launch {key}: the host's lease with yardd has ended"
                )));
            }
            let lock = fs::read_to_string(self.config.state.join(key).join("lock"));
            if lock.is_ok_and(|lock| lock.trim() == STOPPED) {
                return Err(failed(format!("launch {key}: the key was cancelled")));
            }
            if self.closed(&ticket).exists() {
                return Err(failed(format!("launch {key}: {ticket} is closed")));
            }
            let config = LiveConfig {
                token,
                ..self.config.live()
            };
            let config = match &order.check {
                Some(check) => config.with_check(check),
                None => config,
            };
            LiveJobRunner::new(config).launch(key, order)
        })??;
        self.watch_in_thread(&started.0);
        Ok(Answer::Started(started.0.clone(), started.0))
    }

    /// Wait on every job that is running or pending and that no thread of
    /// this process waits on: one that started before this process did. A
    /// pending one may have a supervisor on its way, and `watch` waits for
    /// its lock.
    fn watch_unfinished(self: &Arc<Worker>) {
        for job in self.jobs() {
            let unfinished = matches!(job.state, JobDirState::Running | JobDirState::Pending);
            if unfinished && key_kind(&job.key).is_some() {
                self.watch_in_thread(&job.key);
            }
        }
    }

    /// Start a thread that waits on `key`, unless one already does.
    fn watch_in_thread(self: &Arc<Worker>, key: &str) {
        if !self.lock_watching().insert(key.to_string()) {
            return;
        }
        let worker = self.clone();
        let key = key.to_string();
        std::thread::spawn(move || {
            worker.watch(&key);
            worker.lock_watching().remove(&key);
        });
    }

    fn lock_watching(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.watching.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for the job under `key` to end and send `finished`. A job dir
    /// with no lock yet gets [`LOCK_WAIT`] for its supervisor to take it.
    fn watch(&self, key: &str) {
        let dir = self.config.state.join(key);
        let until = Instant::now() + LOCK_WAIT;
        while !dir.join("lock").exists() && !dir.join("exit").exists() {
            if Instant::now() >= until {
                eprintln!("yard worker: {key} has no supervisor to wait on");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let runner = self.runner(key);
        let handle = JobHandle(key.to_string());
        let ended = runner
            .wait(&handle)
            .and_then(|_| self.ended(key))
            .and_then(|ended| ended.ok_or_else(|| failed(format!("job {key} has not ended"))));
        // No `finished` for a failure: yardd asks with `result`, which fails
        // the same way and says why.
        match ended {
            Ok(ended) => {
                let key = key.to_string();
                self.send(&Message::Finished { key, ended });
            }
            Err(error) => eprintln!("yard worker: waiting on {key}: {error}"),
        }
    }

    /// How the job under `key` ended, or `None` while it runs.
    fn ended(&self, key: &str) -> Result<Option<Ended>, PortError> {
        let runner = self.runner(key);
        let handle = JobHandle(key.to_string());
        let Some(state) = runner.wait_for(&handle, Duration::ZERO)? else {
            return Ok(None);
        };
        let result = runner.result(&handle)?;
        let exit = fs::read_to_string(self.config.state.join(key).join("exit")).unwrap_or_default();
        let log = Path::new(&result.log)
            .file_name()
            .and_then(|name| name.to_str());
        let log = log
            .filter(|name| FILES.contains(name))
            .ok_or_else(|| failed(format!("job {key}: {} is not a job file", result.log)))?;
        let files = FILES
            .iter()
            .filter_map(|name| {
                let path = job_file(&self.config.state, key, name)?;
                let meta = fs::metadata(path).ok().filter(|meta| meta.is_file())?;
                Some(JobFile {
                    name: name.to_string(),
                    bytes: meta.len(),
                })
            })
            .collect();
        Ok(Some(Ended {
            state,
            exit: exit.trim().to_string(),
            log: log.to_string(),
            tokens: result.tokens,
            usage: result.usage,
            output: result.output,
            files,
        }))
    }

    /// Up to `max` bytes of the job file `file` from `offset`.
    fn fetch(&self, key: &str, file: &str, offset: u64, max: u64) -> Result<Answer, PortError> {
        check_key(key)?;
        let path = job_file(&self.config.state, key, file)
            .ok_or_else(|| failed(format!("fetch {key}: {file:?} is not a job file")))?;
        let io = |e: std::io::Error| failed(format!("fetch {}: {e}", path.display()));
        let mut opened = fs::File::open(&path).map_err(io)?;
        let len = opened.metadata().map_err(io)?.len();
        opened.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut data = Vec::new();
        opened
            .take(max.min(FETCH_MAX))
            .read_to_end(&mut data)
            .map_err(io)?;
        let fetched = Fetched {
            eof: offset + data.len() as u64 >= len,
            data: STANDARD.encode(&data),
        };
        serde_json::to_value(fetched)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    fn find(&self, key: &str) -> Result<Answer, PortError> {
        let found = self.runner(key).find(key)?;
        Ok(Answer::Value(
            found.map_or(serde_json::Value::Null, |h| h.0.into()),
        ))
    }

    fn result(&self, key: &str) -> Result<Answer, PortError> {
        let Some(ended) = self.ended(key)? else {
            return Ok(Answer::Value(serde_json::Value::Null));
        };
        serde_json::to_value(ended)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    /// Under the ticket's lock: stop the job, or tombstone a key that has
    /// none (and a check's base key), so a later `launch` starts nothing.
    fn cancel(&self, key: &str, kind: JobKind) -> Result<Answer, PortError> {
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        self.locked(ticket, || self.runner(key).tombstone(key, kind))??;
        Ok(Answer::Value(serde_json::Value::Null))
    }
}

impl Worker {
    /// The tombstone `remove_worktree` leaves for `ticket`.
    fn closed(&self, ticket: &str) -> PathBuf {
        self.config.state.join("closed").join(ticket)
    }

    /// Run one `Git` port call under the ticket's lock, unless connection
    /// `number` has dropped by then, or the ticket is closed and the call is
    /// not one of the cleanup calls ([`GitCall::cleanup`]).
    fn git(
        &self,
        number: u64,
        ticket: TicketId,
        base_branch: &str,
        call: GitCall,
        token: Option<String>,
    ) -> Result<Answer, PortError> {
        let git_failed = |message: String| PortError::Failed {
            port: "git",
            message,
        };
        let name = ticket.to_string();
        if let Some(worktree) = call.worktree()
            && worktree.branch != format!("yard/{name}")
        {
            return Err(git_failed(format!(
                "worktree {} is on {}, not {name}'s branch",
                worktree.path.display(),
                worktree.branch
            )));
        }
        let mut git = LiveGit::new(&self.config.clones, &self.config.worktrees);
        git.main = base_branch.to_string();
        git.yard = Some(self.config.yard.clone());
        // The lane's token, never this worker's own: a job can plant
        // programs in the worktree that git would run with it.
        git.url = self.config.url.clone();
        git.token = token;
        let value = self.locked(&name, || {
            if self.live.load(Ordering::SeqCst) != number {
                return Err(git_failed(format!(
                    "git for {name}: the connection that sent it has dropped"
                )));
            }
            let closed = self.closed(&name);
            if !call.cleanup() && closed.exists() {
                return Err(git_failed(format!("git for {name}: {name} is closed")));
            }
            if let GitCall::RemoveWorktree { .. } = call {
                write_tombstone(&closed).map_err(|e| git_failed(e.to_string()))?;
            }
            let json = |value: Result<serde_json::Value, serde_json::Error>| {
                value.map_err(|e| git_failed(e.to_string()))
            };
            match call {
                GitCall::Worktree { repo } => {
                    json(serde_json::to_value(git.worktree(&repo, ticket)?))
                }
                GitCall::WorktreeOn { repo, branch } => json(serde_json::to_value(
                    git.worktree_on(&repo, ticket, &branch)?,
                )),
                GitCall::Changed { worktree } => {
                    json(serde_json::to_value(git.changed(&worktree)?))
                }
                GitCall::Commit { worktree, message } => {
                    json(serde_json::to_value(git.commit(&worktree, &message)?))
                }
                GitCall::CurrentHead { worktree } => {
                    json(serde_json::to_value(git.current_head(&worktree)?))
                }
                GitCall::Push { worktree } => json(serde_json::to_value(git.push(&worktree)?)),
                GitCall::SaveWip { worktree } => {
                    json(serde_json::to_value(git.save_wip(&worktree)?))
                }
                GitCall::MergeMain { worktree } => {
                    json(serde_json::to_value(git.merge_main(&worktree)?))
                }
                GitCall::AbortMerge { worktree } => {
                    json(serde_json::to_value(git.abort_merge(&worktree)?))
                }
                GitCall::Reset { worktree, to } => {
                    json(serde_json::to_value(git.reset(&worktree, &to)?))
                }
                GitCall::Parents { worktree, commit } => {
                    json(serde_json::to_value(git.parents(&worktree, &commit)?))
                }
                GitCall::ConflictMarkers { worktree, paths } => json(serde_json::to_value(
                    git.conflict_markers(&worktree, &paths)?,
                )),
                GitCall::IsMainMerge {
                    worktree,
                    commit,
                    onto,
                } => json(serde_json::to_value(
                    git.is_main_merge(&worktree, &commit, &onto)?,
                )),
                GitCall::ReproducesMerge { worktree, commit } => json(serde_json::to_value(
                    git.reproduces_merge(&worktree, &commit)?,
                )),
                GitCall::MergeTree {
                    worktree,
                    ours,
                    theirs,
                } => json(serde_json::to_value(
                    git.merge_tree(&worktree, &ours, &theirs)?,
                )),
                GitCall::Resolution { worktree, commit } => {
                    json(serde_json::to_value(git.resolution(&worktree, &commit)?))
                }
                GitCall::ChangedPaths { worktree } => {
                    json(serde_json::to_value(git.changed_paths(&worktree)?))
                }
                GitCall::Workflows { worktree } => {
                    json(serde_json::to_value(git.workflows(&worktree)?))
                }
                GitCall::DiffStat { worktree } => {
                    json(serde_json::to_value(git.diff_stat(&worktree)?))
                }
                GitCall::OnMain { worktree, paths } => {
                    json(serde_json::to_value(git.on_main(&worktree, &paths)?))
                }
                GitCall::AheadOfMain { worktree } => {
                    json(serde_json::to_value(git.ahead_of_main(&worktree)?))
                }
                GitCall::IsAncestor {
                    worktree,
                    ancestor,
                    descendant,
                } => json(serde_json::to_value(git.is_ancestor(
                    &worktree,
                    &ancestor,
                    &descendant,
                )?)),
                GitCall::RemoveWorktree { repo } => {
                    json(serde_json::to_value(git.remove_worktree(&repo, ticket)?))
                }
                GitCall::DeleteBranch { repo, imported } => json(serde_json::to_value(
                    git.delete_branch(&repo, ticket, imported.as_deref())?,
                )),
                GitCall::State { repo } => json(serde_json::to_value(git.state(&repo, ticket)?)),
                GitCall::SaveClosed { repo } => {
                    json(serde_json::to_value(git.save_closed(&repo, ticket)?))
                }
                GitCall::DeleteClosed { repo } => {
                    json(serde_json::to_value(git.delete_closed(&repo, ticket)?))
                }
            }
        })??;
        Ok(Answer::Value(value))
    }
}

/// Create the empty file `path` and its missing directories, then sync the
/// file and every directory above it, so the file survives a crash whichever
/// of those directories were just made, here or by an earlier call such as
/// [`ticket_lock`]. Returns the directories synced, innermost first.
fn write_tombstone(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::File::create(path)?.sync_all()?;
    let mut synced = Vec::new();
    for dir in path.ancestors().skip(1) {
        if dir.as_os_str().is_empty() {
            break;
        }
        fs::File::open(dir)?.sync_all()?;
        synced.push(dir.to_path_buf());
    }
    Ok(synced)
}

enum Answer {
    Started(String, String),
    Value(serde_json::Value),
}

/// Where the job file `name`, one of [`FILES`], of the job under `key` is.
fn job_file(state: &Path, key: &str, name: &str) -> Option<PathBuf> {
    match name {
        "base/stdout" => Some(state.join(format!("{key}-base")).join("stdout")),
        name if FILES.contains(&name) => Some(state.join(key).join(name)),
        _ => None,
    }
}

/// The lock file of `ticket` under the worker's state root.
pub fn ticket_lock(state: &Path, ticket: &str) -> Result<fs::File, PortError> {
    let dir = state.join(".locks");
    fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
    let path = dir.join(ticket);
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "job_runner",
        message,
    }
}

/// Read one message; `None` at the end of the stream.
pub fn read(reader: &mut impl BufRead) -> std::io::Result<Option<Message>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[derive(Debug, clap::Parser)]
#[command(
    name = "yard worker",
    bin_name = "yard worker",
    about = "Serve yardd's job calls for lanes on this host"
)]
struct Args {
    /// The worker config file.
    #[arg(long, env = "YARD_WORKER_CONFIG")]
    config: PathBuf,
}

/// `yard worker [--config <file>]`: load the config and serve until killed.
/// `args` starts with `worker`.
pub fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), WorkerError> {
    let args = <Args as clap::Parser>::parse_from(args);
    let version = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map_err(|e| WorkerError::Git(format!("git --version: {e}")))?;
    git_new_enough(&String::from_utf8_lossy(&version.stdout)).map_err(WorkerError::Git)?;
    let mut worker = Worker::new(WorkerConfig::load(&args.config)?)?;
    worker.path = Some(args.config);
    let _ = HUP.set(worker.hup.clone());
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGHUP, on_hup as *const () as libc::sighandler_t) };
    Arc::new(worker).run()?;
    // yardd sent `restart`: the same binary with the same argv, which
    // carries nothing yardd sent. Jobs run in their own sessions and outlive
    // this process (worker.md, section 5).
    use std::os::unix::process::CommandExt;
    let mut argv = std::env::args_os();
    let program = argv.next().unwrap_or_default();
    Err(WorkerError::Restart(
        std::process::Command::new(program).args(argv).exec(),
    ))
}

/// The oldest git a worker runs on: `git merge-tree --write-tree` reads
/// `merge.*` config from 2.40 on, so its merge is the one `git merge` makes.
pub const GIT_MIN: (u32, u32) = (2, 40);

/// Whether `version`, the output of `git --version`, is [`GIT_MIN`] or later.
pub fn git_new_enough(version: &str) -> Result<(), String> {
    let number = version.split_whitespace().nth(2).unwrap_or_default();
    let mut parts = number.split('.').map(|part| part.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) if (major, minor) >= GIT_MIN => Ok(()),
        _ => Err(format!(
            "a worker needs git {}.{} or later; found {:?}",
            GIT_MIN.0,
            GIT_MIN.1,
            version.trim()
        )),
    }
}

#[cfg(test)]
pub(crate) mod tests;
