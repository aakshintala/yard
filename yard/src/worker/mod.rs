//! `yard worker`: serves `yardd`'s job calls for lanes on its host, through
//! its runner (`yard runner`, [`runner`]). It connects out to `yardd`,
//! registers with its host's token, and forwards each call to the runner on
//! its own thread. It starts no job, check or git command itself and opens
//! no file of a worktree or a job dir, so on the box the runner and every job
//! run as another user, who cannot read the worker's token (worker.md
//! section 7). See `docs/design/worker.md`.
//!
//! The worker opens one connection to the runner per connection to yardd and
//! closes it when that one drops, so a `launch` or `git` call does nothing
//! once the connection that carried it is gone. The runner takes the
//! ticket's lock and checks the fences of section 5; the worker keeps the
//! lease, which the runner and each job read and cannot write.

pub mod protocol;
pub mod rotate;
pub mod runner;
pub mod tools;

/// In a launch's error: the job's tools version is gone and was not
/// installed again, so the job fails rather than run other tools.
pub const TOOLS_GONE_AGAIN: &str = "could not be installed again";

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::ports::PortError;
use crate::ports::git::live::LiveGit;
use crate::ports::git::{closed_ref, wip_ref};
use crate::ports::job_runner::live::{Harnesses, LiveConfig};
use crate::ports::job_runner::{self, JobKind};
use crate::types::TicketId;
use protocol::{
    CallError, Ended, FILES, GitCall, JobDirState, JobEntry, Message, TreeEntry, VERSION,
};
use tools::Tools;

/// Where the runner listens when the config names no `runner`.
pub const RUNNER_SOCKET: &str = "/run/yard-runner/runner.sock";

/// How often the worker sends a heartbeat.
pub const HEARTBEAT: Duration = Duration::from_secs(15);

/// How long the worker waits for a line from yardd before it drops the
/// connection and reconnects: three heartbeats with no ack.
pub const SILENCE: Duration = Duration::from_secs(45);

/// How often the worker reads its jobs' session logs for new events.
pub const LOG_EVERY: Duration = Duration::from_secs(2);

/// About how many bytes of events one `log.append` carries.
pub const LOG_BATCH: u64 = 1 << 20;

/// How long a `log.append` waits for its `log.next` before it is sent
/// again: a reply lost on a connection that dropped.
pub const LOG_ANSWER: Duration = Duration::from_secs(30);

/// Where the worker stands with one job's session log.
#[derive(Debug, Default)]
struct LogCursor {
    /// The number `yardd` named for the next event; none until it has.
    next: Option<u64>,
    /// When the batch waiting on its `log.next` went.
    asked: Option<Instant>,
    /// The job has ended and `yardd` has every event of it.
    done: bool,
}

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

/// `worker.toml`. The keys `url`, `lanes`, `builds`, `only_marked`,
/// `runner`, `lease`, `tools`, `bare`, `disks`, `min_avail_mem_pct`, `clear_below_gb`,
/// `max_mem_pressure`, `max_cpu_pressure`, `build_threads`, `check_env`, `test_threads`, `refuse_harness`, `review`, `socket`,
/// `remote` and `[skills]` are optional, each with the default its field
/// names; every other key is required and an unknown key is an error. A
/// relative path is read against the file's directory.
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
    /// Where the worker keeps one dir per job.
    pub state: PathBuf,
    /// The root of the per-lane temp dirs the check runs with.
    pub check_tmp: PathBuf,
    /// The roots of this host's clones (`<clones>/owner/name`) and lane
    /// worktrees, where its `git` calls run.
    pub clones: PathBuf,
    pub worktrees: PathBuf,
    /// The `PATH` every job and check on this host runs with, and a bare
    /// harness program is looked up on. Required and not empty: nothing of
    /// the worker's or the runner's own `PATH` reaches a job (settings.md,
    /// "What a check runs with").
    #[serde(default)]
    pub path: String,
    /// Optional: this host's own ceiling on lanes and on builds. Absent is
    /// no ceiling; `yardd` takes the lower of this and its own cap.
    #[serde(default)]
    pub lanes: Option<u32>,
    #[serde(default)]
    pub builds: Option<u32>,
    /// Optional: this host's own ceiling on model jobs at once (worker.md
    /// section 6a). Absent, `yardd` takes `lanes` as the ceiling; on the
    /// review worker, absent is no job cap.
    #[serde(default)]
    pub jobs: Option<u32>,
    /// Optional: this host takes only tickets marked `host:<host>` whose
    /// text came from inside the team (identities.md section 3). Default
    /// false.
    #[serde(default)]
    pub only_marked: bool,
    /// Optional: the runner's socket, [`RUNNER_SOCKET`] when absent.
    #[serde(default = "runner_socket")]
    pub runner: PathBuf,
    /// Optional: the lease file the worker writes and the runner and each
    /// job read; `<state>/lease` when absent. Where the runner runs as
    /// another user, put it in a directory only the worker's user can write,
    /// so a lane cannot extend its own lease.
    #[serde(default)]
    pub lease: Option<PathBuf>,
    /// Optional: where this host keeps its tools' versions, one dir each,
    /// written by the worker (`docs/design/worker.md`, section 9). Absent,
    /// or with no `[tools]` in yard.toml, each job starts unpinned.
    #[serde(default)]
    pub tools: Option<PathBuf>,
    /// Optional: by harness, the environment variable that harness reads
    /// its skills dir from. Each job's is set to `<its tools>/skills`. An
    /// empty name says the harness has none: its jobs' skills are unpinned.
    #[serde(default)]
    pub skills: std::collections::BTreeMap<String, String>,
    /// Optional: harness names this host runs no job on
    /// (`docs/design/harness.md`, section 1). Default none.
    #[serde(default)]
    pub refuse_harness: Vec<String>,
    /// Optional: the disks a build writes to besides the lanes disk, each
    /// with its floor (`docs/design/repos.md`, section 5). The lanes disk,
    /// `worktrees`, is guarded at 20 GB unless an entry names it.
    #[serde(default)]
    pub disks: Vec<crate::gauges::DiskFloor>,
    /// Optional: the floor on available memory, in percent. Default 10.
    #[serde(default = "crate::gauges::default_min_avail_mem_pct")]
    pub min_avail_mem_pct: u32,
    /// Optional: the ceiling on memory pressure, Linux only. Default none.
    #[serde(default)]
    pub max_mem_pressure: Option<u32>,
    /// Optional: the ceiling on the 10-second CPU pressure, Linux only
    /// (repos.md, Amendment 2026-12-12). Reread on `SIGHUP`. Default none.
    #[serde(default)]
    pub max_cpu_pressure: Option<u32>,
    /// Optional: the `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` each check
    /// on this host gets unless its `check_env` names them; none divides
    /// the cores by the `builds` cap (repos.md section 5). Reread on
    /// `SIGHUP`. Default none.
    #[serde(default)]
    pub build_threads: Option<u32>,
    /// Optional: free space on the lanes disk, in GB, under which `yardd`
    /// clears idle worktrees' build output before a launch (repos.md
    /// section 5). Default 30.
    #[serde(default = "crate::gauges::default_clear_below_gb")]
    pub clear_below_gb: u64,
    /// Optional: environment entries a check on this host gets, appended
    /// after the ones the repo's order brings: a name the check inherits, or
    /// `NAME=value`, which sets it and so overrides the repo's.
    #[serde(default)]
    pub check_env: Vec<String>,
    /// Optional: the `RUST_TEST_THREADS` each model job this worker
    /// launches gets, over any the order or the worker's own environment
    /// gives (worker.md section 6c). A check gets none. 0 sets nothing.
    /// Default 4.
    #[serde(default = "crate::config::default_test_threads")]
    pub test_threads: u32,
    /// Optional: `yardd`'s network API, as `https://<host>` or `http://` to
    /// a loopback address. Set on a host other than `yardd`'s: each job and
    /// each git command runs with it as `YARD_URL`, the lane's token as
    /// `YARD_TOKEN`, and no yard config path.
    #[serde(default, deserialize_with = "api_url")]
    pub url: Option<String>,
    /// Optional: `true` for the review worker (identities.md ticket 6). It
    /// registers with `scope.review` under a `worker:review` token, asks
    /// `url`, or else `socket`, for each review's fetch token, and its runner fetches each
    /// review's head into a checkout under `worktrees`.
    #[serde(default)]
    pub review: bool,
    /// Optional, review worker only: `yardd`'s socket, which the worker asks
    /// for each fetch token when `url` is unset. The worker's user is in the
    /// socket's group; its runner's is not.
    #[serde(default)]
    pub socket: Option<PathBuf>,
    /// Optional: where a review runner fetches a repo from, as
    /// `<remote>/<owner>/<name>`. Default `https://github.com`.
    #[serde(default)]
    pub remote: Option<String>,
    /// Optional: the directory of the worker's own bare repositories, one
    /// per repo, which every push and remote delete goes from; `bare` in the
    /// lease's directory (`<state>/bare` when `lease` is unset) when absent.
    /// The worker makes it at start, mode 0700, and refuses to start when it
    /// is another user's or open to others (identities.md, ticket 16).
    #[serde(default)]
    pub bare: Option<PathBuf>,
}

fn api_url<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let url = String::deserialize(deserializer)?;
    crate::config::check_url(&url)
        .map_err(|message| D::Error::custom(format!("url: {message}")))?;
    Ok(Some(url))
}

fn runner_socket() -> PathBuf {
    PathBuf::from(RUNNER_SOCKET)
}

