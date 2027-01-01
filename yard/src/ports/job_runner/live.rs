//! The real job runner. Every job, a model job or the local check,
//! is launched by its own supervisor (`yard supervise`, see [`supervise`]):
//! a detached process that takes the job's lock, runs the command, enforces
//! the timeout and records how it ended. This process only starts
//! supervisors and reads what they wrote, so dying at any point loses no job
//! and never starts one twice.
//!
//! Each job has a dir under `state` named by the caller's idempotency key,
//! which is also its [`JobHandle`]. Its inputs are written once, before any
//! supervisor starts: built in a temp dir beside it, then renamed into place
//! whole. A job dir that already exists keeps its inputs; they are only read.
//! - `kind`: the job's kind.
//! - `prompt.md`: the prompt a model job is started with.
//! - `findings`: the ids of the findings the job was sent, as a JSON list. A
//!   verify job may only report these as open.
//! - Opted-in helpers get `out/`. Its identity is held in memory only.
//!   At completion `output-manifest.json` records kept names and
//!   sizes and skipped names and reasons; output transfer is separate.
//!
//! The supervisor writes `lock`, `stdout`, `stderr` and `exit` (see
//! [`supervise`]); its own errors go to `supervise.log`. A model job's
//! supervisor holds its harness itself and keeps the result in `record.json`
//! (see [`builtin`]); once the job has ended this runner writes its final
//! text to `text`, which is the job's log. For a check, `stdout` holds the check's output and
//! is its log, and `worktree` the lane it ran in. A failed check that names
//! failing tests runs them again in `<key>-base` when the repo sets
//! `check_tests`: a detached worktree at the base branch's tip, removed once
//! that run ends. Its `stdout` is its log. Before that, a check that failed
//! as a run is run again once in `<key>-rerun`, in the lane worktree on the
//! same head: its failed tests with `check_tests`, or the whole check when it
//! names none or the repo has no `check_tests` (D-424-1). Only the tests that
//! fail again go on to the base run. When none does yet the rerun failed, the
//! rerun's failed tests go on and its `stdout` is the check's log (t-1386).
//!
//! A supervisor that died with no `exit` written leaves a job that may still
//! run. Before it is recorded as `lost`, and so before the ticket can start
//! another, this runner kills every process in the supervisor's session, whose
//! id is the pid in `lock`, and sees the session empty, and removes the
//! check's or the activation's temp dir. An activation is not taken as ended
//! while its temp dir is left, however it ended: the removal is tried again.
//!
//! [`supervise`]: super::supervise

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::activation_tmp;
use super::builtin;
use super::compactions;
use super::fiber_env;
use super::reading::host_reading;
use super::scans::{failed_scans, scan_output};
use super::slot_waits;
use super::slots;
use super::supervise::{self, LOCKED, STOPPED, TIMED_OUT};
use super::{
    CheckEnd, CheckFailure, JobHandle, JobKind, JobModel, JobOutput, JobResult, JobRunner, JobSpec,
    JobState, LaneToken, NO_CHECK_LOG, Pick, QuotaView, Regenerate, SessionStop, SkillText,
    UNSENT_CHECK_LOG, Usage, check_log_line,
};
use crate::config::Harness;
use crate::ports::PortError;
use crate::ports::git::live::LiveGit;
use crate::ports::github::{FailedTestPattern, RUNNING_TEST_PATTERN, TestPatterns, failed_tests};
use crate::ports::job_runner::test_report::Report;
use crate::store::{Finding, TicketKind};
use crate::types::{TicketId, Tier};

const STATUS: &str = "/status";
const TEXT: &str = "/result/text";
const INPUT_TOKENS: &str = "/result/usage/inputTokens";
const OUTPUT_TOKENS: &str = "/result/usage/outputTokens";
const CACHE_READ_TOKENS: &str = "/result/usage/cacheReadTokens";
const CACHE_WRITE_TOKENS: &str = "/result/usage/cacheWriteTokens";
const COST_USD: &str = "/result/costUsd";
const COST_ESTIMATED: &str = "/result/costEstimated";

/// The environment names a check inherits. Everything else in this process's
/// environment, which may hold secrets, is left out.
pub(crate) const CHECK_ENV: [&str; 6] =
    ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];

/// The environment names a command under `yard slot run` does not inherit
/// from its caller: a lane's Fiber session, which makes Fiber's own hub tests
/// fail with `from_session` when they run inside one, and where the caller's
/// job records its slot waits, which the command's own are no part of.
pub(crate) const SLOT_RUN_DROPPED_ENV: [&str; 3] = [
    "FIBER_SESSION_ID",
    "FIBER_HUB_SESSION",
    super::slot_waits::ENV,
];

/// The rustc wrapper cargo uses in `cwd`, from the environment `env` gives
/// and then the cargo config files, nearest first: those in `cwd` and its
/// ancestors, then the one in cargo's home. In each `.cargo` directory cargo
/// reads `config` when it exists and `config.toml` only otherwise. A wrapper
/// from a config file that has a path separator and is relative is made
/// absolute against the directory above that `.cargo`, as cargo does. `None`
/// when none names one, or the nearest one that names it leaves it empty.
fn rustc_wrapper(cwd: &Path, env: &impl Fn(&str) -> Option<OsString>) -> Option<String> {
    for name in ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"] {
        if let Some(value) = env(name) {
            return Some(value.to_string_lossy().into_owned()).filter(|value| !value.is_empty());
        }
    }
    let home = env("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env("HOME").map(|home| Path::new(&home).join(".cargo")));
    let dirs = cwd.ancestors().map(|dir| dir.join(".cargo")).chain(home);
    for dir in dirs {
        let file = dir.join("config");
        let file = if file.exists() {
            file
        } else {
            dir.join("config.toml")
        };
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(config) = text.parse::<toml::Table>() else {
            continue;
        };
        let wrapper = config
            .get("build")
            .and_then(|build| build.get("rustc-wrapper"))
            .and_then(toml::Value::as_str);
        if let Some(wrapper) = wrapper {
            let path = Path::new(wrapper);
            let from = dir.parent().filter(|_| {
                path.is_relative() && path.components().count() > 1 && !wrapper.is_empty()
            });
            return Some(match from {
                Some(from) => from.join(path).to_string_lossy().into_owned(),
                None => wrapper.to_string(),
            })
            .filter(|wrapper| !wrapper.is_empty());
        }
    }
    None
}

/// Write a cargo config with an empty rustc wrapper into `root`. Every cargo
/// config search from a directory under `root` stops there, so no check a
/// test runs under `root` finds the machine's own sccache in
/// `~/.cargo/config.toml` and starts the shared server under a `TMPDIR` the
/// test deletes. `RUSTC_WRAPPER` is not one of `CHECK_ENV`, so a check sees
/// it only when the test's `check_env` names it.
#[cfg(test)]
pub(crate) fn no_rustc_wrapper(root: &Path) {
    fs::create_dir_all(root.join(".cargo")).unwrap();
    fs::write(
        root.join(".cargo/config.toml"),
        "[build]\nrustc-wrapper = \"\"\n",
    )
    .unwrap();
}

