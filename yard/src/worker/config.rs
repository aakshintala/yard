//! The worker's config file, `worker.toml`, and its errors.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::ports::git::live::LiveGit;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{Harnesses, LiveConfig};
use crate::ports::job_runner::supervise::LEASE_CHECK;

use super::*;

/// `worker.toml`. The keys `url`, `lanes`, `builds`, `only_marked`,
/// `runner`, `lease`, `tools`, `bare`, `disks`, `min_avail_mem_pct`, `clear_below_gb`,
/// `max_mem_pressure`, `max_cpu_pressure`, `build_threads`, `check_env`, `test_threads`, `refuse_harness`, `review`, `socket`,
/// `remote`, `[role]` and `[skills]` are optional, each with the default its field
/// names; every other key is required and an unknown key is an error. A
/// relative path is read against the file's directory.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    /// `yardd`'s `[service] worker_listen` address, as `host:port`.
    pub(crate) yardd: String,
    /// This host's name in `yard.toml`'s `[hosts]`.
    pub host: String,
    /// The file holding this host's token.
    pub token_file: PathBuf,
    /// The `yard` binary, run as `yard supervise` to launch each job.
    pub(crate) yard: PathBuf,
    /// Where the worker keeps one dir per job.
    pub(crate) state: PathBuf,
    /// The root of the per-lane temp dirs the check runs with.
    pub(crate) check_tmp: PathBuf,
    /// The roots of this host's clones (`<clones>/owner/name`) and lane
    /// worktrees, where its `git` calls run.
    pub clones: PathBuf,
    pub(crate) worktrees: PathBuf,
    /// The `PATH` every job and check on this host runs with, and a bare
    /// harness program is looked up on. Required and not empty: nothing of
    /// the worker's or the runner's own `PATH` reaches a job (settings.md,
    /// "What a check runs with").
    #[serde(default)]
    pub path: String,
    /// Optional: this host's own ceiling on lanes and on builds. Absent is
    /// no ceiling; `yardd` takes the lower of this and its own cap.
    #[serde(default)]
    pub(crate) lanes: Option<u32>,
    #[serde(default)]
    pub(crate) builds: Option<u32>,
    /// Optional: this host's own ceiling on model jobs at once (worker.md
    /// section 6a). Absent, `yardd` takes `lanes` as the ceiling; on the
    /// review worker, absent is no job cap.
    #[serde(default)]
    pub(crate) jobs: Option<u32>,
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
    /// How often each job's supervisor reads the lease. Not a key of the
    /// file: always [`LEASE_CHECK`] but in tests, which shorten it to see
    /// a lease end in milliseconds.
    #[serde(skip, default = "lease_check")]
    pub(crate) lease_check: Duration,
    /// This host's update helper. Not a key of the file: always the default
    /// but in tests, whose fake helper has a folder of its own.
    #[serde(skip)]
    pub(crate) helper: crate::update_helper::Helper,
    /// Optional: where this host keeps its tools' versions, one dir each,
    /// written by the worker (`docs/design/worker.md`, section 9). Absent,
    /// or with no `[tools]` in yard.toml, each job starts unpinned.
    #[serde(default)]
    pub(crate) tools: Option<PathBuf>,
    /// Optional: by harness, the environment variable that harness reads
    /// its skills dir from. Each job's is set to `<its tools>/skills`. An
    /// empty name says the harness has none: its jobs' skills are unpinned.
    #[serde(default)]
    pub(crate) skills: std::collections::BTreeMap<String, String>,
    /// Optional: harness names this host runs no job on
    /// (`docs/design/harness.md`, section 1). Default none.
    #[serde(default)]
    pub refuse_harness: Vec<String>,
    /// Optional: the disks a build writes to besides the lanes disk, each
    /// with its floor (`docs/design/repos.md`, section 5). The lanes disk,
    /// `worktrees`, is guarded at 20 GB unless an entry names it.
    #[serde(default)]
    pub(crate) disks: Vec<crate::gauges::DiskFloor>,
    /// Optional: the floor on available memory, in percent. Default 10.
    #[serde(default = "crate::gauges::default_min_avail_mem_pct")]
    pub(crate) min_avail_mem_pct: u32,
    /// Optional: the ceiling on memory pressure, Linux only. Default none.
    #[serde(default)]
    pub(crate) max_mem_pressure: Option<u32>,
    /// Optional: the ceiling on the 10-second CPU pressure, Linux only
    /// (repos.md, Amendment 2026-12-12). Reread on `SIGHUP`. Default none.
    #[serde(default)]
    pub(crate) max_cpu_pressure: Option<u32>,
    /// Optional: the `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` each check
    /// on this host gets unless its `check_env` names them; none divides
    /// the cores by the `builds` cap (repos.md section 5). Reread on
    /// `SIGHUP`. Default none.
    #[serde(default)]
    pub(crate) build_threads: Option<u32>,
    /// Optional: free space on the lanes disk, in GB, under which `yardd`
    /// clears idle worktrees' build output before a launch (repos.md
    /// section 5). Default 30.
    #[serde(default = "crate::gauges::default_clear_below_gb")]
    pub(crate) clear_below_gb: u64,
    /// Optional: environment entries a check on this host gets, appended
    /// after the ones the repo's order brings: a name the check inherits, or
    /// `NAME=value`, which sets it and so overrides the repo's.
    #[serde(default)]
    pub(crate) check_env: Vec<String>,
    /// Optional: the `RUST_TEST_THREADS` each model job this worker
    /// launches gets, over any the order or the worker's own environment
    /// gives (worker.md section 6c). A check gets none. 0 sets nothing.
    /// Default 4.
    #[serde(default = "crate::config::default_test_threads")]
    pub(crate) test_threads: u32,
    /// Optional: `yardd`'s network API, as `https://<host>` or `http://` to
    /// a loopback address. Set on a host other than `yardd`'s: each job and
    /// each git command runs with it as `YARD_URL`, the lane's token as
    /// `YARD_TOKEN`, and no yard config path.
    #[serde(default, deserialize_with = "api_url")]
    pub url: Option<String>,
    /// Optional: `true` for the review worker (identities.md ticket 6). It
    /// registers with `scope.review` under a `worker:review` token, asks
    /// `socket` for each review's fetch token, and its runner fetches each
    /// review's head into a checkout under `worktrees`. It must leave `url`
    /// unset: `yardd` refuses this token over the network.
    #[serde(default)]
    pub(crate) review: bool,
    /// Optional, review worker only: `yardd`'s socket, which the worker asks
    /// for each fetch token. A review worker must set it with `url` unset,
    /// since `yardd` refuses its token over the network. The worker's user is
    /// in the socket's group; its runner's is not.
    #[serde(default)]
    pub(crate) socket: Option<PathBuf>,
    /// Optional: where a review runner fetches a repo from, as
    /// `<remote>/<owner>/<name>`. Default `https://github.com`.
    #[serde(default)]
    pub(crate) remote: Option<String>,
    /// Optional: the directory of the worker's own bare repositories, one
    /// per repo, which every push and remote delete goes from; `bare` in the
    /// lease's directory (`<state>/bare` when `lease` is unset) when absent.
    /// The worker makes it at start, mode 0700, and refuses to start when it
    /// is another user's or open to others (identities.md, ticket 16).
    #[serde(default)]
    pub(crate) bare: Option<PathBuf>,
    /// Optional: this is a role's runner config, and no worker's
    /// (`docs/design/worker.md` section 7).
    #[serde(default)]
    pub(crate) role: Option<crate::worker::runner::RoleRunner>,
}