/// How the worker logs a refusal. Before its token is proven yardd says
/// only `refused` and logs why (contracts.md, the worker listener).
fn refused_text(reason: &str) -> String {
    match reason {
        crate::service::workers::REFUSED => {
            "yardd refused the register; the reason is in yardd's log".to_string()
        }
        reason => format!("yardd refused this worker: {reason}"),
    }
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
    #[error("{}", refused_text(.0))]
    Refused(String),
    #[error("yardd: {0}")]
    Protocol(String),
    #[error("git: {0}")]
    Git(String),
    #[error("re-exec after yardd's restart: {0}")]
    Restart(std::io::Error),
    #[error("the runner's socket {path}: {source}")]
    Runner {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("refusing to run unconfined: {0}")]
    Unconfined(String),
    #[error(
        "the runner's user can write {0}, under the tools dir: a job could change the tools \
         every job runs (worker.md section 9)"
    )]
    ToolsWritable(PathBuf),
    #[error(
        "cannot tell whether the runner's user can write the tools dir {0}: {1} (worker.md \
         section 9)"
    )]
    ToolsUnchecked(PathBuf, String),
    #[error("the worker's bare repositories {path}: {message}")]
    Bare { path: PathBuf, message: String },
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
        if config.path.is_empty() {
            return Err(serde::de::Error::custom(crate::config::no_jobs_path(
                "path",
            )));
        }
        for path in [
            &mut config.token_file,
            &mut config.yard,
            &mut config.state,
            &mut config.check_tmp,
            &mut config.clones,
            &mut config.worktrees,
            &mut config.runner,
        ] {
            *path = base.join(&*path);
        }
        if let Some(lease) = &mut config.lease {
            *lease = base.join(&*lease);
        }
        if let Some(tools) = &mut config.tools {
            *tools = base.join(&*tools);
        }
        if let Some(bare) = &mut config.bare {
            *bare = base.join(&*bare);
        }
        if let Some(socket) = &mut config.socket {
            *socket = base.join(&*socket);
        }
        for disk in &mut config.disks {
            disk.path = base.join(&disk.path);
        }
        Ok(config)
    }

    /// What this host reads of its disks and memory now.
    pub fn gauges(&self) -> crate::gauges::Gauges {
        crate::gauges::Guards {
            disks: self.disks.clone(),
            min_avail_mem_pct: self.min_avail_mem_pct,
            max_mem_pressure: self.max_mem_pressure,
            max_cpu_pressure: self.max_cpu_pressure,
            clear_below_gb: self.clear_below_gb,
        }
        .read(&self.worktrees)
    }

    /// Where each builtin job's supervisor listens for a `send`, one socket
    /// a job: in a directory beside the runner's socket, which the worker
    /// reaches, and not in `state`, which on a host with a confined runner only the runner's
    /// user enters.
    pub(crate) fn send_dir(&self) -> PathBuf {
        self.runner.with_extension("send")
    }

    /// The live job runner's config with no repo's check settings: an order
    /// brings its own.
    pub(crate) fn live(&self) -> LiveConfig {
        LiveConfig {
            builds: None,
            lease: Some(self.lease()),
            yard: self.yard.clone(),
            path: self.path.clone().into(),
            state: self.state.clone(),
            briefs: PathBuf::new().into(),
            models: Default::default(),
            check: "false".to_string(),
            check_tests: None,
            format: None,
            base_branch: "main".to_string(),
            clones: self.clones.clone(),
            worktrees: self.worktrees.clone(),
            check_tmp: self.check_tmp.clone(),
            check_env: Vec::new(),
            check_timeout: Duration::ZERO,
            base_timeout: Duration::ZERO,
            failed_test_pattern: None,
            running_test_pattern: None,
            job_timeout: None,
            session_keep_days: crate::config::DEFAULT_SESSION_KEEP_DAYS,
            harness: Harnesses {
                refuse: self.refuse_harness.clone(),
                ..Harnesses::default()
            },
            credential_config: LiveGit::credential_config_from_env(),
            url: self.url.clone(),
            token: None,
            api_url: None,
            own_uid_sends: false,
            send_dir: Some(self.send_dir()),
            cache_max_gb: None,
            test_threads: self.test_threads,
        }
    }

    /// The host's own git, as a `git` call runs it: its credential helper
    /// and `yardd`'s address, and `token` as the `YARD_TOKEN` of each git
    /// process it starts, which is how a fetch authenticates on a host whose
    /// clones keep no credential. The token lives in that process's
    /// environment alone.
    pub(crate) fn host_git(&self, token: Option<&str>) -> crate::ports::git::live::LiveGit {
        let mut git = crate::ports::git::live::LiveGit::new(&self.clones, &self.worktrees);
        git.credential_config = LiveGit::credential_config_from_env();
        git.yard = Some(self.yard.clone());
        git.url = self.url.clone();
        git.token = token.map(str::to_string);
        git
    }

    /// The host's lease: the time, in ms since the epoch, after which no
    /// job of this worker may run. Written on `registered` and on each
    /// `heartbeat_ack`; read by `launch` and by each `yard supervise`.
    pub fn lease(&self) -> PathBuf {
        self.lease
            .clone()
            .unwrap_or_else(|| self.state.join("lease"))
    }

    /// The root of the worker's bare repositories: `bare`, else `bare` in
    /// the directory of the lease, which is `state` when `lease` is unset.
    /// The lease's directory is one the worker writes, so an existing
    /// `worker.toml` whose `state` is the runner's, and that sets `lease` as
    /// INSTALL.md says, starts unchanged.
    pub fn bare(&self) -> PathBuf {
        self.bare.clone().unwrap_or_else(|| {
            let lease = self.lease();
            lease
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(&self.state)
                .join("bare")
        })
    }
}

/// Make the root of the worker's bare repositories at `path`, mode 0700,
/// when it is not there; refuse one that is another user's or that any other
/// user may enter, and one under a directory that another user could write
/// to: a lane that could write there could plant what the worker's push runs
/// with its token, or rename the directory and put its own in its place.
pub fn bare_root(path: &Path) -> Result<(), WorkerError> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let error = |message: String| WorkerError::Bare {
        path: path.to_path_buf(),
        message: format!(
            "{message}; set `bare` in worker.toml to a directory only the worker's user can write"
        ),
    };
    // SAFETY: geteuid cannot fail.
    let own = unsafe { libc::geteuid() };
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| error(e.to_string()))?;
            }
            fs::DirBuilder::new()
                .mode(0o700)
                .create(path)
                .map_err(|e| error(e.to_string()))?;
            // The umask may have narrowed the mode; nothing widens it.
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                .map_err(|e| error(e.to_string()))?;
        }
        Err(e) => return Err(error(e.to_string())),
        Ok(meta) => {
            let mode = meta.mode() & 0o7777;
            if !meta.is_dir() {
                return Err(error("not a directory".to_string()));
            } else if meta.uid() != own {
                return Err(error(format!(
                    "owned by uid {}, not the worker's {own}",
                    meta.uid()
                )));
            } else if mode & 0o077 != 0 {
                return Err(error(format!("mode {mode:04o}, wider than 0700")));
            }
        }
    }
    // Every directory above it, symlinks resolved: whoever can write one can
    // rename the one below it and put a repository of their own there. One
    // that others can write is safe only with the sticky bit, which stops
    // them renaming what is not theirs, and then the entry below it must be
    // the worker's or root's.
    let real = fs::canonicalize(path).map_err(|e| error(e.to_string()))?;
    for dir in real.ancestors().skip(1) {
        let meta = fs::metadata(dir).map_err(|e| error(format!("{}: {e}", dir.display())))?;
        let mode = meta.mode() & 0o7777;
        if meta.uid() != own && meta.uid() != 0 {
            return Err(error(format!(
                "{} is owned by uid {}, who could replace it",
                dir.display(),
                meta.uid()
            )));
        }
        if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            return Err(error(format!(
                "{} is mode {mode:04o}: another user could rename the directory below it",
                dir.display()
            )));
        }
    }
    Ok(())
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

/// The ceilings and `only_marked` a worker's `capacity` sends, and the
/// CPU ceiling and build threads, which a `SIGHUP` rereads with them.
#[derive(Debug, Clone, Copy)]
struct Ceiling {
    lanes: Option<u32>,
    builds: Option<u32>,
    jobs: Option<u32>,
    only_marked: bool,
    max_cpu_pressure: Option<u32>,
    build_threads: Option<u32>,
}

impl Ceiling {
    fn of(config: &WorkerConfig) -> Ceiling {
        Ceiling {
            lanes: config.lanes,
            builds: config.builds,
            jobs: config.jobs,
            only_marked: config.only_marked,
            max_cpu_pressure: config.max_cpu_pressure,
            build_threads: config.build_threads,
        }
    }
}

/// The order messages to one job were taken in: each waits its turn to be
/// written to the job's supervisor, so the session is given them as they
/// came (`docs/design/harness.md` section 2).
#[derive(Default)]
struct SendOrder {
    /// Per job key: tickets issued, and tickets written.
    jobs: Mutex<std::collections::HashMap<String, (u64, u64)>>,
    turn: std::sync::Condvar,
}

impl SendOrder {
    fn lock(&self) -> MutexGuard<'_, std::collections::HashMap<String, (u64, u64)>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next ticket for `key`; call in the order messages arrive.
    fn ticket(&self, key: &str) -> u64 {
        let mut jobs = self.lock();
        let entry = jobs.entry(key.to_string()).or_default();
        entry.0 += 1;
        entry.0 - 1
    }