/// The sccache a check run in `cwd` may use: the one `rustc_wrapper` names for
/// `cwd`, or for any directory under it with a `.cargo` of its own, since the
/// check's shell may `cd` there before it runs cargo. Hidden directories are
/// not searched.
fn sccache_wrapper(cwd: &Path, env: &impl Fn(&str) -> Option<OsString>) -> Option<String> {
    let is_sccache = |wrapper: &String| Path::new(wrapper).file_name() == Some("sccache".as_ref());
    let mut dirs = vec![cwd.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        if (dir == cwd || dir.join(".cargo").is_dir())
            && let Some(wrapper) = rustc_wrapper(&dir, env).filter(is_sccache)
        {
            return Some(wrapper);
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_dir && !name.starts_with('.') && name != "target" {
                dirs.push(entry.path());
            }
        }
    }
    None
}

/// How long a supervisor may take to lock its job dir once started.
const LOCK_WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);
/// How often a wait on a job asks the host whether its supervisor still
/// runs: each ask starts `ps`, so it is not done at every [`POLL`].
const LIVENESS: Duration = Duration::from_secs(1);

/// When a wait asks whether the supervisor lives: at once, then at most
/// once a [`LIVENESS`]. It is told the time since the wait began, so a test
/// gives it the times and never waits for them.
#[derive(Default)]
struct AskAlive {
    next: Duration,
}

impl AskAlive {
    fn due(&mut self, elapsed: Duration) -> bool {
        let due = elapsed >= self.next;
        if due {
            self.next = elapsed + LIVENESS;
        }
        due
    }
}
/// How long a stop waits for a `builtin` job's supervisor to stop its
/// harness and record the end, before its session is killed.
const CTL_STOP_WAIT: Duration = Duration::from_secs(15);
/// How long a lost job's session has to end after each signal.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// Every field of a model job's result this adapter reads, as JSON pointers
/// into the `record.json` its supervisor writes (see [`builtin`]), beside
/// the harness facts under `/yard`. Of these, the cache counts and the cost
/// are optional: a record without them, or with one that is malformed,
/// leaves that field unknown.
#[cfg(test)]
pub(crate) const RECORD_FIELDS: [&str; 8] = [
    STATUS,
    TEXT,
    INPUT_TOKENS,
    OUTPUT_TOKENS,
    CACHE_READ_TOKENS,
    CACHE_WRITE_TOKENS,
    COST_USD,
    COST_ESTIMATED,
];

/// The model a kind of job runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// A model id as its harness takes it, such as `fiber/codex/gpt-6-luna`.
    pub model: String,
    /// `low`, `medium`, `high`, `xhigh` or `max`; the model's default when
    /// absent.
    pub effort: Option<String>,
    /// The model family, named in config. A review or verify job never runs
    /// on a family recorded on the ticket's build and fix jobs, which wrote
    /// the change.
    pub family: String,
    /// The subscription the model draws on.
    pub provider: String,
    /// A limit inside the provider that applies to this model alone: the
    /// entry reads that limit's quota reading, not the provider's.
    pub quota_key: Option<String>,
    /// The resolved serving harness for ticket-mark comparisons. Input may
    /// carry an older entry label; the live runner resolves it before a pick.
    pub harness: Option<String>,
    /// As good as the entry before it: a pick may take either, by pace
    /// (models.md section 3).
    pub equal: bool,
}