pub(super) fn api_url<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let url = String::deserialize(deserializer)?;
    crate::config::check_url(&url)
        .map_err(|message| D::Error::custom(format!("url: {message}")))?;
    Ok(Some(url))
}

pub(super) fn runner_socket() -> PathBuf {
    PathBuf::from(RUNNER_SOCKET)
}

pub(super) fn lease_check() -> Duration {
    LEASE_CHECK
}

/// How the worker logs a refusal. Before its token is proven yardd says
/// only `refused` and logs why (contracts.md, the worker listener).
pub(super) fn refused_text(reason: &str) -> String {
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
        if let Some(role) = &mut config.role {
            role.rebase(base);
        }
        for disk in &mut config.disks {
            disk.path = base.join(&disk.path);
        }
        Ok(config)
    }

    /// What this host reads of its disks and memory now.
    pub(crate) fn gauges(&self) -> crate::gauges::Gauges {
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
            // Only a worker writes a lease, and a role runner has none.
            lease: self
                .role
                .is_none()
                .then(|| (self.lease(), self.lease_check)),
            yard: self.yard.clone(),
            path: self.path.clone().into(),
            state: self.state.clone(),
            briefs: PathBuf::new().into(),
            models: Default::default(),
            check: "false".to_string(),
            check_split: None,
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
            passed_test_pattern: None,
            running_test_pattern: None,
            test_report: None,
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
            sender_uid: self.role.as_ref().map(|role| role.uid),
            cache_max_gb: None,
            measure_build: false,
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
    pub(crate) fn lease(&self) -> PathBuf {
        self.lease
            .clone()
            .unwrap_or_else(|| self.state.join("lease"))
    }

    /// The root of the worker's bare repositories: `bare`, else `bare` in
    /// the directory of the lease, which is `state` when `lease` is unset.
    /// The lease's directory is one the worker writes, so an existing
    /// `worker.toml` whose `state` is the runner's, and that sets `lease` as
    /// INSTALL.md says, starts unchanged.
    pub(crate) fn bare(&self) -> PathBuf {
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