    /// Block until it is `ticket`'s turn for `key`.
    fn wait(&self, key: &str, ticket: u64) {
        let mut jobs = self.lock();
        while jobs.get(key).is_some_and(|(_, served)| *served != ticket) {
            jobs = self.turn.wait(jobs).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// `ticket` is written: the next one's turn.
    fn done(&self, key: &str) {
        let mut jobs = self.lock();
        if let Some(entry) = jobs.get_mut(key) {
            entry.1 += 1;
            if entry.0 == entry.1 {
                jobs.remove(key);
            }
        }
        self.turn.notify_all();
    }
}

/// One worker process: its config, token and which connection is live.
pub struct Worker {
    config: WorkerConfig,
    sends: SendOrder,
    /// The file the config came from, reread on `SIGHUP`; none in tests.
    path: Option<PathBuf>,
    /// The ceilings and `only_marked` that `capacity` sends: the config's,
    /// as last read.
    ceiling: Mutex<Ceiling>,
    /// Raised by `SIGHUP`: the worker rereads its config's ceilings and sends
    /// a fresh `capacity`, at once or as its next connection's first.
    hup: Arc<AtomicBool>,
    /// The token the worker last registered with from `token_file`, or
    /// renamed there: what its pushes and the processes it starts use,
    /// never `<token_file>.next` before it is renamed.
    token: Mutex<String>,
    /// Pushes hold it while they use the token; a rotate takes it whole.
    gate: rotate::TokenGate,
    /// The last register with `.next` was refused as not proven: the next
    /// tries `token_file`, and the one after `.next` again.
    skip_next: AtomicBool,
    /// When the last rotate succeeded and was last tried, and whether one
    /// is under way.
    rotation: Mutex<Rotation>,
    /// How long after a rotate that ended in `registered` the worker
    /// rotates no more; a day but in tests.
    pub rotate_rest: Duration,
    /// Tests: what asks yardd for the new token, and the steps made to fail.
    #[cfg(test)]
    pub(crate) rotate_with: Mutex<Option<RotateWith>>,
    #[cfg(test)]
    pub(crate) faults: Mutex<Vec<&'static str>>,
    /// Tests: how many steps a fault made fail, and a stop on `registered`
    /// held until a message comes.
    #[cfg(test)]
    pub(crate) fault_hits: AtomicU64,
    #[cfg(test)]
    pub(crate) stop_hold: Mutex<Option<mpsc::Receiver<()>>>,
    /// Tests: the token each push ran with.
    #[cfg(test)]
    pub(crate) pushed_with: Mutex<Vec<String>>,
    /// Tests: how many times a rotate was begun.
    #[cfg(test)]
    pub(crate) rotates_begun: AtomicU64,
    /// Tests: how many heartbeat acks were taken in.
    #[cfg(test)]
    pub(crate) acks_taken: AtomicU64,
    /// The number of the live connection; 0 while none is.
    live: AtomicU64,
    connections: AtomicU64,
    /// The live connection's writer, by its number.
    writer: Mutex<Option<(u64, TcpStream)>>,
    /// Each `finished` for a job that ended while the connection was still
    /// registering: its `register` may have listed the job running, so it
    /// goes once the writer is in. Taken under `writer`'s lock, after it.
    unsent: Mutex<Vec<Message>>,
    /// The connection being registered, by its number, until it is the live
    /// one: a rotate that starts meanwhile hangs up on it.
    registering: Mutex<Option<(u64, TcpStream)>>,
    /// The runner link of the live connection: a push that waited out a
    /// rotate finds its own closed and takes this one.
    current_link: Mutex<Option<Arc<Link>>>,
    /// A directory sync after a rename failed: the next register syncs it
    /// before it serves.
    unsynced: AtomicBool,
    /// The number of the last connection yardd registered.
    registered: AtomicU64,
    /// Calls being answered on their own threads.
    in_flight: AtomicU64,
    /// yardd sent `restart`: [`Worker::run`] returns once the connection's
    /// calls have all answered, and [`cli`] re-execs.
    restart: AtomicBool,
    /// How many times a restart's drain found a call still in flight and
    /// waited: what a test reads to know the drain is at its boundary.
    drain_waits: AtomicU64,
    /// The `lease_secs` of the latest `registered`.
    lease_secs: AtomicU64,
    /// When each heartbeat of the live connection was sent, by `seq`: its
    /// ack renews the lease from that time.
    beats: Mutex<std::collections::HashMap<u64, SystemTime>>,
    /// Each job's session log as sent on the live connection, by key.
    logs: Mutex<std::collections::HashMap<String, LogCursor>>,
    /// How often the session logs are read; [`LOG_EVERY`] but in tests.
    pub log_every: Duration,
    /// How often a heartbeat goes out, and how long a silent yardd is
    /// waited for; [`HEARTBEAT`] and [`SILENCE`] but in tests.
    pub heartbeat: Duration,
    pub silence: Duration,
    /// Whether this one-user host has said, once, that its jobs can change
    /// their tools.
    warned: AtomicBool,
    /// Held shared by each call that picks a tools version for a job (a
    /// `launch`, a `retool`), and exclusively by the GC from the moment it
    /// lists the jobs until it has removed what none names, so a version
    /// the GC found unused is not taken by a job started meanwhile.
    tools_gate: std::sync::RwLock<()>,
    /// The jobs this worker has sent `finished` for, held while a
    /// `finished` or a heartbeat is sent, so no heartbeat sent after a
    /// job's `finished` counts it (`docs/design/worker.md` section 2).
    finished: Mutex<Finished>,
    /// Held by a heartbeat from its read of the jobs to its send, so no
    /// older heartbeat, of a connection since replaced, is in flight when a
    /// newer one lets a finished job go.
    beat_gate: Mutex<()>,
    /// Tests: treat the runner as another user, as on the box.
    #[cfg(test)]
    pub(crate) pretend_split: AtomicBool,
    /// Tests: the next heartbeat whose jobs read counts a running job says
    /// so on the first sender and waits on the receiver before it is sent.
    #[cfg(test)]
    pub(crate) hold_beat: Mutex<Option<(Sender<()>, mpsc::Receiver<()>)>>,
}

/// The jobs a worker has sent `finished` for, each with the number of
/// `finished` it was: a heartbeat whose read of the jobs began after that
/// number and found the job no longer running lets it go, as it can never
/// run again.
#[derive(Default)]
struct Finished {
    count: u64,
    keys: std::collections::HashMap<String, u64>,
}

/// Where the worker stands with rotating its token.
#[derive(Debug, Default)]
struct Rotation {
    /// When a register with a rotated token was last answered `registered`.
    succeeded: Option<Instant>,
    /// When the last rotate that did not get that far failed, and the pause
    /// before the next: [`backoff`]'s.
    failed: Option<(Instant, Duration)>,
    busy: bool,
    /// A rotate got its new token and is writing `.next` or has hung up, and
    /// the register that follows has not been answered yet: an ack still read from the old connection
    /// meanwhile, with the old token's expiry, begins no other rotate.
    registering: bool,
}

/// Tests: asks yardd to rotate the token given, and returns the new one.
#[cfg(test)]
pub(crate) type RotateWith = Box<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// How long after a rotate that ended in `registered` the worker rotates no
/// more.
pub const ROTATE_REST: Duration = Duration::from_secs(24 * 60 * 60);

/// The worker's connection to its runner: one per connection to yardd, so
/// a call the runner holds belongs to the yardd connection that sent it.
struct Link {
    writer: Mutex<UnixStream>,
    next: AtomicU64,
    alive: AtomicBool,
    /// Calls waiting on their reply, by the id the link gave them.
    pending: Mutex<std::collections::HashMap<u64, Sender<Message>>>,
    /// The runner's user and group, when it is another user than the
    /// worker's: the runner split of worker.md section 7.
    split: Option<(u32, u32)>,
}

impl Link {
    /// Connect to the runner at `path`. Each `ended` it sends goes to
    /// `ended`; each reply to the call waiting on it.
    fn connect(
        path: &Path,
        ended: impl Fn(&Arc<Link>, String, Ended) + Send + 'static,
    ) -> std::io::Result<Arc<Link>> {
        let stream = UnixStream::connect(path)?;
        use std::os::fd::AsRawFd;
        // SAFETY: geteuid cannot fail.
        let own = unsafe { libc::geteuid() };
        let split = runner::peer_ids(stream.as_raw_fd()).filter(|(uid, _)| *uid != own);
        let link = Arc::new(Link {
            writer: Mutex::new(stream.try_clone()?),
            next: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            pending: Mutex::new(std::collections::HashMap::new()),
            split,
        });
        let reading = link.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            while let Ok(Some(message)) = read(&mut reader) {
                match message {
                    Message::Ended { key, ended: how } => ended(&reading, key, how),
                    reply => {
                        let waiting = reply.id().and_then(|id| reading.lock_pending().remove(&id));
                        if let Some(sent) = waiting {
                            let _ = sent.send(reply);
                        }
                    }
                }
            }
            reading.close();
        });
        Ok(link)
    }

    /// Whether the connection to the runner is still open.
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn lock_pending(&self) -> MutexGuard<'_, std::collections::HashMap<u64, Sender<Message>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send `call` under a fresh id and wait for the runner's reply, which
    /// comes back with the id `call` had. An `error` reply is a reply.
    fn call(&self, call: Message) -> Result<Message, PortError> {
        let theirs = call.id().unwrap_or_default();
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (sent, received) = mpsc::channel();
        self.lock_pending().insert(id, sent);
        let gone = || failed("the runner's connection closed".to_string());
        if !self.alive.load(Ordering::SeqCst) {
            self.lock_pending().remove(&id);
            return Err(gone());
        }
        let line = call.with_id(id).line();
        let written = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_all(line.as_bytes());
        if written.is_err() {
            self.lock_pending().remove(&id);
            return Err(gone());
        }
        received
            .recv()
            .map(|reply| reply.with_id(theirs))
            .map_err(|_| gone())
    }

    /// The call's value, or the error the runner answered with.
    fn value(&self, call: Message) -> Result<serde_json::Value, PortError> {
        match self.call(call)? {
            Message::Reply { ok, .. } => Ok(ok),
            Message::Error { error, .. } => Err(error.into_port("job_runner")),
            other => Err(failed(format!(
                "unexpected reply from the runner: {other:?}"
            ))),
        }
    }

    /// Close the connection: the runner refuses every call it carried that
    /// has not yet started, and each caller waiting here fails.
    fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.lock_pending().clear();
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writer.shutdown(std::net::Shutdown::Both);
    }
}