impl Model {
    /// The entry as an order carries it: `<model>:<effort>`.
    pub(super) fn name(&self) -> String {
        match &self.effort {
            Some(effort) => format!("{}:{effort}", self.model),
            None => self.model.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveConfig {
    /// The `yard` binary, run as `yard supervise` to launch each job.
    pub yard: PathBuf,
    /// The `PATH` model jobs and the check run with: `[jobs] path`, or the
    /// worker's own file's `path`. Nothing of this process's own `PATH`
    /// reaches a job. The runner puts the directory of the `yard` it runs
    /// first on it, so a job's plain `yard` is that build (t-1105).
    pub path: OsString,
    /// Where the runner keeps one dir per job.
    pub state: PathBuf,
    /// The installed brief templates, one `<kind>.md` per model job kind:
    /// `[jobs] briefs`, with the repo's own `briefs` over it file by file.
    pub briefs: crate::briefs::Briefs,
    /// The list of each model job kind at each ticket tier, in preference
    /// order. A kind with none for a tier cannot start.
    pub models: HashMap<(JobKind, Tier), Vec<Model>>,
    /// The repo's check command, run with `/bin/sh -c` in the worktree.
    pub check: String,
    /// The repo's `check_build` and `check_test`, when it splits its check;
    /// `check` is then the two as one line.
    pub check_split: Option<super::CheckSplit>,
    /// The repo's command that runs the tests named in its arguments. A
    /// failed check's failing tests run again with it on the base branch,
    /// and with none set a failed check gets no base run.
    pub check_tests: Option<String>,
    /// The repo's `format` command: a build or fix job's order carries it,
    /// and the job's supervisor runs it in the worktree as the job ends
    /// ([`Order::format`]). `None`: nothing runs.
    pub format: Option<String>,
    /// The repo's base branch. A failed check's failing tests run again on
    /// the tip of `origin/<base_branch>` as last fetched.
    pub base_branch: String,
    /// The clones and lane worktrees roots, as the git adapter has them.
    pub clones: PathBuf,
    pub worktrees: PathBuf,
    /// The root of the temp directories checks and activations run with, one
    /// each.
    pub check_tmp: PathBuf,
    /// Environment names the check inherits besides the built-in list
    /// (`PATH`, `HOME`, `USER`, `LANG`, `CARGO_HOME`, `RUSTUP_HOME`), and
    /// `NAME=value` entries it is given.
    pub check_env: Vec<String>,
    /// How long a check may run before it is killed and fails.
    pub check_timeout: Duration,
    /// How long a failed check's base run may run before it is killed.
    pub base_timeout: Duration,
    /// The repo's `failed_test_pattern`: regexes whose first group names a
    /// failed test in the check's log. `None`: the libtest line.
    pub failed_test_pattern: Option<TestPatterns>,
    /// The repo's `passed_test_pattern`: regexes whose first group names a
    /// passing test in a rerun's log. `None`: libtest's `... ok` line.
    pub passed_test_pattern: Option<TestPatterns>,
    /// The repo's `cache_max_gb`: a slot directory over it is removed before
    /// the next build in it. `None`: no cap.
    pub cache_max_gb: Option<u64>,
    /// Whether a model job's end measures the build output left in its
    /// worktree ([`Order::measure_build`]): set for a repo whose
    /// `job_build_dir` is not `worktree` (repos.md section 6).
    pub measure_build: bool,
    /// The repo's `running_test_pattern`: a regex whose first group names a
    /// test still running when a check was killed at its timeout. `None`:
    /// libtest's `has been running for over 60 seconds` line.
    pub running_test_pattern: Option<String>,
    /// The repo's `test_report`: the JUnit file, from the checkout's root,
    /// a check run's failed and passed tests are read from. `None`: the log.
    pub test_report: Option<String>,
    /// The host's build cap a check's order recorded, which sets its
    /// threads ([`CheckOrder::builds`]). `None` for a config's own checks.
    pub builds: Option<u32>,
    /// How long a model job may run before it is cancelled and fails: `None`
    /// for no limit. A worker sets none: each order brings its own.
    pub job_timeout: Option<Duration>,
    /// `[jobs] session_keep_days`: the days a harness keeps a lane
    /// session's file.
    pub session_keep_days: u64,
    /// The host's lease file, which each supervisor holds its job to
    /// (`yard supervise --lease`): a worker's `<state>/lease`. `None` in
    /// `yardd`, whose own jobs hold no lease. Beside it, how often each
    /// supervisor reads it: [`supervise::LEASE_CHECK`] but in tests, which
    /// shorten it to see a lease end in milliseconds.
    pub lease: Option<(PathBuf, Duration)>,
    /// The harnesses model jobs run in, and the ones this host refuses.
    pub harness: Harnesses,
    /// The yard config the git credential helper reads: on `yardd`'s own
    /// host the one it was started with; on a worker `$YARD_CONFIG`, if any.
    pub credential_config: Option<PathBuf>,
    /// On another host: the network API's address, which every job and git
    /// process gets as `YARD_URL` in place of a config path.
    pub url: Option<String>,
    /// The lane's token, which jobs and git get as `YARD_TOKEN` beside
    /// `url`. Never written to disk.
    pub token: Option<String>,
    /// In `yardd`: the address of its own network API, which every job
    /// with a lane token, an activation's too, gets as `YARD_URL` with no
    /// `YARD_CONFIG`, so its `yard` reaches `yardd` as the lane and never
    /// by the socket, where `yardd`'s own user is admin. `Err` says why the
    /// config gives none, and such a job does not start. `None` on a
    /// worker, whose `url` does this.
    pub api_url: Option<Result<String, String>>,
    /// A builtin job's supervisor takes a `send` on its `ctl` from its own
    /// user too (`yard supervise --own-uid-sends`): the worker that writes
    /// to it is the jobs' user, as under a runner that is not confined
    /// (`docs/design/harness.md` section 2, "The path").
    pub own_uid_sends: bool,
    /// Where a builtin job's supervisor also listens, as `<dir>/<key>`
    /// (`yard supervise --send-socket`): a directory the worker enters when
    /// it cannot enter the job's own. `None` where `ctl` is reached.
    pub send_dir: Option<PathBuf>,
    /// The one user a builtin job's supervisor takes a `send` from, on `ctl`
    /// and on `send_dir`'s socket (`yard supervise --sender-uid`), over
    /// `own_uid_sends`: a role runner's, `yardd`'s user.
    pub sender_uid: Option<u32>,
    /// The `RUST_TEST_THREADS` every model job but an activation runs with,
    /// set over the order's environment and the host's (worker.md section
    /// 6c). A check gets none. 0 sets nothing.
    pub test_threads: u32,
}

/// What a job on `yardd`'s own host is given to reach it as its token
/// says: the network API at `url`, and no `YARD_CONFIG`, which would send
/// its `yard` to the socket, where `yardd`'s own user is admin.
/// The environment of a helper job of activation `activation`
/// (`docs/design/harness.md`, section 1): its parent's id and the mark that
/// makes the `yard` it runs refuse every write. It never holds `YARD_TOKEN`.
/// A job a caller ran outside any activation (t-1211) comes as id 0 and
/// gets the mark alone.
pub(crate) fn helper_env(activation: i64) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if activation != 0 {
        env.push(("YARD_ACTIVATION".to_string(), activation.to_string()));
    }
    env.push(("YARD_DELEGATED".to_string(), "1".to_string()));
    env
}

/// The mark in a helper's order that it holds a token of its own and runs
/// with its key: one started with `--slot`, for its builds (t-1224), or one
/// of a role on another machine, to reach `yardd` over its relay (t-3254).
pub(crate) const SLOT_HELPER: &str = "YARD_SLOT_HELPER";

/// Default git settings for a `--slot` helper: ordinary pushes to `origin`
/// are redirected, but a job can change or clear these settings. The
/// credential boundary, not this configuration, prevents GitHub writes.
pub(crate) const NO_PUSH: [(&str, &str); 7] = [
    ("GIT_CONFIG_COUNT", "3"),
    (
        "GIT_CONFIG_KEY_0",
        "url./yard-helper-may-not-push.pushInsteadOf",
    ),
    ("GIT_CONFIG_VALUE_0", ""),
    // `pushInsteadOf` is ignored by a remote with an explicit `pushurl`, so
    // `origin`'s list is emptied and pointed at nothing too.
    ("GIT_CONFIG_KEY_1", "remote.origin.pushurl"),
    ("GIT_CONFIG_VALUE_1", ""),
    ("GIT_CONFIG_KEY_2", "remote.origin.pushurl"),
    ("GIT_CONFIG_VALUE_2", "/yard-helper-may-not-push"),
];

/// Whether `order` is a helper's started with `--slot`.
pub(crate) fn slot_helper(order: &Order) -> bool {
    order.kind == JobKind::Helper && order.env.iter().any(|(name, _)| name == SLOT_HELPER)
}

/// [`helper_env`] for the activation a helper's order names: `YARD_DELEGATED`
/// is set whatever the order holds.
fn helper_env_of(order: &Order) -> Vec<(String, String)> {
    let activation = order
        .env
        .iter()
        .find(|(name, _)| name == "YARD_ACTIVATION")
        .map(|(_, value)| value.clone());
    let mut env = vec![("YARD_DELEGATED".to_string(), "1".to_string())];
    if let Some(activation) = activation {
        env.push(("YARD_ACTIVATION".to_string(), activation));
    }
    env
}

/// The `YARD_URL` of a job in a role's own account: `yardd`'s local socket,
/// even where the config it reads sets `[client] url`. Its token is refused
/// over the network (`docs/design/identities.md`, section 3).
pub(crate) const SOCKET_URL: &str = "socket";

pub(crate) fn reach_at(command: &mut Command, url: &str) {
    command.env("YARD_URL", url).env_remove("YARD_CONFIG");
}

/// `[harness]` as config sets it, the idle windows of a `builtin` one, and
/// the harnesses a host runs no job on (`worker.toml`'s `refuse_harness`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Harnesses {
    pub table: std::collections::BTreeMap<String, Harness>,
    pub idle_secs: u64,
    pub tool_idle_secs: u64,
    pub refuse: Vec<String>,
    /// `[session_log]`'s removals and cuts.
    pub session_log: crate::session_log::LogRules,
}

impl Harnesses {
    /// The harness that serves `entry`, a model name with its effort when
    /// it has one.
    fn serving(&self, entry: &str) -> Option<HarnessOrder> {
        let (model, effort) = split_effort(entry);
        let (name, harness) = self.table.iter().find(|(_, h)| h.serves(model))?;
        Some(HarnessOrder {
            name: name.clone(),
            program: harness.program.clone(),
            model: model.to_string(),
            effort: effort.map(String::from),
            idle_secs: self.idle_secs,
            tool_idle_secs: self.tool_idle_secs,
            session_log: self.session_log.clone(),
            carries_env: harness.carries_env,
        })
    }
}

/// The harness a model job runs in, as its order carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HarnessOrder {
    /// Its `[harness.<name>]`.
    pub(crate) name: String,
    pub(crate) program: String,
    /// The model, without its effort.
    pub(crate) model: String,
    /// The entry's effort, which the harness is started with.
    #[serde(default)]
    pub(crate) effort: Option<String>,
    pub(crate) idle_secs: u64,
    pub(crate) tool_idle_secs: u64,
    /// `[session_log]`'s removals and cuts, which the supervisor applies to
    /// the events it writes. The defaults in older orders.
    #[serde(default)]
    pub(crate) session_log: crate::session_log::LogRules,
    /// Whether the harness gives its session the job's environment
    /// (`[harness.<name>] carries_env`). When it does not, the supervisor
    /// puts the lane's token in a file in the job dir and tells the session
    /// in its prompt how to end the job (`docs/design/harness.md`,
    /// section 1). Older orders: yes.
    #[serde(default = "carries")]
    pub(crate) carries_env: bool,
}

fn carries() -> bool {
    true
}

/// A `--model` argument as the model and the `:<effort>` an entry may add.
fn split_effort(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once(':') {
        Some((model, effort)) if ["low", "medium", "high", "xhigh", "max"].contains(&effort) => {
            (model, Some(effort))
        }
        _ => (name, None),
    }
}

/// Everything policy decides about one job, resolved where the job is asked
/// for: what [`LiveJobRunner::prepare`] returns and [`LiveJobRunner::launch`]
/// starts. A worker launches it with no models, briefs or repo table of its
/// own. Kept in the job dir as `order.json`, so whoever waits on the job later
/// reads the check's settings from there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// For a job on another host: the failed check's log. Its job dir gets it
    /// as [`CHECK_LOG`], and the prompt's [`UNSENT_CHECK_LOG`] becomes the line
    /// naming that file. A worker before this field leaves the prompt as is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_log: Option<String>,
    /// Resolved bounded helper output limits; absent unless opted in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) outputs: Option<OutputLimits>,
    pub(crate) kind: JobKind,
    /// Whether this is an edit job, absent on orders from older senders.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) edit: bool,
    /// The job's ticket. `None` (`null`) for a job with no ticket, such as
    /// an activation, whose key starts `t-0-`: `TicketId` refuses `t-0`.
    #[serde(default)]
    pub(crate) ticket: Option<TicketId>,
    pub worktree: PathBuf,
    /// The ids of the findings the job is sent.
    pub(crate) findings: Vec<i64>,
    /// A model job's filled brief.
    #[serde(default)]
    pub(crate) prompt: Option<String>,
    /// A model job's `--model` argument, effort included.
    #[serde(default)]
    pub(crate) model: Option<String>,
    /// A check's settings.
    #[serde(default)]
    pub(crate) check: Option<CheckOrder>,
    /// How long a model job may run, counted from when its supervisor took
    /// the job dir, before it is cancelled and fails. `None`: no limit.
    #[serde(default)]
    pub(crate) job_timeout_ms: Option<u64>,
    /// The key of an ended model job on this host whose harness session
    /// this job resumes with `prompt`, instead of starting a new session.
    #[serde(default)]
    pub(crate) resume: Option<String>,
    /// Variables set in a model job's environment: `YARD_ACTIVATION` for
    /// an activation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) env: Vec<(String, String)>,
    /// For a model job but an activation: the `check_env` entries that name
    /// `RUST_TEST_THREADS`, the repo's then the host's. Any one keeps the
    /// host's `test_threads` off the job, which gets what the entries give it
    /// instead, as a check would (worker.md section 6c).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) thread_env: Vec<String>,
    /// How long the order stays valid, in seconds, counted by the worker
    /// from the moment its `launch` arrived: one not started by then starts
    /// nothing (`docs/design/worker.md` section 5). `None`, in older orders:
    /// no limit.
    #[serde(default)]
    pub(crate) start_within_secs: Option<u64>,
    /// The lane or role token the job runs with: put in its environment as
    /// `YARD_TOKEN` and never written to the job dir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token: Option<LaneToken>,
    /// The tools version the job runs with, as its host's runner chose it:
    /// the job dir gets a [`TOOLS_LINK`] to it, and the job's `PATH`,
    /// `YARD_TOOLS` and skills variables read through that link
    /// (`docs/design/worker.md`, section 9). `None`: the job is unpinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tools: Option<OrderTools>,
    /// Whether `yardd` has `[tools]` set: the host's runner pins a new job
    /// to a tools version only then. Absent: no, the job starts unpinned
    /// whatever the host keeps (`docs/design/worker.md`, section 9).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) pin_tools: bool,
    /// For a review, behaviour or verify job sent to the review worker
    /// (identities.md ticket 6): what its runner fetches into a checkout of
    /// its own, which the job then runs in. `None` for every other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) review: Option<ReviewOrder>,
    /// A model job's harness. A model job whose order names none does not
    /// start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) harness: Option<HarnessOrder>,
    /// For a job of a lane's author session: what the supervisor gives the
    /// session again when the harness compacts it (`docs/design/pipeline.md`,
    /// section 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) restore: Option<String>,
    /// The context size the harness compacts the session at, where the
    /// harness takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) compact_window_tokens: Option<u64>,
    /// The days the harness keeps the lane session's file, `[jobs]
    /// session_keep_days`, for a job of a lane's author session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_keep_days: Option<u64>,
    /// The build slot a check holds, from 1: it runs in that slot's
    /// checkout with `check_env` filled for it (repos.md section 3). `None`
    /// for every other job, and for a check started with no slot, which
    /// runs in the lane's worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) slot: Option<u32>,
    /// The commit a check checks: its slot's checkout is checked out there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) head: Option<crate::types::CommitSha>,
    /// A build or fix job's repo `format` command: its supervisor runs it
    /// with `/bin/sh -c` in the worktree once the model's session ends, and
    /// before yard commits the job's change, so the change is committed
    /// formatted (pipeline.md section 1). When the job made a commit of its
    /// own and left nothing uncommitted, what the formatter changes is
    /// amended into that commit. A run that fails writes one line to the
    /// job's log ([`FORMAT_NOTE`]) and fails nothing. `None` for every other
    /// job, for a merge repair, and for a repo with no `format`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) format: Option<String>,
    /// A model job's `ending.md` brief, unfilled: what a session that does
    /// not get the job's environment is told so it can end its job, filled
    /// in by its supervisor with the job's key, token file and address.
    /// `None` for a job that runs no model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ending: Option<String>,
    /// A model job's `every-job.md` brief: the supervisor ends the prompt
    /// with it on every harness, after `ending`, whatever the prompt is
    /// (a resume's included). `None` for a job that runs no model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) every_job: Option<String>,
    /// An activation's fixed part, framed (`docs/design/roles.md`, section
    /// 6, "The cached block"): on Claude Code the supervisor appends it to
    /// the system prompt, where it is cached across sessions; on another
    /// harness it goes first in the prompt. `None` for a resume, which
    /// keeps the system prompt its session started with, and for every
    /// other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) system: Option<String>,
    /// A cache warm-up ([`super::ActivationJob::warm_up`]): no every-job
    /// brief, and the session takes one turn and is not kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) warm_up: bool,
    /// An activation's Claude Code settings, JSON: the owner's auto-mode
    /// rules and the authority file ([`super::ActivationJob::auto_mode_settings`]).
    /// On Claude Code the supervisor writes them to `settings.json` in the
    /// job's directory, with `cleanupPeriodDays` merged in when the order
    /// keeps its session, and passes that file with `--settings`, which
    /// Claude Code takes once (`docs/design/harness.md`, "An activation's
    /// launch"). `None` for every other job: a lane or a job never ratifies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) auto_mode_settings: Option<String>,
    /// Claude Code tool names for an activation; absent keeps defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) role_tools: Option<Vec<String>>,
    /// An activation's owner messages
    /// ([`super::ActivationJob::owner_messages`]), given after the prompt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) owner_messages: Vec<String>,
    /// The most input plus output tokens a model job may use: a builtin
    /// job's supervisor stops it once its turns reach this. `None`: no
    /// limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token_limit: Option<u64>,
    /// Whether the job's runner measures the build output left in
    /// `worktree` when the job ends, and reports it as
    /// [`super::Usage::worktree_build_mb`] (repos.md section 6,
    /// `worktree_build_gb`). Set for a lane's model job in a repo whose
    /// `job_build_dir` is `slot` or `slot_copy`: its builds belong in a
    /// slot, so output in the worktree is left behind. Absent: no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) measure_build: bool,
    /// The harness session `resume` continues, for a runner that never ran
    /// that job: the first session on a subject after its role was given an
    /// account, whose saved conversation was copied to the account's home
    /// (roles.md section 7). The runner's own record of the job, where it
    /// has one, goes first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resume_session: Option<String>,
    /// The session's policy files, where `yardd` keeps them and the role
    /// reads them. `None`: the supervisor writes its own from `system` and
    /// `auto_mode_settings`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) policy: Option<PolicyFiles>,
}