/// Gives up the token gate when the answer to a `register` is in, whatever
/// it was.
struct Ending<'a>(&'a rotate::TokenGate);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Worker {
    pub fn new(config: WorkerConfig) -> Result<Worker, WorkerError> {
        bare_root(&config.bare())?;
        let token =
            fs::read_to_string(&config.token_file).map_err(|source| WorkerError::Token {
                path: config.token_file.clone(),
                source,
            })?;
        Ok(Worker {
            sends: SendOrder::default(),
            token: Mutex::new(token.trim().to_string()),
            gate: rotate::TokenGate::default(),
            skip_next: AtomicBool::new(false),
            rotation: Mutex::new(Rotation::default()),
            rotate_rest: ROTATE_REST,
            #[cfg(test)]
            rotate_with: Mutex::new(None),
            #[cfg(test)]
            faults: Mutex::new(Vec::new()),
            #[cfg(test)]
            fault_hits: AtomicU64::new(0),
            #[cfg(test)]
            stop_hold: Mutex::new(None),
            #[cfg(test)]
            pushed_with: Mutex::new(Vec::new()),
            #[cfg(test)]
            rotates_begun: AtomicU64::new(0),
            #[cfg(test)]
            acks_taken: AtomicU64::new(0),
            path: None,
            ceiling: Mutex::new(Ceiling::of(&config)),
            hup: Arc::new(AtomicBool::new(false)),
            config,
            live: AtomicU64::new(0),
            connections: AtomicU64::new(0),
            writer: Mutex::new(None),
            unsent: Mutex::new(Vec::new()),
            registering: Mutex::new(None),
            current_link: Mutex::new(None),
            unsynced: AtomicBool::new(false),
            registered: AtomicU64::new(0),
            in_flight: AtomicU64::new(0),
            restart: AtomicBool::new(false),
            drain_waits: AtomicU64::new(0),
            lease_secs: AtomicU64::new(0),
            beats: Mutex::new(std::collections::HashMap::new()),
            logs: Mutex::new(std::collections::HashMap::new()),
            log_every: LOG_EVERY,
            heartbeat: HEARTBEAT,
            silence: SILENCE,
            warned: AtomicBool::new(false),
            tools_gate: std::sync::RwLock::new(()),
            finished: Mutex::new(Finished::default()),
            beat_gate: Mutex::new(()),
            #[cfg(test)]
            pretend_split: AtomicBool::new(false),
            #[cfg(test)]
            hold_beat: Mutex::new(None),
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
        if let Some(note) = rotate::cannot_rotate(&self.config.token_file) {
            eprintln!("yard worker: {note}");
        }
        let mut pause = None;
        loop {
            let before = self.connections.load(Ordering::SeqCst);
            let served = self.connect_once();
            if self.restarting() {
                return Ok(());
            }
            match served {
                // A refused token is tried again, reread from its files: a
                // rotate left half done, or a new token written by hand,
                // registers on a later try.
                Err(error @ WorkerError::ToolsWritable(_)) => return Err(error),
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

    /// Open a connection to the runner for one connection to yardd. Each
    /// job end it reports goes to yardd as `finished`.
    fn link(self: &Arc<Worker>) -> Result<Arc<Link>, WorkerError> {
        // Each test worker gets an in-process runner, one per socket, so a
        // restarted worker finds the same runner. It starts here, as a
        // worker first reaches it, so it finds the job dirs a test set up.
        #[cfg(test)]
        tests::runner_for(&self.config);
        let worker = Arc::downgrade(self);
        let link = Link::connect(&self.config.runner, move |link, key, ended| {
            if let Some(worker) = worker.upgrade() {
                // The job leaves the count heartbeats send before its
                // `finished` goes, under the lock each heartbeat is sent
                // under.
                let mut finished = worker.lock_finished();
                finished.count += 1;
                let number = finished.count;
                finished.keys.insert(key.clone(), number);
                worker.send_finished(Message::Finished {
                    key: key.clone(),
                    ended,
                });
                drop(finished);
                // The version this job held may be free now. Its own thread:
                // the reader of this link is what answers the GC's calls.
                let link = link.clone();
                std::thread::spawn(move || worker.gc_tools(&link, Some(&key)));
            }
        })
        .map_err(|source| WorkerError::Runner {
            path: self.config.runner.clone(),
            source,
        })?;
        self.check_tools(&link)?;
        Ok(link)
    }

    /// The runner's user and group, when it runs as another user.
    fn split(&self, link: &Link) -> Option<(u32, u32)> {
        #[cfg(test)]
        if self.pretend_split.load(Ordering::SeqCst) {
            // SAFETY: neither call can fail.
            return Some(unsafe { (libc::geteuid(), libc::getegid()) });
        }
        link.split
    }

    /// With the runner split, refuse to start when its user can write the
    /// tools dir. A one-user host cannot keep its jobs off it: it says so
    /// once. Either way, drop what an install the worker died in left.
    fn check_tools(&self, link: &Link) -> Result<(), WorkerError> {
        let Some(root) = &self.config.tools else {
            return Ok(());
        };
        let tools = Tools::new(root);
        tools.clean_staging();
        match self.split(link) {
            Some((uid, gid)) => match tools.writable_by(uid, &tools::groups_of(uid, gid)) {
                Ok(Some(path)) => Err(WorkerError::ToolsWritable(path)),
                Ok(None) => Ok(()),
                Err(reason) => Err(WorkerError::ToolsUnchecked(root.clone(), reason)),
            },
            None => {
                if !self.warned.swap(true, Ordering::SeqCst) {
                    eprintln!(
                        "yard worker: the runner runs as the worker's own user, so jobs on this \
                         host can change their tools under {}",
                        root.display()
                    );
                }
                Ok(())
            }
        }
    }

    /// Register on `stream` and answer its calls until it drops. The calls
    /// go to the runner on a connection of their own, closed when this one
    /// ends.
    pub fn serve(self: &Arc<Worker>, stream: TcpStream) -> Result<(), WorkerError> {
        let link = self.link()?;
        *self
            .current_link
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(link.clone());
        let served = self.serve_with(stream, &link);
        link.close();
        *self
            .registering
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        served
    }

    fn serve_with(
        self: &Arc<Worker>,
        stream: TcpStream,
        link: &Arc<Link>,
    ) -> Result<(), WorkerError> {
        let protocol = |e: std::io::Error| WorkerError::Protocol(e.to_string());
        let number = self.connections.fetch_add(1, Ordering::SeqCst) + 1;
        stream
            .set_read_timeout(Some(self.silence))
            .map_err(protocol)?;
        let mut writer = stream.try_clone().map_err(protocol)?;
        // What an earlier connection held back is this one's `register`'s
        // to report, from the runner's jobs.
        self.lock_unsent().clear();
        *self
            .registering
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            Some((number, stream.try_clone().map_err(protocol)?));
        let jobs = self
            .jobs(link)
            .map_err(|e| WorkerError::Protocol(format!("listing the runner's jobs: {e}")))?;
        let guards = self
            .guards(link)
            .map_err(|e| WorkerError::Protocol(format!("listing the runner's guards: {e}")))?;
        let sent = SystemTime::now();
        let (token, from_next) = self.presented();
        // A rotate's new token: no push uses the old one from here until the
        // worker has registered with the new one and renamed it.
        if from_next {
            self.gate.begin();
        }
        let ending = Ending(&self.gate);
        let register = Message::Register {
            host: self.config.host.clone(),
            token: token.clone(),
            version: VERSION.to_string(),
            clones: self.config.clones.clone(),
            worktrees: self.config.worktrees.clone(),
            pinned: self.config.tools.is_some(),
            tools: self
                .config
                .tools
                .as_ref()
                .and_then(|root| Tools::new(root).current()),
            guards,
            jobs: protocol::bounded_jobs(jobs, protocol::REGISTER_JOBS_BUDGET),
            scope: protocol::Scope {
                review: self.config.review,
            },
        };
        writer
            .write_all(register.line().as_bytes())
            .map_err(protocol)?;
        let mut reader = BufReader::new(stream);
        let stop = match read(&mut reader).map_err(protocol)? {
            Some(Message::Registered {
                lease_secs,
                stop,
                token_expires_at,
            }) => {
                self.registered.store(number, Ordering::SeqCst);
                self.lease_secs.store(lease_secs, Ordering::SeqCst);
                // `registered` answers the `register` sent at `sent`.
                self.renew(sent);
                if let Err(error) = self.took(&token, from_next) {
                    // The token is not the worker's until `token_file` holds
                    // it: no push runs meanwhile, and the next register,
                    // with `.next` still there, finishes the rotate.
                    std::mem::forget(ending);
                    return Err(WorkerError::Protocol(error));
                }
                drop(ending);
                if let Some(expires_at) = token_expires_at {
                    self.consider_rotate(number, expires_at);
                }
                stop
            }
            Some(Message::Refused { reason }) => {
                // A refusal removes nothing: the next try is the other file's
                // token, and the one after this one's again.
                self.skip_next.store(from_next, Ordering::SeqCst);
                return Err(WorkerError::Refused(reason));
            }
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
        #[cfg(test)]
        if let Some(held) = self
            .stop_hold
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = held.recv();
        }
        for key in &stop {
            if let Err(error) = stop_named(link, key) {
                eprintln!("yard worker: stopping {key}, as yardd asked: {error}");
                return Err(WorkerError::Protocol(format!(
                    "could not stop {key}, as yardd asked: {error}"
                )));
            }
        }
        self.lock_beats().clear();
        let mut live = writer.try_clone().map_err(protocol)?;
        let mut held = self.lock_writer();
        for message in self.lock_unsent().drain(..) {
            let _ = live.write_all(message.line().as_bytes());
        }
        *held = Some((number, live));
        drop(held);
        self.live.store(number, Ordering::SeqCst);
        // A `SIGHUP` while no connection was live is still owed its reread:
        // the first `capacity` of this connection must carry the new ceiling.
        if self.hup.swap(false, Ordering::SeqCst) {
            self.reload();
        }
        self.send_capacity(link);
        self.gc_tools(link, None);
        self.heartbeats(number, link.clone());
        // What yardd holds of each log is asked again on each connection.
        self.lock_logs().clear();
        self.ship_logs(number, link.clone());
        let reloads = self.reloads(number, link.clone());
        // A read that times out, after `silence` with no line, ends it.
        while let Ok(Some(message)) = read(&mut reader) {
            let arrived = Instant::now();
            match message {
                Message::Restart => {
                    self.restart.store(true, Ordering::SeqCst);
                    break;
                }
                Message::HeartbeatAck {
                    seq,
                    token_expires_at,
                } => {
                    let beat = self.lock_beats().remove(&seq);
                    if let Some(sent) = beat {
                        self.renew(sent);
                    }
                    if let Some(expires_at) = token_expires_at {
                        self.consider_rotate(number, expires_at);
                    }
                    #[cfg(test)]
                    self.acks_taken.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
                Message::LogNext { job, next } => {
                    let mut logs = self.lock_logs();
                    let cursor = logs.entry(job).or_default();
                    cursor.next = Some(next);
                    cursor.asked = None;
                    continue;
                }
                _ => {}
            }
            let worker = self.clone();
            let link = link.clone();
            // A send's answer can wait on a tool call for as long as it
            // runs, so a restart does not wait for one: its answer is lost
            // with the connection, and yardd counts it not delivered.
            if let Message::Send { id, key, text } = message {
                // The turn is taken here, in the order the messages came.
                let ticket = self.sends.ticket(&key);
                std::thread::spawn(move || worker.send_message(number, id, &key, &text, ticket));
                continue;
            }
            self.in_flight.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                worker.call(number, &link, message, arrived);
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
        // Nothing this connection carried starts from here: close its runner
        // link now, not after the reload thread's sleep, so a call queued on
        // a ticket lock finds its connection gone when the lock frees.
        link.close();
        // Once this returns, a `SIGHUP` is the next connection's to answer.
        let _ = reloads.join();
        Ok(())
    }

    /// The token to register with, and whether it is `<token_file>.next`'s:
    /// `.next` while it holds one, unless the last try with it was refused,
    /// else `token_file`'s, read afresh at each try; what the worker last
    /// held when neither file reads.
    fn presented(&self) -> (String, bool) {
        let file = &self.config.token_file;
        let skip = self.skip_next.swap(false, Ordering::SeqCst);
        if !skip && let Some(next) = rotate::read_token(&rotate::next_path(file)) {
            return (next, true);
        }
        let token = rotate::read_token(file).unwrap_or_else(|| self.token());
        (token, false)
    }

    /// The token the worker's pushes and the processes it starts use.
    pub fn token(&self) -> String {
        self.token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a test made `step` fail.
    fn fault(&self, step: &str) -> std::io::Result<()> {
        #[cfg(test)]
        if self
            .faults
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&step)
        {
            self.fault_hits.fetch_add(1, Ordering::SeqCst);
            return Err(std::io::Error::other(format!(
                "{step} failed, as the test asked"
            )));
        }
        let _ = step;
        Ok(())
    }

    /// yardd registered the worker with `token`. A `.next` token is renamed
    /// over `token_file` and its directory synced, and only then is it the
    /// worker's own: when either fails the worker serves nothing on this
    /// connection and the next register, with `.next` or the renamed
    /// `token_file`, finishes the rotate. Registered with `token_file`, a
    /// `.next` left is a rotate that never completed, and is removed.
    fn took(&self, token: &str, from_next: bool) -> Result<(), String> {
        let file = &self.config.token_file;
        let next = rotate::next_path(file);
        let dir = rotate::dir_of(file);
        let sync = || {
            self.fault("sync")
                .and_then(|()| rotate::sync_dir(dir))
                .map_err(|e| format!("syncing {}: {e}", dir.display()))
        };
        if from_next {
            let mut rotation = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            rotation.succeeded = Some(Instant::now());
            rotation.failed = None;
            rotation.registering = false;
            drop(rotation);
            self.fault("rename")
                .and_then(|()| fs::rename(&next, file))
                .map_err(|e| format!("renaming {} over {}: {e}", next.display(), file.display()))?;
            // A rename that is not synced can be undone by a crash, after
            // yardd revoked the old token: until it is, it is not done.
            if let Err(error) = sync() {
                self.unsynced.store(true, Ordering::SeqCst);
                return Err(error);
            }
        } else {
            // Registered with `token_file` after a rotate hung up: its
            // `.next` was not taken, so the rotate failed.
            let mut rotation = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            if std::mem::take(&mut rotation.registering) {
                let pause = backoff(rotation.failed.map(|(_, pause)| pause));
                rotation.failed = Some((Instant::now(), pause));
            }
            drop(rotation);
            if self.unsynced.load(Ordering::SeqCst) {
                sync()?;
                self.unsynced.store(false, Ordering::SeqCst);
            }
            if next.exists() {
                match fs::remove_file(&next) {
                    Ok(()) => eprintln!(
                        "yard worker: registered with {}: removed {}, a rotate that did not complete",
                        file.display(),
                        next.display()
                    ),
                    Err(error) => eprintln!("yard worker: removing {}: {error}", next.display()),
                }
            }
        }
        *self.token.lock().unwrap_or_else(PoisonError::into_inner) = token.to_string();
        Ok(())
    }

    /// With fewer than [`rotate::ROTATE_DAYS`] left on the token yardd says
    /// expires at `expires_at`, rotate it on its own thread: never within a
    /// [`Worker::rotate_rest`] of a rotate that ended in `registered`, and
    /// after one that failed, again once its [`backoff`] pause is over.
    fn consider_rotate(self: &Arc<Worker>, number: u64, expires_at: i64) {
        let now = i64::try_from(epoch_ms(SystemTime::now())).unwrap_or(i64::MAX);
        if !rotate::due(expires_at, now) {
            return;
        }
        let mut rotation = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
        let rested = rotation
            .succeeded
            .is_some_and(|at| at.elapsed() < self.rotate_rest);
        let pausing = rotation
            .failed
            .is_some_and(|(at, pause)| at.elapsed() < pause);
        if rotation.busy || rotation.registering || rested || pausing {
            return;
        }
        rotation.busy = true;
        drop(rotation);
        #[cfg(test)]
        self.rotates_begun.fetch_add(1, Ordering::SeqCst);
        let worker = self.clone();
        std::thread::spawn(move || {
            let rotated = worker.rotate(number);
            let mut rotation = worker
                .rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            rotation.busy = false;
            if !rotated {
                let pause = backoff(rotation.failed.map(|(_, pause)| pause));
                rotation.failed = Some((Instant::now(), pause));
            }
        });
    }

    /// Ask yardd for a new token, write it to `.next` and sync it, then hang
    /// up connection `number`, so the worker registers with it. The gate is
    /// held from before the ask until that register is answered; a failure
    /// gives it up, and the old token stays live.
    fn rotate(&self, number: u64) -> bool {
        self.gate.begin();
        let file = &self.config.token_file;
        let rotated = self.ask_rotate().and_then(|token| {
            // Before `.next` exists, so the register that takes it, however
            // soon, finds this set and clears it.
            self.rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .registering = true;
            self.fault("write")
                .and_then(|()| rotate::write_next_with(file, &token, |step| self.fault(step)))
                .map_err(|e| format!("writing {}: {e}", rotate::next_path(file).display()))
        });
        match rotated {
            Ok(()) => {
                eprintln!("yard worker: rotated the worker token; registering with it");
                self.hang_up(number);
                true
            }
            Err(error) => {
                self.rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .registering = false;
                eprintln!("yard worker: rotating the worker token: {error}");
                self.gate.end();
                false
            }
        }
    }

    /// The new token `yard token rotate` gives for the worker's own.
    fn ask_rotate(&self) -> Result<String, String> {
        let token = self.token();
        #[cfg(test)]
        if let Some(with) = self
            .rotate_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            return with(&token);
        }
        let command = crate::cli::Command::Token {
            command: crate::cli::TokenCommand::Rotate,
        };
        let text = ask_yardd(&self.config, &token, command).map_err(|e| e.to_string())?;
        Some(text)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "yardd gave no token".to_string())
    }

    /// Close connection `number` to yardd, if it is the live one: its read
    /// ends and [`Worker::run`] connects again.
    fn hang_up(&self, number: u64) {
        if let Some((n, writer)) = self.lock_writer().as_ref()
            && *n == number
        {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
        // Still registering, when the stop yardd named takes long: the live
        // writer is not there yet, and the connection is hung up all the same.
        if let Some((n, stream)) = self
            .registering
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && *n == number
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Whether yardd sent `restart`.
    pub fn restarting(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
    }

    fn lock_writer(&self) -> std::sync::MutexGuard<'_, Option<(u64, TcpStream)>> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_finished(&self) -> MutexGuard<'_, Finished> {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner)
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
        let dir = path.parent().unwrap_or(Path::new("/"));
        let written = fs::create_dir_all(dir)
            .and_then(|()| fs::write(&temp, until.to_string()))
            .and_then(|()| fs::rename(&temp, &path));
        if let Err(error) = written {
            eprintln!("yard worker: writing {}: {error}", path.display());
        }
    }

    fn lock_unsent(&self) -> MutexGuard<'_, Vec<Message>> {
        self.unsent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send a job's `finished` on the live connection, or hold it for the
    /// connection being registered to send once it is live.
    fn send_finished(&self, message: Message) {
        let mut writer = self.lock_writer();
        match writer.as_mut() {
            Some((_, live)) => {
                let _ = live.write_all(message.line().as_bytes());
            }
            None => self.lock_unsent().push(message),
        }
    }

    /// Send on the live connection; dropped when there is none.
    fn send(&self, message: &Message) {
        if let Some((_, writer)) = self.lock_writer().as_mut() {
            let _ = writer.write_all(message.line().as_bytes());
        }
    }

    /// Send this host's ceiling and the repos it has clones of. The clones
    /// are the runner's user's: the runner lists them.
    fn send_capacity(&self, link: &Link) {
        let Ceiling {
            lanes,
            builds,
            jobs,
            only_marked,
            ..
        } = *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner);
        let repos = link
            .value(Message::Repos { id: 0 })
            .and_then(|listed| {
                serde_json::from_value(listed)
                    .map_err(|e| failed(format!("the runner's repos: {e}")))
            })
            .unwrap_or_else(|error| {
                eprintln!("yard worker: listing the runner's clones: {error}");
                Vec::new()
            });
        self.send(&Message::Capacity {
            lanes,
            builds,
            jobs,
            repos,
            only_marked,
            refuse_harness: self.config.refuse_harness.clone(),
            check_env: self.config.check_env.clone(),
            test_threads: Some(self.config.test_threads),
        });
    }

    /// What this host reads of its disks, memory and CPU now, under the CPU
    /// ceiling as last read.
    fn gauges(&self) -> crate::gauges::Gauges {
        let mut gauges = self.config.gauges();
        gauges.max_cpu_pressure = self.ceiling().max_cpu_pressure;
        gauges
    }

    fn ceiling(&self) -> Ceiling {
        *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A check's threads are this host's `build_threads` as last read
    /// (repos.md, Amendment 2026-12-12), whatever yardd's order carried.
    fn set_build_threads(&self, order: &mut crate::ports::job_runner::live::Order) {
        if let Some(check) = order.check.as_mut() {
            check.build_threads = self.ceiling().build_threads;
        }
    }

    /// Reread the config's ceilings, `only_marked`, `max_cpu_pressure` and
    /// `build_threads`: on a `SIGHUP`, from the file it came from. Other
    /// keys take a restart. A config that no longer loads keeps
    /// the ceilings it had.
    fn reload(&self) {
        let Some(path) = &self.path else {
            return;
        };
        match WorkerConfig::load(path) {
            Ok(config) => {
                *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner) = Ceiling::of(&config);
            }
            Err(error) => eprintln!("yard worker: rereading the config: {error}"),
        }
    }

    /// While connection `number` is live, check each second for a `SIGHUP`
    /// and answer it with a fresh `capacity`.
    fn reloads(self: &Arc<Worker>, number: u64, link: Arc<Link>) -> std::thread::JoinHandle<()> {
        let worker = self.clone();
        std::thread::spawn(move || {
            while worker.live.load(Ordering::SeqCst) == number {
                std::thread::sleep(Duration::from_secs(1));
                if worker.hup.swap(false, Ordering::SeqCst) {
                    worker.reload();
                    worker.send_capacity(&link);
                }
            }
        })
    }

    /// A heartbeat as the connection opens, then one every [`HEARTBEAT`]
    /// while connection `number` is live, each with the time it went, for
    /// its ack to renew the lease from. The first goes at once so yardd has
    /// the host's reading of its disks and memory before it places a ticket
    /// there (`docs/design/repos.md`, section 5).
    fn heartbeats(self: &Arc<Worker>, number: u64, link: Arc<Link>) {
        let worker = self.clone();
        std::thread::spawn(move || {
            let mut seq = 0;
            loop {
                if seq > 0 {
                    std::thread::sleep(worker.heartbeat);
                }
                if worker.live.load(Ordering::SeqCst) != number {
                    return;
                }
                // A runner that crashed or restarted closed this link for
                // good. Hang up on yardd so the worker reconnects, which
                // opens a link to the runner that is there now and
                // registers with the jobs it has; until then the host would
                // show connected and run nothing.
                if !link.is_alive() {
                    eprintln!("yard worker: the runner's connection closed; reconnecting");
                    worker.hang_up(number);
                    return;
                }
                let _gate = worker
                    .beat_gate
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if worker.live.load(Ordering::SeqCst) != number {
                    return;
                }
                seq += 1;
                let read_after = worker.lock_finished().count;
                // A listing that failed proves nothing about which jobs
                // are gone: it counts none and lets no finished job go.
                let listed = worker.jobs(&link).ok();
                let listed_ok = listed.is_some();
                let running: std::collections::HashSet<String> = listed
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|job| job.state == JobDirState::Running)
                    .map(|job| job.key)
                    .collect();
                let gauges = Some(worker.gauges());
                #[cfg(test)]
                if !running.is_empty() {
                    let held = worker
                        .hold_beat
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    if let Some((built, release)) = held {
                        let _ = built.send(());
                        let _ = release.recv();
                    }
                }
                // A job whose `finished` went while the jobs were read, or
                // after, is not counted: a heartbeat sent after a job's
                // `finished` never counts it. The runner may still list it
                // running a moment past its end (a check's base run).
                let mut finished = worker.lock_finished();
                if listed_ok {
                    finished
                        .keys
                        .retain(|key, number| *number > read_after || running.contains(key));
                }
                let running = running
                    .iter()
                    .filter(|key| !finished.keys.contains_key(*key))
                    .count() as u32;
                worker.lock_beats().insert(seq, SystemTime::now());
                worker.send(&Message::Heartbeat {
                    seq,
                    running,
                    gauges,
                });
                drop(finished);
            }
        });
    }

    fn lock_logs(&self) -> MutexGuard<'_, std::collections::HashMap<String, LogCursor>> {
        self.logs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// While connection `number` is live, send yardd each model job's new
    /// session log events every [`Worker::log_every`].
    fn ship_logs(self: &Arc<Worker>, number: u64, link: Arc<Link>) {
        let worker = self.clone();
        std::thread::spawn(move || {
            loop {
                if worker.live.load(Ordering::SeqCst) != number || !link.is_alive() {
                    return;
                }
                worker.ship_logs_once(&link);
                std::thread::sleep(worker.log_every);
            }
        });
    }

    /// One look at the session logs (`docs/design/harness.md`, section 3):
    /// for each model job, the events from the number yardd named, read
    /// through the runner, which holds the job dirs. A job yardd has named
    /// no number for yet is asked for one with an empty batch. One batch per
    /// job is out at a time; its `log.next` moves the job on. A job that has
    /// ended, with no event left past the number yardd named, is done.
    fn ship_logs_once(&self, link: &Link) {
        let Ok(jobs) = self.jobs(link) else {
            return;
        };
        let mut due = Vec::new();
        {
            let mut logs = self.lock_logs();
            logs.retain(|key, _| jobs.iter().any(|job| &job.key == key));
            for job in &jobs {
                let model = key_kind(&job.key).is_some_and(|kind| kind != JobKind::Check);
                if !model || job.state == JobDirState::Pending {
                    continue;
                }
                let cursor = logs.entry(job.key.clone()).or_default();
                let waiting = cursor.asked.is_some_and(|at| at.elapsed() < LOG_ANSWER);
                if cursor.done || waiting {
                    continue;
                }
                let ended = matches!(job.state, JobDirState::Ended | JobDirState::Lost);
                due.push((job.key.clone(), cursor.next, ended));
            }
        }
        for (key, next, ended) in due {
            let message = match next {
                None => Message::LogAppend {
                    job: key.clone(),
                    from: 0,
                    events: Vec::new(),
                },
                Some(from) => {
                    let read = link
                        .value(Message::Events {
                            id: 0,
                            key: key.clone(),
                            from,
                            max: LOG_BATCH,
                        })
                        .and_then(|lines| {
                            serde_json::from_value::<protocol::EventLines>(lines)
                                .map_err(|e| failed(format!("the runner's events: {e}")))
                        });
                    let lines = match read {
                        Ok(lines) => lines,
                        Err(error) => {
                            eprintln!("yard worker: reading the session log of {key}: {error}");
                            continue;
                        }
                    };
                    if lines.lines.is_empty() {
                        if ended {
                            self.lock_logs().entry(key).or_default().done = true;
                        }
                        continue;
                    }
                    Message::LogAppend {
                        job: key.clone(),
                        from,
                        events: lines.lines,
                    }
                }
            };
            self.lock_logs().entry(key).or_default().asked = Some(Instant::now());
            self.send(&message);
        }
    }

    /// Every job dir the runner has and how it stands. A `launch` still
    /// held from a connection that dropped is not listed: the runner refuses
    /// it once it reaches the lock, because its connection is closed.
    fn jobs(&self, link: &Link) -> Result<Vec<JobEntry>, PortError> {
        let listed = link.value(Message::Jobs { id: 0 })?;
        serde_json::from_value(listed).map_err(|e| failed(format!("the runner's jobs: {e}")))
    }

    /// The keys of the slot guards the runner finds running, or `None` when
    /// it could not tell. Only the runner can enter the lane user's
    /// worktrees, where their files are.
    fn guards(&self, link: &Link) -> Result<Option<Vec<String>>, PortError> {
        let listed = link.value(Message::Cache {
            id: 0,
            call: protocol::CacheCall::Guards,
        })?;
        serde_json::from_value(listed).map_err(|e| failed(format!("the runner's guards: {e}")))
    }

    /// Forward one of yardd's calls to the runner and send its reply back
    /// on the connection that carried it. A `launch` goes with what is left
    /// of its `start_within_secs`, rounded down, so the runner's count never
    /// runs past the one yardd's order set.
    fn call(&self, number: u64, link: &Link, message: Message, arrived: Instant) {
        let message = match message {
            Message::Launch {
                id,
                key,
                mut order,
                token,
            } => {
                if let Some(within) = order.start_within_secs.as_mut() {
                    let spent = arrived.elapsed().as_secs_f64().ceil() as u64;
                    *within = within.saturating_sub(spent);
                }
                self.set_build_threads(&mut order);
                if let Err(error) = self.review_order(&order) {
                    let error = CallError::from_port(&error);
                    self.answer(number, Message::Error { id, error });
                    return;
                }
                if self.config.review {
                    return self.launch_review(number, link, id, key, *order, token);
                }
                self.launch(link, id, key, *order, token)
            }
            Message::Tools {
                sha,
                n,
                repo,
                forbid,
            } => {
                let installed = self.install(link, &repo, &sha, Some(n), &forbid);
                self.gc_tools(link, None);
                match installed {
                    Ok(version) => Message::ToolsOk { n, version },
                    Err(reason) => {
                        eprintln!("yard worker: installing tools {sha} for deploy {n}: {reason}");
                        Message::ToolsFailed { n, sha, reason }
                    }
                }
            }
            Message::Retool { id, key, to } => {
                let _picking = self
                    .tools_gate
                    .read()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(to) = &to
                    && let Err(reason) = self.ensure(link, to)
                {
                    let error = failed(format!("retool {key}: {reason}"));
                    Message::Error {
                        id,
                        error: CallError::from_port(&error),
                    }
                } else {
                    self.forward(link, Message::Retool { id, key, to })
                }
            }
            Message::Git {
                id,
                ticket,
                base_branch,
                call,
                token,
            } if call.writes() => {
                let written = self.write(link, ticket, &base_branch, call, token);
                match written {
                    Ok(ok) => Message::Reply { id, ok },
                    Err(error) => Message::Error {
                        id,
                        error: CallError::from_port(&error),
                    },
                }
            }
            call @ Message::Git {
                call:
                    GitCall::WorktreeOn { .. }
                    | GitCall::Locate {
                        branch: Some(_), ..
                    },
                ..
            } => {
                let imported = match &call {
                    Message::Git {
                        ticket,
                        call:
                            GitCall::WorktreeOn { branch, .. }
                            | GitCall::Locate {
                                branch: Some(branch),
                                ..
                            },
                        ..
                    } if *branch != format!("yard/{ticket}") => Some((*ticket, branch.clone())),
                    _ => None,
                };
                let reply = self.forward(link, call);
                // yardd's word on which remote branch the ticket took, kept
                // where a lane cannot write: a push goes only there.
                if let (Some((ticket, branch)), Message::Reply { .. }) = (imported, &reply)
                    && let Err(error) = self.record_imported(ticket, &branch)
                {
                    return self.answer(
                        number,
                        Message::Error {
                            id: reply.id().unwrap_or_default(),
                            error: CallError::from_port(&error),
                        },
                    );
                }
                reply
            }
            call @ (Message::Find { .. }
            | Message::ToolsOf { .. }
            | Message::Result { .. }
            | Message::Tokens { .. }
            | Message::Fetch { .. }
            | Message::Cancel { .. }
            | Message::Cache { .. }
            | Message::Git { .. }) => self.forward(link, call),
            Message::HeartbeatAck { .. } | Message::Capacity { .. } => return,
            other => {
                eprintln!("yard worker: unexpected message: {other:?}");
                return;
            }
        };
        self.answer(number, message);
    }

    /// Give the running job `key` the message `text` through its
    /// supervisor's send socket, as this worker's own user: `sent`, `held`
    /// or `ended`. The message is written to the supervisor in the order of
    /// its `ticket`, and the answer is waited for after the next message may
    /// follow.
    fn send_to_job(&self, key: &str, text: &str, ticket: u64) -> Result<harness::Sent, PortError> {
        self.sends.wait(key, ticket);
        let posted = crate::ports::job_runner::live::check_key(key).and_then(|()| {
            crate::ports::job_runner::builtin::post(&self.config.send_dir().join(key), text)
                .map_err(|error| failed(format!("send to {key}: {error}")))
        });
        self.sends.done(key);
        posted?
            .answer()
            .map_err(|error| failed(format!("send to {key}: {error}")))
    }

    fn send_message(&self, number: u64, id: u64, key: &str, text: &str, ticket: u64) {
        let reply = match self.send_to_job(key, text, ticket) {
            Ok(sent) => Message::Reply {
                id,
                ok: serde_json::Value::from(match sent {
                    harness::Sent::Sent => "sent",
                    harness::Sent::Held => "held",
                    harness::Sent::Ended => "ended",
                }),
            },
            Err(error) => Message::Error {
                id,
                error: CallError::from_port(&error),
            },
        };
        self.answer(number, reply);
    }

    /// A reply goes back on the connection that carried the call.
    fn answer(&self, number: u64, message: Message) {
        let mut held = self.lock_writer();
        if let Some((n, writer)) = held.as_mut()
            && *n == number
        {
            let _ = writer.write_all(message.line().as_bytes());
        }
    }

    /// Forward a `launch`. One the runner refuses because the version the
    /// job must run with is gone gets that version installed again and is
    /// sent once more; when it cannot be, the error names the version.
    fn launch(
        &self,
        link: &Link,
        id: u64,
        key: String,
        order: crate::ports::job_runner::live::Order,
        token: Option<String>,
    ) -> Message {
        let call = || Message::Launch {
            id,
            key: key.clone(),
            order: Box::new(order.clone()),
            token: token.clone(),
        };
        let _picking = self
            .tools_gate
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let reply = self.forward(link, call());
        let gone = match &reply {
            Message::Error { error, .. } => error
                .message
                .split_once(runner::TOOLS_GONE)
                .map(|(_, version)| version.trim().to_string()),
            _ => None,
        };
        let Some(version) = gone else {
            return reply;
        };
        match self.ensure(link, &version) {
            Ok(()) => self.forward(link, call()),
            Err(reason) => {
                let error = failed(format!(
                    "launch {key}: tools version {version} is gone and {TOOLS_GONE_AGAIN}: {reason}"
                ));
                Message::Error {
                    id,
                    error: CallError::from_port(&error),
                }
            }
        }
    }

    /// Make sure `version` is installed: install it again from the tools
    /// repo the last deploy named. A version named with a `delegate` hash,
    /// from before `delegate` left yard, cannot be made again.
    fn ensure(&self, link: &Link, version: &str) -> Result<(), String> {
        let root = self
            .config
            .tools
            .as_ref()
            .ok_or("this host keeps no tools")?;
        let tools = Tools::new(root);
        if tools.has(version) {
            return Ok(());
        }
        if !tools::valid_name(version) {
            return Err(format!("{version:?} is not a tools version"));
        }
        let (repo, forbid) = tools.repo().ok_or("no tools repo recorded on this host")?;
        let sha = tools::version_sha(version);
        let made = self.install(link, &repo, sha, None, &forbid)?;
        if made != version {
            return Err(format!(
                "{repo} at {sha} is now version {made}: a version named with a delegate hash cannot be made again"
            ));
        }
        Ok(())
    }

    /// Install the tools repo `repo` at `sha`, as deploy `n` when there is
    /// one. On a split host the runner reads its clone and sends the tree;
    /// on a one-user host the worker reads the clone itself.
    fn install(
        &self,
        link: &Link,
        repo: &str,
        sha: &str,
        n: Option<u64>,
        forbid: &[String],
    ) -> Result<String, String> {
        let root = self
            .config
            .tools
            .as_ref()
            .ok_or("this host keeps no tools: worker.toml sets no `tools`")?;
        let tree: Vec<TreeEntry> = match self.split(link) {
            Some(_) => {
                // A GitHub token for the runner's one fetch, got here from
                // `yardd` with the worker's own: the runner holds none, the
                // worker's own never leaves this process, and `yardd`'s
                // `tools` carries none.
                let call = Message::ToolsTree {
                    id: 0,
                    repo: repo.to_string(),
                    sha: sha.to_string(),
                    github_token: Some(crate::ports::job_runner::LaneToken(
                        self.github_token(repo)?,
                    )),
                };
                let value = link.value(call).map_err(|e| e.to_string())?;
                serde_json::from_value(value).map_err(|e| format!("the runner's tree: {e}"))?
            }
            None => tools::tree_of(
                &self.config.host_git(Some(&self.token())),
                &self.config.clones,
                repo,
                sha,
            )?,
        };
        Tools::new(root).install(repo, sha, n, &tree, forbid)
    }

    /// A 1-hour GitHub token for `repo` from `yardd`, limited to reading
    /// the repo's contents (`yard gh-token --read-only`): what a lane's own
    /// git call gets, and all a fetch needs. The worker's own token is in
    /// this one process's environment; the worker's own GitHub set, which
    /// writes, is never asked for, since the token goes to the runner where
    /// jobs run.
    fn github_token(&self, repo: &str) -> Result<String, String> {
        use std::process::{Command, Stdio};
        let mut command = Command::new(&self.config.yard);
        command
            .args(["gh-token", "--read-only", "--repo", repo])
            .env("YARD_TOKEN", self.token())
            .env_remove("YARD_GIT_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(url) = &self.config.url {
            command.env("YARD_URL", url).env_remove("YARD_CONFIG");
        }
        let output = command
            .output()
            .map_err(|e| format!("{}: {e}", self.config.yard.display()))?;
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        match (output.status.success(), token.is_empty()) {
            (true, false) => Ok(token),
            _ => Err(format!(
                "yardd gave no GitHub token for {repo}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
        }
    }

    /// Remove each version no pending or running job names, keeping
    /// `current` and the newest few, and install again each version such a
    /// job names that is gone. `ended` is a job that just ended, which no
    /// longer counts whatever its dir says yet. Holds [`Worker::tools_gate`]
    /// throughout. Skipped when the runner cannot say which jobs are which.
    fn gc_tools(&self, link: &Link, ended: Option<&str>) {
        let Some(root) = &self.config.tools else {
            return;
        };
        let _alone = self
            .tools_gate
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let jobs = match self.jobs(link) {
            Ok(jobs) => jobs,
            Err(error) => {
                eprintln!("yard worker: tools GC skipped, listing the runner's jobs: {error}");
                return;
            }
        };
        let counting: Vec<&JobEntry> = jobs
            .iter()
            // A lost job's session may still run until its wait stops it.
            .filter(|job| {
                matches!(
                    job.state,
                    JobDirState::Pending | JobDirState::Running | JobDirState::Lost
                )
            })
            .filter(|job| Some(job.key.as_str()) != ended)
            .collect();
        let in_use: std::collections::HashSet<String> = counting
            .iter()
            .filter_map(|job| job.tools.clone())
            .collect();
        let running: Vec<String> = counting.iter().map(|job| job.key.clone()).collect();
        let running_on: std::collections::HashMap<&str, &str> = counting
            .iter()
            .filter_map(|job| Some((job.key.as_str(), job.tools.as_deref()?)))
            .collect();
        let tools = Tools::new(root);
        // A version a job runs that is gone and cannot be made again: each
        // job on it is failed, with the version named, rather than left
        // running on a dangling link.
        for version in &in_use {
            if tools.has(version) {
                continue;
            }
            let Err(reason) = self.ensure(link, version) else {
                continue;
            };
            let note = format!("tools version {version} is gone and {TOOLS_GONE_AGAIN}: {reason}");
            eprintln!("yard worker: {note}");
            for key in &running {
                if running_on.get(key.as_str()) != Some(&version.as_str()) {
                    continue;
                }
                let failed = link.value(Message::Fail {
                    id: 0,
                    key: key.clone(),
                    note: note.clone(),
                });
                if let Err(error) = failed {
                    eprintln!("yard worker: failing {key}, which runs tools {version}: {error}");
                }
            }
        }
        for version in tools.gc(&in_use) {
            eprintln!("yard worker: removed tools version {version}, which no job runs");
        }
    }

    /// Whether `order` is one this worker takes: the review worker takes
    /// only an order with a head to fetch, and a lane host's worker none.
    fn review_order(&self, order: &job_runner::live::Order) -> Result<(), PortError> {
        match (self.config.review, order.review.is_some()) {
            (false, false) | (true, true) => Ok(()),
            (true, false) => Err(failed(
                "the review worker takes only an order with a head to fetch".to_string(),
            )),
            (false, true) => Err(failed(
                "a lane host's worker takes no review order".to_string(),
            )),
        }
    }

    /// The review worker's launch (identities.md, the amendment of
    /// 2026-12-06). The runner first keeps the order, with no fetch token,
    /// and the worker answers `started` with the order's nonce and head, from
    /// which `yardd` writes the job's receipt. Only then does the worker ask
    /// `yardd` for the fetch token, naming the job, and send the launch again
    /// with it, which fetches the head and starts the job. A token refused,
    /// or a launch that fails after `started` went out, ends the job: it is
    /// stopped under its key, so it ends failed and the pass takes the
    /// normal retry.
    fn launch_review(
        &self,
        number: u64,
        link: &Link,
        id: u64,
        key: String,
        order: job_runner::live::Order,
        token: Option<String>,
    ) {
        let mut kept = order.clone();
        if let Some(review) = kept.review.as_mut() {
            review.fetch_token = None;
        }
        let reply = self.launch(link, id, key.clone(), kept, token.clone());
        let started = matches!(reply, Message::Started { .. });
        self.answer(number, reply);
        if !started {
            return;
        }
        // A job that runs already (a launch sent again) needs no second one.
        let found = link.value(Message::Find {
            id: 0,
            key: key.clone(),
        });
        if found.is_ok_and(|found| !found.is_null()) {
            return;
        }
        let Some(repo) = order.review.as_ref().map(|review| review.repo.clone()) else {
            return;
        };
        let issued = fetch_token_from(&self.config, &self.token(), &repo, &key);
        let launched = issued.and_then(|issued| {
            let mut order = order;
            if let Some(review) = order.review.as_mut() {
                review.fetch_token = Some(job_runner::LaneToken(issued));
            }
            match self.launch(link, id, key.clone(), order, token) {
                Message::Started { .. } => Ok(()),
                Message::Error { error, .. } => Err(failed(error.message)),
                other => Err(failed(format!("unexpected reply to launch: {other:?}"))),
            }
        });
        if let Err(error) = launched {
            eprintln!("yard worker: launching {key} after its start was answered: {error}");
            if let Err(error) = stop_named(link, &key) {
                eprintln!("yard worker: stopping {key}, which could not launch: {error}");
            }
        }
    }

    /// Where the branch yardd imported `ticket` on is kept: the worker's own
    /// root, which no lane can write.
    fn imported_file(&self, ticket: TicketId) -> PathBuf {
        self.config
            .bare()
            .join(".imported")
            .join(ticket.to_string())
    }

    fn record_imported(&self, ticket: TicketId, branch: &str) -> Result<(), PortError> {
        let file = self.imported_file(ticket);
        // Written whole under another name and renamed over the file, so a
        // crash leaves the old value or the new one, never a prefix of it.
        let temp = file.with_extension("tmp");
        let written = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&temp, branch))
            .and_then(|()| fs::rename(&temp, &file));
        written.map_err(|e| PortError::Failed {
            port: "git",
            message: format!("{}: {e}", file.display()),
        })
    }

    /// The branch yardd imported `ticket` on, if it did.
    fn imported(&self, ticket: TicketId) -> Option<String> {
        let text = fs::read_to_string(self.imported_file(ticket)).ok()?;
        Some(text.trim().to_string()).filter(|branch| !branch.is_empty())
    }

    /// A `git` call that writes to the remote: a push, a save or a delete.
    /// The runner, with the lane's token, writes the commit to send as a
    /// bundle; this process fetches it into its own bare repository and
    /// pushes from there with its own token, so no git that holds a token
    /// that can write runs where a lane can write (identities.md, ticket 16).
    /// A delete needs nothing of the lane's.
    ///
    /// A push waits for a rotate under way and takes the token it left; one
    /// that fails while a rotate replaced the token under it is run once
    /// more with the new one.
    fn write(
        &self,
        link: &Link,
        ticket: TicketId,
        base_branch: &str,
        call: GitCall,
        token: Option<String>,
    ) -> Result<serde_json::Value, PortError> {
        let first = {
            let _holding = self.gate.hold();
            let held = self.token();
            let rebound = self.rebound(link);
            let written = self.write_as(
                rebound.as_deref().unwrap_or(link),
                ticket,
                base_branch,
                call.clone(),
                token.clone(),
                &held,
            );
            (written, held)
        };
        match first {
            (Err(_), used) if used != self.token() => {
                let _holding = self.gate.hold();
                let now = self.token();
                let rebound = self.rebound(link);
                let link = rebound.as_deref().unwrap_or(link);
                self.write_as(link, ticket, base_branch, call, token, &now)
            }
            (written, _) => written,
        }
    }

    /// The link a push uses in place of its own: when a rotate hung its
    /// connection up while it waited for the token, the link of the
    /// connection that registered with the new token, so it lands with that
    /// token. `None` while its own link is alive.
    fn rebound(&self, own: &Link) -> Option<Arc<Link>> {
        if own.is_alive() {
            return None;
        }
        self.current_link
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|current| current.is_alive())
    }

    /// [`Worker::write`], pushing with the worker's token `worker_token`.
    fn write_as(
        &self,
        link: &Link,
        ticket: TicketId,
        base_branch: &str,
        call: GitCall,
        token: Option<String>,
        worker_token: &str,
    ) -> Result<serde_json::Value, PortError> {
        use crate::ports::git::live::bundle::{Bundled, Outgoing, PushTo, repo_of};
        let git_failed = |message: String| PortError::Failed {
            port: "git",
            message,
        };
        let json = |value: Result<serde_json::Value, serde_json::Error>| {
            value.map_err(|e| git_failed(e.to_string()))
        };
        let own = format!("yard/{ticket}");
        let bundle = |repo: &str, outgoing: Outgoing| -> Result<Option<Bundled>, PortError> {
            let call = GitCall::Bundle {
                repo: repo.to_string(),
                outgoing,
                whole: false,
            };
            let message = Message::Git {
                id: 0,
                ticket,
                base_branch: base_branch.to_string(),
                call,
                token: token.clone(),
            };
            match link.call(message)? {
                Message::Reply { ok, .. } => serde_json::from_value(ok)
                    .map_err(|e| git_failed(format!("the runner's bundle: {e}"))),
                Message::Error { error, .. } => Err(error.into_port("git")),
                other => Err(git_failed(format!(
                    "unexpected reply from the runner: {other:?}"
                ))),
            }
        };
        let worktree_repo = |worktree: &crate::ports::git::Worktree| {
            if worktree.branch != own {
                return Err(git_failed(format!(
                    "worktree {} is on {}, not {ticket}'s branch",
                    worktree.path.display(),
                    worktree.branch
                )));
            }
            repo_of(&self.config.worktrees, worktree, ticket)
        };
        let mut bare = LiveGit::new(self.config.bare(), self.config.bare());
        bare.main = base_branch.to_string();
        bare.credential_config = LiveGit::credential_config_from_env();
        bare.yard = Some(self.config.yard.clone());
        bare.url = self.config.url.clone();
        bare.token = Some(worker_token.to_string());
        // Everything the runner's bundle call and the push need checking runs
        // once the repository's lock is held (`push_bundled`): a push that
        // waited behind another ticket's finds, after the wait, its
        // connection gone or its ticket closed, and goes nowhere.
        let pushed =
            |repo: &str, outgoing: Outgoing, to: &dyn Fn(&Bundled) -> Result<PushTo, PortError>| {
                bare.push_bundled(repo, ticket, || {
                    if !link.is_alive() {
                        return Err(git_failed(format!(
                            "git for {ticket}: the connection that sent it has dropped"
                        )));
                    }
                    let Some(bundled) = bundle(repo, outgoing)? else {
                        return Ok(None);
                    };
                    let to = to(&bundled)?;
                    Ok(Some((bundled, to)))
                })
            };
        // A lane writes its worktree's config, so where its branch tracks is
        // checked against what yardd said: the branch it imported the ticket
        // on, or the ticket's own.
        let branch_to = |bundled: &Bundled| -> Result<PushTo, PortError> {
            match (self.imported(ticket), bundled.target.as_deref()) {
                (Some(imported), _) => Ok(PushTo::Imported(imported)),
                (None, None) => Ok(PushTo::Branch(own.clone())),
                (None, Some(target)) if target == own => Ok(PushTo::Branch(own.clone())),
                (None, Some(target)) => Err(git_failed(format!(
                    "{ticket}'s branch tracks {target}, which yardd never imported it on: \
                     refusing to push there"
                ))),
            }
        };
        let forced = |reference: String| move |_: &Bundled| Ok(PushTo::Forced(reference.clone()));
        let missing = || git_failed(format!("{ticket} has no worktree to push"));
        // As the runner does for its calls: nothing a dropped connection
        // carried starts.
        if !link.is_alive() {
            return Err(git_failed(format!(
                "git for {ticket}: the connection that sent it has dropped"
            )));
        }
        #[cfg(test)]
        self.pushed_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(worker_token.to_string());
        match call {
            GitCall::Push { worktree } => {
                let repo = worktree_repo(&worktree)?;
                let pushed = pushed(&repo, Outgoing::Head, &branch_to)?;
                json(serde_json::to_value(pushed.ok_or_else(missing)?))
            }
            GitCall::SaveWip { worktree } => {
                let repo = worktree_repo(&worktree)?;
                let to = forced(wip_ref(&own));
                let saved = pushed(&repo, Outgoing::Wip, &to)?;
                json(serde_json::to_value(saved.ok_or_else(missing)?))
            }
            GitCall::SaveClosed { repo } => {
                let to = forced(closed_ref(ticket));
                json(serde_json::to_value(pushed(&repo, Outgoing::Closed, &to)?))
            }
            GitCall::DeleteBranch { repo, imported } => json(serde_json::to_value(
                bare.delete_bare_branch(&repo, ticket, imported.as_deref())?,
            )),
            GitCall::DeleteClosed { repo } => json(serde_json::to_value(
                bare.delete_bare_closed(&repo, ticket)?,
            )),
            other => Err(git_failed(format!("not a write: {other:?}"))),
        }
    }

    /// The runner's reply to `call`, or an `error` saying why there is none.
    fn forward(&self, link: &Link, call: Message) -> Message {
        let id = call.id().unwrap_or_default();
        link.call(call).unwrap_or_else(|error| Message::Error {
            id,
            error: CallError::from_port(&error),
        })
    }
}

/// How long the review worker keeps asking for a fetch token its job's
/// receipt grants: `yardd` writes the receipt as it reads the worker's
/// `started`, which may come a moment after the request.
const FETCH_TOKEN_TRIES: [Duration; 6] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
    Duration::from_millis(1600),
];

/// A 1-hour `contents` read token for `repo`, for the job under `job`,
/// asked of `yardd` with the review worker's own `token`: by the network API
/// at `config.url` when it is set, else on the socket `config.socket` names,
/// which a review worker with no network API uses (identities.md section 1).
/// `yardd` gives it only from the job's receipt.
fn fetch_token_from(
    config: &WorkerConfig,
    token: &str,
    repo: &str,
    job: &str,
) -> Result<String, PortError> {
    if config.url.is_none() && config.socket.is_none() {
        return Err(failed(
            "the review worker has neither `socket` nor `url` to ask for its fetch token"
                .to_string(),
        ));
    }
    let mut last = None;
    for pause in FETCH_TOKEN_TRIES {
        std::thread::sleep(pause);
        let command = crate::cli::Command::GhToken {
            repo: repo.to_string(),
            workflows: false,
            read_only: false,
            job: Some(job.to_string()),
        };
        match ask_yardd(config, token, command) {
            Ok(issued) => return Ok(issued),
            Err(error) => last = Some(error),
        }
    }
    let error = last.unwrap_or_default();
    Err(failed(format!(
        "the fetch token for {repo}, job {job}: {error}"
    )))
}

/// The trimmed text of `command`'s answer, asked of `yardd` with `token`: by
/// the network API at `config.url` when it is set, else on the socket
/// `config.socket` names.
fn ask_yardd(
    config: &WorkerConfig,
    token: &str,
    command: crate::cli::Command,
) -> Result<String, String> {
    let request = crate::service::server::Request {
        command,
        stdin: String::new(),
        token: Some(token.to_string()),
    };
    let answered = match (&config.url, &config.socket) {
        (Some(url), _) => crate::service::server::ask_url(url, &request),
        (None, Some(socket)) => crate::service::server::ask(socket, &request),
        (None, None) => {
            return Err("the worker has neither `socket` nor `url` to ask yardd".to_string());
        }
    }
    .map_err(|error| error.to_string())?;
    Ok(answered.text.trim().to_string())
}

/// Stop the job `key` that `registered.stop` names. A check's base run
/// (`<check key>-base`) and rerun (`<check key>-rerun`) are stopped with
/// their check, which owns them. A key
/// that names no job kind was never launched by a worker: logged, and
/// nothing to stop.
fn stop_named(link: &Link, key: &str) -> Result<(), PortError> {
    let owner = key
        .strip_suffix("-base")
        .or_else(|| key.strip_suffix("-rerun"))
        .unwrap_or(key);
    match key_kind(owner) {
        Some(kind) => {
            let key = owner.to_string();
            link.value(Message::Cancel { id: 0, key, kind }).map(drop)
        }
        None => {
            eprintln!("yard worker: {key} names no job kind: not stopping it");
            Ok(())
        }
    }
}

/// Create the empty file `path` and its missing directories, then sync the
/// file and every directory above it, so the file survives a crash whichever
/// of those directories were just made, here or by an earlier call such as
/// [`ticket_lock`]. Returns the directories synced, innermost first.
pub(crate) fn write_tombstone(path: &Path) -> std::io::Result<Vec<PathBuf>> {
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

/// Where the job file `name`, one of [`FILES`], of the job under `key` is.
pub(crate) fn job_file(state: &Path, key: &str, name: &str) -> Option<PathBuf> {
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

pub(crate) fn failed(message: String) -> PortError {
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
    let config = WorkerConfig::load(&args.config)?;
    LiveGit::new(&config.clones, &config.worktrees)
        .check_host_identity()
        .map_err(|e| WorkerError::Git(e.to_string()))?;
    let mut worker = Worker::new(config)?;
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