/// Files a session starts with that its role may read but not change, in a
/// folder `yardd` owns (roles.md section 7).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PolicyFiles {
    /// Claude Code's `--settings` file: the role's hooks, permission mode
    /// rules and retention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) settings: Option<PathBuf>,
    /// The fixed part of the brief, the charter and authority file in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) system: Option<PathBuf>,
}

impl Order {
    /// The ticket part of the job's key: `t-<n>`, or `t-0` for a job with
    /// no ticket.
    pub(crate) fn key_ticket(&self) -> String {
        self.ticket.unwrap_or(TicketId(0)).to_string()
    }
}

/// The tools a job is pinned to: the version's dir, and the variables each
/// harness on the host reads its skills dir from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OrderTools {
    pub(crate) dir: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) skills: Vec<String>,
}

/// The link in a pinned job's dir to its tools version. A `yard job retool`
/// replaces it whole.
pub(crate) const TOOLS_LINK: &str = "tools";

/// What a check's base run's key adds to the check's.
pub(crate) const BASE_SUFFIX: &str = "-base";

/// A check-machine fallback's combined remote and local evidence. The raw
/// stdout files remain intact; workers expose this as the ordinary log.
pub(crate) const MACHINE_LOG: &str = "machine-stdout";

/// The suffix of a failed check's rerun's job dir: `<check key>-rerun`.
pub(crate) const RERUN_SUFFIX: &str = "-rerun";

/// Whether `log`, a check result's log, is its rerun's and not its own: the
/// runner's `<check key>-rerun/stdout`, or yardd's copy of a worker's,
/// `<check key>/rerun/stdout`. The result's failed tests are then the
/// rerun's, and its flaky ones are not failed in that log (t-1386).
pub(crate) fn is_rerun_log(log: &str) -> bool {
    let dir = Path::new(log).parent().and_then(Path::file_name);
    dir.and_then(|name| name.to_str())
        .is_some_and(|name| name == "rerun" || name.ends_with(RERUN_SUFFIX))
}

/// What a failed check leaves after its rerun
/// ([`LiveJobRunner::after_rerun`]).
struct AfterRerun {
    failed: Vec<String>,
    flaky: Vec<String>,
    /// The log that says `failed` failed.
    log: PathBuf,
}

/// The commit a review runner fetches, and from where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewOrder {
    /// The repo, `owner/name`.
    pub repo: String,
    /// The pushed head the job judges.
    pub commit: crate::types::CommitSha,
    /// The repo's base branch, fetched beside it for the diff.
    pub base_branch: String,
    /// The private ref the head was saved under before its first push
    /// (`refs/yard/wip/<branch>`). The review worker fetches it, and takes
    /// the head from it only when it names `commit`; a head already pushed
    /// is fetched by its sha. `None`, in older orders: the sha alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wip_ref: Option<String>,
    /// A kept, unpublished head, as a base64 git bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    /// Whether a push already carried `commit` to its branch. When it did
    /// not, the head is only on `wip_ref`: a missing ref, or one at another
    /// commit, fails the order as a host error and the sha is never
    /// fetched in its place. Absent, in older orders: not published.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub published: bool,
    /// A 1-hour `contents` read token the review worker asked `yardd` for
    /// and adds as it forwards the launch: set only in the `git fetch`'s
    /// environment, and never written to disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_token: Option<LaneToken>,
    /// The nonce `yardd` made for this launch and keeps on the job's row:
    /// the review worker answers `started`, `find` and `result` with it and
    /// the head, and `yardd` writes the job's receipt only when both are the
    /// row's (identities.md, the amendment of 2026-12-06). It grants
    /// nothing by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

/// How long an order `yardd` sends stays valid.
pub(crate) const START_WITHIN_SECS: u64 = 60;

/// The repo's check settings a check job runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CheckOrder {
    /// A named failure from a check machine. Its local job begins at rerun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) first: Option<super::CheckRerun>,
    pub(crate) check: String,
    pub(crate) check_tests: Option<String>,
    pub(crate) base_branch: String,
    pub(crate) check_timeout_ms: u64,
    pub(crate) check_env: Vec<String>,
    /// The base run's timeout. Absent, in older orders: the check's.
    #[serde(default)]
    pub(crate) base_timeout_ms: Option<u64>,
    /// The repo's `failed_test_pattern`. Absent: the libtest line.
    #[serde(default)]
    pub(crate) failed_test_pattern: Option<TestPatterns>,
    /// The repo's `passed_test_pattern`. Absent: libtest's `... ok` line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) passed_test_pattern: Option<TestPatterns>,
    /// The repo's `cache_max_gb`: a slot directory over it is removed
    /// before the next build in it. Absent: no cap.
    #[serde(default)]
    pub(crate) cache_max_gb: Option<u64>,
    /// The repo's `running_test_pattern`. Absent: libtest's line.
    #[serde(default)]
    pub(crate) running_test_pattern: Option<String>,
    /// The repo's `test_report`. Absent: the log is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) test_report: Option<String>,
    /// The host's build cap in effect as the check started: the check gets
    /// `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` of the host's cores over
    /// it unless its `check_env` names them. Absent: neither is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) builds: Option<u32>,
    /// The host's `build_threads` as the check was ordered: set, the check
    /// gets it as `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` in place of the
    /// division by `builds`, unless its `check_env` names them (repos.md,
    /// Amendment 2026-12-12). Absent: the division stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) build_threads: Option<u32>,
    /// The repo's `check_build` and `check_test`, when it splits its check:
    /// `check` is then the two as one line, and the check runs them one
    /// after the other, each under `check_timeout_ms` (`split.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) split: Option<super::CheckSplit>,
    /// The half of a split check this job runs, when the gate gave its test
    /// a test slot of its own (ci-throughput.md section 5). Absent: the
    /// whole check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) phase: Option<super::CheckPhase>,
    /// [`JobSpec::failed_first`], passed as `YARD_FAILED_FIRST`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) failed_first: Vec<String>,
    /// [`JobSpec::compare_base`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) compare_base: bool,
}

impl LiveConfig {
    /// This config with a check's repo settings in place of its own.
    pub(crate) fn with_check(mut self, check: &CheckOrder) -> LiveConfig {
        self.check = check.check.clone();
        self.check_split = check.split.clone();
        self.check_tests = check.check_tests.clone();
        self.base_branch = check.base_branch.clone();
        self.check_timeout = Duration::from_millis(check.check_timeout_ms);
        self.check_env = check.check_env.clone();
        self.base_timeout =
            Duration::from_millis(check.base_timeout_ms.unwrap_or(check.check_timeout_ms));
        self.failed_test_pattern = check.failed_test_pattern.clone();
        self.passed_test_pattern = check.passed_test_pattern.clone();
        self.cache_max_gb = check.cache_max_gb;
        self.running_test_pattern = check.running_test_pattern.clone();
        self.test_report = check.test_report.clone();
        self.builds = check.builds;
        self
    }
}

/// The failed check's log, in the job dir of a job another host sent it to.
pub const CHECK_LOG: &str = "check.log";

/// The name of the order file in a job dir.
pub(crate) const ORDER: &str = "order.json";

/// An empty file in the job dir of a job launched with a lane token.
const TOKENED: &str = "tokened";

/// Remove the file at `path`, if it is there.
fn remove_if_present(path: &Path) -> Result<(), PortError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(io_failed(path)(error)),
        _ => Ok(()),
    }
}

/// An empty file in a check's job dir: the check ran with a lane token this
/// runner lost in a restart, and its rerun or base run waits for a new one
/// ([`JobRunner::give_token`], t-2330).
const TOKEN_LOST: &str = "token-lost";

/// A base run's start on its own thread: git may wait on the clone lock, so
/// a start can outlast the call that began it, and the stop of its check may
/// come from another runner of the process.
#[derive(Default)]
struct Setup {
    state: Mutex<SetupState>,
    done: Condvar,
}

#[derive(Default)]
struct SetupState {
    finished: bool,
    /// How many stops are waiting on this start: a stop that waits says so,
    /// so a test knows it has reached the wait.
    waiting: usize,
    /// How many rerun starts of this directory are in flight: the setup is
    /// finished when the last one ends, not the first. Unused by a base
    /// run's start, which is one thread.
    active: usize,
    /// What the start returned, until the call that asked for it takes it.
    result: Option<Result<(), PortError>>,
}

impl Setup {
    fn finish(&self, result: Result<(), PortError>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.finished {
            state.finished = true;
            state.result = Some(result);
            self.done.notify_all();
        }
    }
}

/// Finishes its setup as ended with no result if its thread dies first.
struct Finishing(Arc<Setup>);

impl Drop for Finishing {
    fn drop(&mut self) {
        self.0.finish(Err(failed(
            "the start of a base run ended with no result".to_string(),
        )));
    }
}

/// Registers a rerun's start in [`SETUPS`] until it is dropped, so the stop
/// of its check waits out a start that is making the slot's checkout ready.
/// Starts of one rerun may overlap (the worker's watcher and a result request
/// both wait on the check): they share one entry, which finishes when the last
/// of them ends, so a stop waits for every one of them.
struct RerunStart {
    dir: PathBuf,
    setup: Arc<Setup>,
}

impl RerunStart {
    fn register(dir: PathBuf) -> Self {
        let mut setups = SETUPS.lock().unwrap_or_else(PoisonError::into_inner);
        let live = setups
            .get(&dir)
            .filter(|setup| {
                let state = setup.state.lock().unwrap_or_else(PoisonError::into_inner);
                !state.finished
            })
            .cloned();
        let setup = live.unwrap_or_else(|| {
            let setup = Arc::new(Setup::default());
            setups.insert(dir.clone(), setup.clone());
            setup
        });
        setup
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active += 1;
        RerunStart { dir, setup }
    }
}

impl Drop for RerunStart {
    fn drop(&mut self) {
        // The registry is held across the count, so a start registering at
        // this moment either joins this entry before the count or makes its
        // own after the entry is gone.
        let mut setups = SETUPS.lock().unwrap_or_else(PoisonError::into_inner);
        let mut state = self
            .setup
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.active = state.active.saturating_sub(1);
        if state.active > 0 {
            return;
        }
        if setups
            .get(&self.dir)
            .is_some_and(|setup| Arc::ptr_eq(setup, &self.setup))
        {
            setups.remove(&self.dir);
        }
        if !state.finished {
            state.finished = true;
            state.result = Some(Ok(()));
            self.setup.done.notify_all();
        }
    }
}

/// The base runs and reruns being started in this process, by their job
/// directory: one registry for every runner, since the call that stops a
/// check is made on a runner of its own and must wait out the start another
/// began, which may be changing the slot's checkout.
static SETUPS: LazyLock<Mutex<HashMap<PathBuf, Arc<Setup>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// An empty file in a check's job dir from its launch until the wait on it
/// ends. That wait is what starts the check's base run, which runs through
/// the check's tools link, so from the check's `exit` to the base run's dir
/// only this file says the check's version is still wanted. It is on disk,
/// so a runner that restarts in that window still keeps the version and
/// waits on the check again.
pub(crate) const BASE_WAIT: &str = "base-wait";

#[derive(Clone)]
pub struct LiveJobRunner {
    config: Arc<LiveConfig>,
    test_threads: u32,
    /// Adds and removes the base run's worktrees under the clone's lock.
    git: LiveGit,
    /// The lane token each launched check was given, by key, so its base run
    /// gets the same one. Held in memory only: never written to the job dir.
    tokens: Tokens,
    base_runs: BaseRuns,
    /// Original output directories, shared by this worker's live runners.
    output_roots: OutputRoots,
    /// Whether the jobs it starts can run `yard job end`: set for `yardd`,
    /// whose jobs get a lane token. A `--direct` run has no service to take
    /// the call.
    through_tool: bool,
    /// `[hosts.<name>] send_mid_run`: false answers every `send` `ended`.
    send_mid_run: bool,
    /// `[hosts.<name>] build_threads`, for a host that runs in `yardd`: what
    /// each check it orders records as [`CheckOrder::build_threads`].
    build_threads: Option<u32>,
    /// How long the detached `sccache --start-server` and `--show-stats`
    /// before a job may each run: [`sccache::START_WAIT`], but in tests that
    /// give their own.
    sccache_wait: Duration,
    /// The peak memory sampler's interval its supervisors are told, for a
    /// test whose measured runs are shorter than the second it takes.
    #[cfg(test)]
    sample_every: Option<Duration>,
    /// Made-up variables a test adds to what a model job's supervisor
    /// would inherit.
    #[cfg(test)]
    parent_env: Vec<(String, String)>,
    /// The Claude sign-in a target machine's roles share, as it was when
    /// this runner was made; its supervisors pass it to Claude Code alone.
    sign_in: Option<String>,
    /// The worker's own environment as a test gives it, for the bare
    /// `check_env` entries of a model job; [`process_env`] outside a test.
    own_env: fn(&str) -> Option<OsString>,
}

impl LiveJobRunner {
    /// Git on yardd's host, which holds refused workflow saves.
    pub(crate) fn home_git(&self) -> &LiveGit {
        &self.git
    }
}

/// Lane tokens in memory, by job key.
pub(crate) type Tokens = Arc<Mutex<HashMap<String, LaneToken>>>;
/// The job dirs of the base runs this process started, in memory only: one
/// under way that is not here was started before a restart.
pub(crate) type BaseRuns = Arc<Mutex<HashSet<PathBuf>>>;
/// Output policy and identities are never persisted in job-writable state.
/// A present `None` records a helper that did not opt in.
pub(crate) type OutputRoots =
    Arc<Mutex<HashMap<PathBuf, Option<((u64, u64), super::OutputLimits)>>>>;
static LOCAL_OUTPUT_ROOTS: LazyLock<OutputRoots> = LazyLock::new(OutputRoots::default);

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "job_runner",
        message,
    }
}

/// This process's own value of `name`.
fn process_env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// The note a job recorded `lost` carries.
const LOST_NOTE: &str = "the job's supervisor ended with no exit recorded";

/// Why [`LiveJobRunner::end_job`] stopped.
enum EndError {
    /// The job's token file, or its activation's temp dir, could not be
    /// removed.
    Kept(PortError),
    Other(PortError),
}

impl From<PortError> for EndError {
    fn from(error: PortError) -> Self {
        EndError::Other(error)
    }
}

impl From<EndError> for PortError {
    fn from(error: EndError) -> Self {
        match error {
            EndError::Kept(error) | EndError::Other(error) => error,
        }
    }
}

fn io_failed(path: &Path) -> impl FnOnce(io::Error) -> PortError + '_ {
    move |error| failed(format!("{}: {error}", path.display()))
}

/// A file's contents, or `None` when it does not exist.
fn read(path: &Path) -> Result<Option<String>, PortError> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        read => read.map(Some).map_err(io_failed(path)),
    }
}

/// The environment a check gets from its `check_env` entries, after the
/// built-in names: an entry `NAME` passes on the worker's own `NAME`, when it
/// has one, and `NAME=value` sets it, so a host's entry, which comes later,
/// overrides the repo's. `path` stands for `PATH`: this process's own is
/// never passed on.
pub(crate) fn check_env_values<'a>(
    entries: impl Iterator<Item = &'a str>,
    path: &OsString,
) -> Vec<(&'a str, std::ffi::OsString)> {
    check_env_values_from(entries, path, |name| std::env::var_os(name))
}

/// [`check_env_values`] with the worker's own environment given as `own`.
fn check_env_values_from<'a>(
    entries: impl Iterator<Item = &'a str>,
    path: &OsString,
    own: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<(&'a str, std::ffi::OsString)> {
    let mut values: Vec<(&str, std::ffi::OsString)> = Vec::new();
    for entry in entries {
        let (name, value) = match entry.split_once('=') {
            // `PATH` is `[jobs] path` alone: an assignment cannot move it.
            Some(("PATH", _)) => continue,
            Some((name, value)) => (name, Some(value.into())),
            None => match entry {
                "PATH" => (entry, Some(path.into())),
                _ => (entry, own(entry)),
            },
        };
        if let Some(value) = value {
            values.retain(|(known, _)| *known != name);
            values.push((name, value));
        }
    }
    values
}

/// Whether the `check_env` entry `entry` names `name`, as a bare inherit or
/// `name=value`.
pub(crate) fn names(entry: &str, name: &str) -> bool {
    entry.split_once('=').map_or(entry, |(n, _)| n) == name
}

/// The threads a check may use: the host's `build_threads` when set
/// (repos.md, Amendment 2026-12-12), else, when its host is divided into
/// `builds` slots, `cores / builds`, rounded down and at least 1; each as
/// `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` unless a `check_env` entry
/// names it, a bare inherit entry included (repos.md section 5). Neither,
/// none.
fn build_share(check: &CheckOrder, cores: usize) -> Vec<(&'static str, String)> {
    let share = match check.build_threads.filter(|threads| *threads > 0) {
        Some(threads) => threads.to_string(),
        None => {
            let Some(builds) = check.builds.filter(|builds| *builds > 0) else {
                return Vec::new();
            };
            (cores / builds as usize).max(1).to_string()
        }
    };
    let named = |name: &str| check.check_env.iter().any(|entry| names(entry, name));
    ["RUST_TEST_THREADS", "CARGO_BUILD_JOBS"]
        .into_iter()
        .filter(|name| !named(name))
        .map(|name| (name, share.clone()))
        .collect()
}

/// Write a job's inputs from its order into `temp`.
fn fill_inputs(temp: &Path, dir: &Path, order: &Order) -> Result<(), PortError> {
    if order.kind == JobKind::Helper && order.outputs.is_some() {
        outputs::prepare(temp).map_err(io_failed(temp))?;
    }
    let kind_path = temp.join("kind");
    fs::write(&kind_path, order.kind.to_string()).map_err(io_failed(&kind_path))?;
    let sent_path = temp.join("findings");
    fs::write(
        &sent_path,
        serde_json::to_string(&order.findings).unwrap_or_default(),
    )
    .map_err(io_failed(&sent_path))?;
    let order_path = temp.join(ORDER);
    // The token goes to the job's environment only, never to disk; a marker
    // says there was one, so a restarted runner knows it has lost it.
    if order.token.is_some() {
        let marker = temp.join(TOKENED);
        fs::write(&marker, "").map_err(io_failed(&marker))?;
    }
    let mut order = order.clone();
    if let Some(log) = order.check_log.take() {
        let path = temp.join(CHECK_LOG);
        fs::write(&path, log).map_err(io_failed(&path))?;
        // `temp` is renamed to `dir` once every input is written.
        let named = dir.join(CHECK_LOG);
        let line = check_log_line(&named.to_string_lossy());
        order.prompt = order
            .prompt
            .map(|prompt| prompt.replace(UNSENT_CHECK_LOG, &line));
    }
    let order = &Order {
        token: None,
        review: order.review.clone().map(|review| ReviewOrder {
            fetch_token: None,
            ..review
        }),
        ..order.clone()
    };
    let text = serde_json::to_string(order).map_err(|e| failed(format!("an order: {e}")))?;
    fs::write(&order_path, text).map_err(io_failed(&order_path))?;
    if let Some(tools) = &order.tools {
        let link = temp.join(TOOLS_LINK);
        std::os::unix::fs::symlink(&tools.dir, &link).map_err(io_failed(&link))?;
    }
    if order.kind == JobKind::Check {
        if let Some(first) = order.check.as_ref().and_then(|check| check.first.as_ref()) {
            for (name, text) in [
                ("stdout", first.log.as_str()),
                (super::test_report::FILE, first.report.as_str()),
                ("lock", "remote"),
                ("exit", "exit 1"),
            ] {
                let path = temp.join(name);
                fs::write(&path, text).map_err(io_failed(&path))?;
            }
        }
        let wait = temp.join(BASE_WAIT);
        fs::write(&wait, "").map_err(io_failed(&wait))?;
        let lane = order
            .worktree
            .to_str()
            .ok_or_else(|| failed(format!("{} is not UTF-8", order.worktree.display())))?;
        let lane_path = temp.join("worktree");
        fs::write(&lane_path, lane).map_err(io_failed(&lane_path))?;
    } else {
        let prompt = temp.join("prompt.md");
        let text = order.prompt.as_deref().unwrap_or_default();
        fs::write(&prompt, text).map_err(io_failed(&prompt))?;
    }
    Ok(())
}

/// Refuse a model job on a harness the host refuses (`refuse_harness`),
/// whichever path the harness takes. Where refusals are set, a model job
/// whose order names no harness is refused too: its harness is unknown.
fn refuse(order: &Order, refused: &[String], job: &str) -> Result<(), PortError> {
    if refused.is_empty() || order.kind == JobKind::Check {
        return Ok(());
    }
    match &order.harness {
        Some(harness) if refused.contains(&harness.name) => Err(failed(format!(
            "this host refuses harness {}: {job} is not started",
            harness.name
        ))),
        Some(_) => Ok(()),
        None => Err(failed(format!(
            "{job} names no harness, and this host refuses harnesses ({}): it is not started",
            refused.join(", ")
        ))),
    }
}

/// The harness a model job's order names: one that names none, such as
/// an order from before every harness was held by yard, does not start.
fn harness_of(order: &Order) -> Result<&HarnessOrder, PortError> {
    order.harness.as_ref().ok_or_else(|| {
        let model = order.model.as_deref().unwrap_or_default();
        failed(format!(
            "the order for a {} job names no harness for model {model}: no harness serves it",
            order.kind
        ))
    })
}

/// The key of a failed check's base run.
fn base_key(key: &str) -> String {
    format!("{key}{BASE_SUFFIX}")
}

#[cfg(test)]
thread_local! {
    /// How many times this thread called [`alive`].
    pub(crate) static ALIVE_ASKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The tests `log` shows passing in libtest's own words,
/// `test <name> ... ok`, with or without the timestamp prefix GitHub puts on
/// each line. A name in a failure message, or in a runner's own format
/// (the repo's `passed_test_pattern` reads those), shows nothing.
fn libtest_passed(log: &str) -> Vec<String> {
    // The pattern is a constant; if it ever failed to compile, no test would pass.
    let Ok(line) = regex::Regex::new(r"(?:^|[^A-Za-z0-9_])test (\S+) \.\.\. ok\s*$") else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for text in log.lines() {
        if let Some(name) = line.captures(text).and_then(|found| found.get(1))
            && !names.iter().any(|known| known == name.as_str())
        {
            names.push(name.as_str().to_string());
        }
    }
    names
}

/// The key of a failed check's rerun.
fn rerun_key(key: &str) -> String {
    format!("{key}{RERUN_SUFFIX}")
}

mod cgroup;
mod job_end;
mod job_runner;
mod launch;
pub(crate) mod outputs;
pub(crate) use outputs::OutputLimits;
mod pick;
mod process;
mod record;
pub(crate) use record::job_log;
mod runner;
mod test_phase;
mod worktree_build;

pub(in crate::ports::job_runner) use self::cgroup::CheckCgroup;
pub(in crate::ports::job_runner) use self::job_end::{
    FIBER_MARK, Reaper, end_fiber, end_started, leads_session, mark_started, record_fiber_mark,
};
pub(crate) use self::pick::*;
pub use self::process::*;
pub(crate) use self::record::*;

#[cfg(test)]
mod machine_sccache;
mod measure;
mod sccache;
mod temp_dir;
use self::temp_dir::{activation_temp_dir, fiber_temp_dir, old_temp_dir, temp_dir};
#[cfg(test)]
pub(crate) mod tests;
