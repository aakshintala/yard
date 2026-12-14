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
//! fail again go on to the base run.
//!
//! A supervisor that died with no `exit` written leaves a job that may still
//! run. Before it is recorded as `lost`, and so before the ticket can start
//! another, this runner kills every process in the supervisor's session, whose
//! id is the pid in `lock`, and sees the session empty, and removes the
//! check's temp dir.
//!
//! [`supervise`]: super::supervise

use std::collections::HashMap;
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

use super::builtin;
use super::compactions;
use super::reading::host_reading;
use super::slots;
use super::supervise::{self, LOCKED, STOPPED, TIMED_OUT};
use super::{
    CheckEnd, CheckFailure, JobHandle, JobKind, JobModel, JobOutput, JobResult, JobRunner, JobSpec,
    JobState, LaneToken, Pick, QuotaView, Usage,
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
const CHECK_ENV: [&str; 6] = ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];

/// The environment names a command under `yard slot run` does not inherit
/// from its caller: a lane's Fiber session, which makes Fiber's own hub tests
/// fail with `from_session` when they run inside one.
pub(crate) const SLOT_RUN_DROPPED_ENV: [&str; 2] = ["FIBER_SESSION_ID", "FIBER_HUB_SESSION"];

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
pub const RECORD_FIELDS: [&str; 8] = [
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
    /// The entry's `harness` key: a ticket marked `not-harness:` with it
    /// skips the entry (move.md section 9).
    pub harness: Option<String>,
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
    /// reaches a job.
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
    /// The root of the per-lane temp directories the check runs with.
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
    /// The repo's `cache_max_gb`: a slot directory over it is removed before
    /// the next build in it. `None`: no cap.
    pub cache_max_gb: Option<u64>,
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
pub fn helper_env(activation: i64) -> Vec<(String, String)> {
    vec![
        ("YARD_ACTIVATION".to_string(), activation.to_string()),
        ("YARD_DELEGATED".to_string(), "1".to_string()),
    ]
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
pub struct HarnessOrder {
    /// Its `[harness.<name>]`.
    pub name: String,
    pub program: String,
    /// The model, without its effort.
    pub model: String,
    /// The entry's effort, which the harness is started with.
    #[serde(default)]
    pub effort: Option<String>,
    pub idle_secs: u64,
    pub tool_idle_secs: u64,
    /// `[session_log]`'s removals and cuts, which the supervisor applies to
    /// the events it writes. The defaults in older orders.
    #[serde(default)]
    pub session_log: crate::session_log::LogRules,
    /// Whether the harness gives its session the job's environment
    /// (`[harness.<name>] carries_env`). When it does not, the supervisor
    /// puts the lane's token in a file in the job dir and tells the session
    /// in its prompt how to end the job (`docs/design/harness.md`,
    /// section 1). Older orders: yes.
    #[serde(default = "carries")]
    pub carries_env: bool,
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
    pub kind: JobKind,
    pub ticket: TicketId,
    pub worktree: PathBuf,
    /// The ids of the findings the job is sent.
    pub findings: Vec<i64>,
    /// A model job's filled brief.
    #[serde(default)]
    pub prompt: Option<String>,
    /// A model job's `--model` argument, effort included.
    #[serde(default)]
    pub model: Option<String>,
    /// A check's settings.
    #[serde(default)]
    pub check: Option<CheckOrder>,
    /// How long a model job may run, counted from when its supervisor took
    /// the job dir, before it is cancelled and fails. `None`: no limit.
    #[serde(default)]
    pub job_timeout_ms: Option<u64>,
    /// The key of an ended model job on this host whose harness session
    /// this job resumes with `prompt`, instead of starting a new session.
    #[serde(default)]
    pub resume: Option<String>,
    /// Variables set in a model job's environment: `YARD_ACTIVATION` for
    /// an activation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    /// How long the order stays valid, in seconds, counted by the worker
    /// from the moment its `launch` arrived: one not started by then starts
    /// nothing (`docs/design/worker.md` section 5). `None`, in older orders:
    /// no limit.
    #[serde(default)]
    pub start_within_secs: Option<u64>,
    /// The lane token the job runs with: put in its environment as
    /// `YARD_TOKEN` and never written to the job dir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<LaneToken>,
    /// The tools version the job runs with, as its host's runner chose it:
    /// the job dir gets a [`TOOLS_LINK`] to it, and the job's `PATH`,
    /// `YARD_TOOLS` and skills variables read through that link
    /// (`docs/design/worker.md`, section 9). `None`: the job is unpinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<OrderTools>,
    /// Whether `yardd` has `[tools]` set: the host's runner pins a new job
    /// to a tools version only then. Absent: no, the job starts unpinned
    /// whatever the host keeps (`docs/design/worker.md`, section 9).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pin_tools: bool,
    /// For a review, behaviour or verify job sent to the review worker
    /// (identities.md ticket 6): what its runner fetches into a checkout of
    /// its own, which the job then runs in. `None` for every other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewOrder>,
    /// A model job's harness. A model job whose order names none does not
    /// start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessOrder>,
    /// For a job of a lane's author session: what the supervisor gives the
    /// session again when the harness compacts it (`docs/design/pipeline.md`,
    /// section 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<String>,
    /// The context size the harness compacts the session at, where the
    /// harness takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_window_tokens: Option<u64>,
    /// The days the harness keeps the lane session's file, `[jobs]
    /// session_keep_days`, for a job of a lane's author session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_keep_days: Option<u64>,
    /// The build slot a check holds, from 1: it runs in that slot's
    /// checkout with `check_env` filled for it (repos.md section 3). `None`
    /// for every other job, and for a check started with no slot, which
    /// runs in the lane's worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u32>,
    /// The commit a check checks: its slot's checkout is checked out there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<crate::types::CommitSha>,
    /// An activation's permission prompts (harness.md, H12). `None` for
    /// every other job: a lane is never given a prompt tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<Box<super::permission::PermissionOrder>>,
    /// A build or fix job's repo `format` command: its supervisor runs it
    /// with `/bin/sh -c` in the worktree once the model's session ends, and
    /// before yard commits the job's change, so the change is committed
    /// formatted (pipeline.md section 1). When the job made a commit of its
    /// own and left nothing uncommitted, what the formatter changes is
    /// amended into that commit. A run that fails writes one line to the
    /// job's log ([`FORMAT_NOTE`]) and fails nothing. `None` for every other
    /// job, for a merge repair, and for a repo with no `format`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// A model job's `ending.md` brief, unfilled: what a session that does
    /// not get the job's environment is told so it can end its job, filled
    /// in by its supervisor with the job's key, token file and address.
    /// `None` for a job that runs no model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<String>,
    /// A model job's `every-job.md` brief: the supervisor ends the prompt
    /// with it on every harness, after `ending`, whatever the prompt is
    /// (a resume's included). `None` for a job that runs no model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_job: Option<String>,
    /// The most input plus output tokens a model job may use: a builtin
    /// job's supervisor stops it once its turns reach this. `None`: no
    /// limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_limit: Option<u64>,
}

/// The tools a job is pinned to: the version's dir, and the variables each
/// harness on the host reads its skills dir from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderTools {
    pub dir: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
}

/// The link in a pinned job's dir to its tools version. A `yard job retool`
/// replaces it whole.
pub const TOOLS_LINK: &str = "tools";

/// What a check's base run's key adds to the check's.
pub const BASE_SUFFIX: &str = "-base";

/// The suffix of a failed check's rerun's job dir: `<check key>-rerun`.
pub const RERUN_SUFFIX: &str = "-rerun";

/// The commit a review runner fetches, and from where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewOrder {
    /// The repo, `owner/name`.
    pub repo: String,
    /// The pushed head the job judges.
    pub commit: crate::types::CommitSha,
    /// The repo's base branch, fetched beside it for the diff.
    pub base_branch: String,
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
pub const START_WITHIN_SECS: u64 = 60;

/// The repo's check settings a check job runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckOrder {
    pub check: String,
    pub check_tests: Option<String>,
    pub base_branch: String,
    pub check_timeout_ms: u64,
    pub check_env: Vec<String>,
    /// The base run's timeout. Absent, in older orders: the check's.
    #[serde(default)]
    pub base_timeout_ms: Option<u64>,
    /// The repo's `failed_test_pattern`. Absent: the libtest line.
    #[serde(default)]
    pub failed_test_pattern: Option<TestPatterns>,
    /// The repo's `cache_max_gb`: a slot directory over it is removed
    /// before the next build in it. Absent: no cap.
    #[serde(default)]
    pub cache_max_gb: Option<u64>,
    /// The repo's `running_test_pattern`. Absent: libtest's line.
    #[serde(default)]
    pub running_test_pattern: Option<String>,
    /// The repo's `test_report`. Absent: the log is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_report: Option<String>,
    /// The host's build cap in effect as the check started: the check gets
    /// `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` of the host's cores over
    /// it unless its `check_env` names them. Absent: neither is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builds: Option<u32>,
    /// The host's `build_threads` as the check was ordered: set, the check
    /// gets it as `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` in place of the
    /// division by `builds`, unless its `check_env` names them (repos.md,
    /// Amendment 2026-12-12). Absent: the division stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_threads: Option<u32>,
}

impl LiveConfig {
    /// This config with a check's repo settings in place of its own.
    pub fn with_check(mut self, check: &CheckOrder) -> LiveConfig {
        self.check = check.check.clone();
        self.check_tests = check.check_tests.clone();
        self.base_branch = check.base_branch.clone();
        self.check_timeout = Duration::from_millis(check.check_timeout_ms);
        self.check_env = check.check_env.clone();
        self.base_timeout =
            Duration::from_millis(check.base_timeout_ms.unwrap_or(check.check_timeout_ms));
        self.failed_test_pattern = check.failed_test_pattern.clone();
        self.cache_max_gb = check.cache_max_gb;
        self.running_test_pattern = check.running_test_pattern.clone();
        self.test_report = check.test_report.clone();
        self.builds = check.builds;
        self
    }
}

/// The name of the order file in a job dir.
pub const ORDER: &str = "order.json";

/// An empty file in the job dir of a job launched with a lane token.
const TOKENED: &str = "tokened";

/// An empty file in a check's job dir: the check ran with a lane token this
/// runner lost in a restart, so it got no base run (D-497-1).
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
pub const BASE_WAIT: &str = "base-wait";

pub struct LiveJobRunner {
    config: LiveConfig,
    /// Adds and removes the base run's worktrees under the clone's lock.
    git: LiveGit,
    /// The lane token each launched check was given, by key, so its base run
    /// gets the same one. Held in memory only: never written to the job dir.
    tokens: Tokens,
    /// Whether the jobs it starts can run `yard job end`: set for `yardd`,
    /// whose jobs get a lane token. A `--direct` run has no service to take
    /// the call.
    through_tool: bool,
    /// `[hosts.<name>] send_mid_run`: false answers every `send` `ended`.
    send_mid_run: bool,
    /// `[hosts.<name>] build_threads`, for a host that runs in `yardd`: what
    /// each check it orders records as [`CheckOrder::build_threads`].
    build_threads: Option<u32>,
}

/// Lane tokens in memory, by job key.
pub type Tokens = Arc<Mutex<HashMap<String, LaneToken>>>;

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "job_runner",
        message,
    }
}

/// The note a job recorded `lost` carries.
const LOST_NOTE: &str = "the job's supervisor ended with no exit recorded";

/// Why [`LiveJobRunner::end_job`] stopped.
enum EndError {
    /// The job's token file could not be removed.
    TokenKept(PortError),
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
            EndError::TokenKept(error) | EndError::Other(error) => error,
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
fn check_env_values<'a>(
    entries: impl Iterator<Item = &'a str>,
    path: &OsString,
) -> Vec<(&'a str, std::ffi::OsString)> {
    let mut values: Vec<(&str, std::ffi::OsString)> = Vec::new();
    for entry in entries {
        let (name, value) = match entry.split_once('=') {
            // `PATH` is `[jobs] path` alone: an assignment cannot move it.
            Some(("PATH", _)) => continue,
            Some((name, value)) => (name, Some(value.into())),
            None => match entry {
                "PATH" => (entry, Some(path.into())),
                _ => (entry, std::env::var_os(entry)),
            },
        };
        if let Some(value) = value {
            values.retain(|(known, _)| *known != name);
            values.push((name, value));
        }
    }
    values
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
    let named = |name: &str| {
        check
            .check_env
            .iter()
            .any(|entry| entry.split_once('=').map_or(entry.as_str(), |(n, _)| n) == name)
    };
    ["RUST_TEST_THREADS", "CARGO_BUILD_JOBS"]
        .into_iter()
        .filter(|name| !named(name))
        .map(|name| (name, share.clone()))
        .collect()
}

impl LiveJobRunner {
    pub fn new(config: LiveConfig) -> LiveJobRunner {
        let mut git = LiveGit::new(config.clones.clone(), config.worktrees.clone());
        git.yard = Some(crate::ports::git::live::cli_binary(&config.yard));
        git.credential_config = config.credential_config.clone();
        git.credential_socket = config.own_uid_sends;
        git.url = config.url.clone();
        git.token = config.token.clone();
        LiveJobRunner {
            config,
            git,
            tokens: Tokens::default(),
            through_tool: false,
            send_mid_run: true,
            build_threads: None,
        }
    }

    /// This runner with `[hosts.<name>] build_threads` as given, for a host
    /// that runs in `yardd` (repos.md, Amendment 2026-12-12).
    pub fn with_build_threads(mut self, build_threads: Option<u32>) -> LiveJobRunner {
        self.build_threads = build_threads;
        self
    }

    /// This runner with `[hosts.<name>] send_mid_run` as given: false
    /// answers every `send` `ended` (`docs/design/harness.md` section 2).
    pub fn with_send_mid_run(mut self, send_mid_run: bool) -> LiveJobRunner {
        self.send_mid_run = send_mid_run;
        self
    }

    /// This runner with `[hosts.<name>] test_threads` as given, for a host
    /// that runs in `yardd` (worker.md section 6c).
    pub fn with_test_threads(mut self, test_threads: u32) -> LiveJobRunner {
        self.config.test_threads = test_threads;
        self
    }

    /// This runner for `yardd`: its jobs end through `yard job end`.
    pub fn through_tool(mut self) -> LiveJobRunner {
        self.through_tool = true;
        self
    }

    /// This runner sharing `tokens` with others, so a runner made to wait on a
    /// check finds the token the one that launched it was given.
    pub fn with_tokens(mut self, tokens: Tokens) -> LiveJobRunner {
        self.tokens = tokens;
        self
    }

    /// `command` with `YARD_TOKEN` set to `token`, or removed when there is
    /// none, so a `check_env` that names it passes on nothing of yardd's.
    /// With a token, [`Self::reach_as_lane`] too.
    fn with_lane_token(
        &self,
        mut command: Command,
        token: Option<&LaneToken>,
    ) -> Result<Command, PortError> {
        match token {
            Some(token) => {
                command.env("YARD_TOKEN", &token.0);
                self.reach_as_lane(&mut command)?;
            }
            None => {
                command.env_remove("YARD_TOKEN");
            }
        };
        Ok(command)
    }

    /// Point a job that carries a lane token at `yardd`'s network API
    /// (`YARD_URL`, no `YARD_CONFIG`), so its `yard` reaches `yardd` as the
    /// lane whatever `yardd`'s own environment holds. With no address in
    /// the config this fails with the reason, and the job does not start.
    fn reach_as_lane(&self, command: &mut Command) -> Result<(), PortError> {
        if let Some(url) = self.api_url()? {
            reach_at(command, url);
        }
        Ok(())
    }

    /// The network API address a lane job gets: `None` on a worker, an
    /// error when `yardd`'s config gives none.
    fn api_url(&self) -> Result<Option<&str>, PortError> {
        match &self.config.api_url {
            None => Ok(None),
            Some(Ok(url)) => Ok(Some(url)),
            Some(Err(why)) => Err(failed(why.clone())),
        }
    }

    fn forget_token(&self, key: &str) {
        let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens.remove(key);
    }

    /// The git adapter as lane `key`'s: with the token its check was
    /// launched with, which this runner keeps for the check's base run. A
    /// runner rebuilt to wait on the check has none of its own.
    fn git_for(&self, key: &str) -> LiveGit {
        let mut git = self.git.clone();
        if let Some(token) = self.lane_token(key) {
            git.token = Some(token.0);
        }
        git
    }

    /// Whether the job under `key` was launched with a lane token this
    /// runner no longer holds: it restarted since, and tokens are never on
    /// disk.
    fn lost_token(&self, key: &str) -> bool {
        self.dir(key).join(TOKENED).exists() && self.lane_token(key).is_none()
    }

    fn lane_token(&self, key: &str) -> Option<LaneToken> {
        let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens.get(key).cloned()
    }

    /// The root of the job dirs.
    pub fn state(&self) -> &Path {
        &self.config.state
    }

    /// The `PATH` model jobs and the check run with.
    pub fn path(&self) -> &std::ffi::OsStr {
        &self.config.path
    }

    fn dir(&self, key: &str) -> PathBuf {
        self.config.state.join(key)
    }

    fn kind(&self, key: &str) -> Result<JobKind, PortError> {
        let path = self.dir(key).join("kind");
        let text = read(&path)?.ok_or_else(|| failed(format!("no job under key {key}")))?;
        serde_json::from_value(Value::String(text.trim().to_string()))
            .map_err(|_| failed(format!("{}: not a job kind: {text}", path.display())))
    }

    /// The pick over the list of `spec`'s kind at its tier. `None` for a
    /// kind with no list.
    fn pick_entry(&self, spec: &JobSpec) -> Option<Pick> {
        self.pick_refusing(spec, &self.config.harness.refuse)
    }

    /// The pick as on a host that refuses the harnesses `refused`: an entry
    /// whose harness it refuses is passed over, with that reason.
    pub fn pick_refusing(&self, spec: &JobSpec, refused: &[String]) -> Option<Pick> {
        // A pipeline node's `models` names the step whose list the job walks.
        let key = spec.models.unwrap_or(spec.kind);
        let lists = |tier| self.config.models.get(&(key, tier)).map(Vec::as_slice);
        let (list, spec) = super::pin::walked(spec, lists)?;
        Some(pick_refused(&list, &spec, |entry| {
            let harness = self.config.harness.serving(&entry.model)?;
            refused.contains(&harness.name).then_some(harness.name)
        }))
    }

    /// The `--model` argument for `spec`'s job: the picked entry, or why
    /// none may run.
    fn model(&self, spec: &JobSpec, refused: &[String]) -> Result<String, PortError> {
        let (kind, tier) = (spec.kind, spec.tier);
        match self.pick_refusing(spec, refused) {
            None => Err(failed(format!(
                "no model configured for {kind} jobs at tier {tier}"
            ))),
            Some(Pick {
                chosen: Some(entry),
                ..
            }) => Ok(entry.model),
            Some(Pick { skipped, .. }) => Err(failed(unusable(kind, tier, &skipped))),
        }
    }

    /// Write the job's inputs once: into a temp dir beside the job dir,
    /// renamed into place whole. When another runner's rename got there
    /// first, its inputs stand and this one's are dropped.
    #[cfg(test)]
    fn write_inputs(&self, key: &str, spec: &JobSpec) -> Result<(), PortError> {
        let order = self.prepare(spec)?;
        self.write_order(key, &order)
    }

    fn write_order(&self, key: &str, order: &Order) -> Result<(), PortError> {
        self.write_dir(key, |temp| fill_inputs(temp, order))
    }

    /// Write a job dir once: `fill` writes its files into a new temp dir
    /// beside it, which is renamed into place whole.
    fn write_dir(
        &self,
        key: &str,
        fill: impl FnOnce(&Path) -> Result<(), PortError>,
    ) -> Result<(), PortError> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let state = &self.config.state;
        fs::create_dir_all(state).map_err(io_failed(state))?;
        // Keys hold no `.`, so this never names a job dir.
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let temp = state.join(format!(".{key}.{}.{n}.tmp", std::process::id()));
        let written = fs::create_dir(&temp)
            .map_err(io_failed(&temp))
            .and_then(|()| fill(&temp));
        let dir = self.dir(key);
        let renamed = written.and_then(|()| match fs::rename(&temp, &dir) {
            Err(_) if dir.join("kind").is_file() => Ok(()),
            renamed => renamed.map_err(io_failed(&dir)),
        });
        let _ = supervise::remove_tree(&temp);
        renamed
    }

    /// `yard supervise` for the job dir `dir`, held to the host's lease when
    /// the config names one.
    fn supervisor(&self, dir: &Path) -> Command {
        let mut command = supervise::command(&self.config.yard, dir);
        if let Some((lease, every)) = &self.config.lease {
            command.arg("--lease").arg(lease);
            if *every != supervise::LEASE_CHECK {
                let ms = every.as_millis().max(1);
                command.arg("--lease-check-ms").arg(ms.to_string());
            }
        }
        command
    }

    /// The supervisor command for a model job: `yard supervise --builtin`,
    /// which starts and holds the order's harness itself.
    fn model_command(
        &self,
        kind: JobKind,
        dir: &Path,
        order: &Order,
    ) -> Result<Command, PortError> {
        if order.model.is_none() {
            return Err(failed(format!("the order for a {kind} job names no model")));
        }
        harness_of(order)?;
        let mut command = self.supervisor(dir);
        if let Some(limit) = order.job_timeout_ms {
            command.arg("--job-timeout-ms").arg(limit.to_string());
        }
        // The supervisor reads the order and the resumed job's session from
        // the job dirs itself.
        if let Some(from) = &order.resume {
            self.resumable_id(from)?;
        }
        command.arg("--builtin");
        if self.config.own_uid_sends {
            command.arg("--own-uid-sends");
        }
        if let (Some(sends), Some(key)) = (&self.config.send_dir, dir.file_name()) {
            command.arg("--send-socket").arg(sends.join(key));
        }
        command.env("PATH", &self.config.path);
        self.git_env(&mut command)?;
        for (name, value) in &order.env {
            command.env(name, value);
        }
        // The host's limit on one `cargo test`, not a default: it is set
        // last, over the order's and the host's own value.
        if kind != JobKind::Activation && self.config.test_threads > 0 {
            command.env("RUST_TEST_THREADS", self.config.test_threads.to_string());
        }
        let skills = order.tools.as_ref().map_or(&[][..], |tools| &tools.skills);
        self.tools_env(&mut command, dir, skills);
        Ok(command)
    }

    /// Point `command` at the tools of the job whose dir is `dir`, when it
    /// has a [`TOOLS_LINK`]: `<link>/bin` first on `PATH`, `YARD_TOOLS` at the
    /// link, no `.pyc` written into the version, and each of `skills` at
    /// `<link>/skills`. Every path goes through the link, so a script a job
    /// runs later finds the version the link names then.
    fn tools_env(&self, command: &mut Command, dir: &Path, skills: &[String]) {
        let link = dir.join(TOOLS_LINK);
        if fs::symlink_metadata(&link).is_err() {
            return;
        }
        let paths =
            std::iter::once(link.join("bin")).chain(std::env::split_paths(&self.config.path));
        if let Ok(path) = std::env::join_paths(paths) {
            command.env("PATH", path);
        }
        command
            .env("YARD_TOOLS", &link)
            .env("PYTHONDONTWRITEBYTECODE", "1");
        for name in skills {
            command.env(name, link.join("skills"));
        }
    }

    /// The supervisor command for a check run in `cwd`: `/bin/sh` with `shell`
    /// as its arguments, a clean environment and a per-job `TMPDIR` the
    /// supervisor makes and removes.
    /// A base run's command: this runner's check settings, under the base
    /// run's own timeout.
    fn base_command(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        shell: &[String],
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        let mut order = check.clone();
        order.check_timeout_ms = order.base_timeout_ms.unwrap_or(order.check_timeout_ms);
        self.check_command_for(key, dir, cwd, shell, &order)
    }

    fn check_command_for(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        shell: &[String],
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        let tmp = self.config.check_tmp.join(key);
        let mut command = self.supervisor(dir);
        command
            .arg("--cwd")
            .arg(cwd)
            .arg("--tmp")
            .arg(&tmp)
            .arg("--timeout-ms")
            .arg(check.check_timeout_ms.to_string())
            .arg("--merge-stderr");
        if let Some(report) = &check.test_report {
            command.arg("--test-report").arg(report);
        }
        command.env_clear();
        let names = CHECK_ENV
            .into_iter()
            .chain(check.check_env.iter().map(String::as_str));
        for (name, value) in check_env_values(names, &self.config.path) {
            command.env(name, value);
        }
        let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
        for (name, value) in build_share(check, cores) {
            command.env(name, value);
        }
        command.env("TMPDIR", &tmp);
        // The checkout the check runs in (a slot's, not the lane's), for
        // the form check of a `yard job end` it runs. Canonical, so it is
        // the path `pwd` prints there even with a link above it (`/tmp` on
        // macOS).
        let worktree = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        command.env("YARD_WORKTREE", worktree);
        self.git_env(&mut command)?;
        command.args(["--", "/bin/sh"]);
        // A cargo that finds no sccache server starts one inside this run's
        // group, which a stop kills, and with this run's `TMPDIR`, which is
        // removed when it ends: so the shared server is started first,
        // outside the run (`sccache.rs`).
        self.start_sccache(cwd, &self.check_job_env(&check.check_env))?;
        command.args(shell);
        Ok(command)
    }

    /// Give a job what every git process yard starts gets: yard's own git
    /// config in place of the host's, and on another host the network API
    /// and the lane's token in place of a config path.
    fn git_env(&self, command: &mut Command) -> Result<(), PortError> {
        for (name, value) in self.git.env()? {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        Ok(())
    }

    /// Start the supervisor and return once it holds the job's lock, or
    /// another supervisor does.
    fn spawn_supervisor(&self, dir: &Path, mut command: Command) -> Result<(), PortError> {
        let log_path = dir.join("supervise.log");
        let log = fs::File::create(&log_path).map_err(io_failed(&log_path))?;
        let mut child = command
            .stderr(log)
            .spawn()
            .map_err(|error| failed(format!("starting yard supervise: {error}")))?;
        let lock = dir.join("lock");
        let deadline = Instant::now() + LOCK_WAIT;
        let outcome = loop {
            if lock.exists() {
                break Ok(());
            }
            let status = child.try_wait();
            match status.map_err(|e| failed(format!("waiting on yard supervise: {e}")))? {
                Some(status) if lock.exists() || status.code() == Some(LOCKED) => break Ok(()),
                Some(status) => {
                    let log = fs::read_to_string(&log_path).unwrap_or_default();
                    let log = log.trim();
                    break Err(failed(format!("yard supervise: {status}: {log}")));
                }
                None if Instant::now() >= deadline => {
                    break Err(failed("yard supervise did not lock its job".to_string()));
                }
                None => thread::sleep(POLL / 4),
            }
        };
        // Reap it when it ends, so it never lingers as a zombie of ours.
        thread::spawn(move || child.wait());
        outcome
    }

    /// How the supervisor recorded the job ended, waiting at most `timeout`:
    /// `None` while it still runs. A supervisor gone with no `exit` written
    /// is recorded as `lost`. A job is not taken as ended while its token
    /// file is left, whether the supervisor wrote `exit` or died without it:
    /// the removal is tried again every [`POLL`] until it works or `timeout`
    /// is spent, and the job reads as still running meanwhile, not as a
    /// failure.
    fn supervised(&self, key: &str, timeout: Duration) -> Result<Option<String>, PortError> {
        let dir = self.dir(key);
        let exit = dir.join("exit");
        let token = dir.join(builtin::TOKEN_FILE);
        let until = Instant::now() + timeout;
        // `exit` is read at every poll; whether the supervisor lives, which
        // starts `ps`, at most once a [`LIVENESS`].
        let begun = Instant::now();
        let mut ask_alive = AskAlive::default();
        // Once the supervisor is found dead it stays dead: the probe is not
        // throttled again, so a token file's removal is retried every poll.
        let mut dead = false;
        // Set once `end_job` has stopped the session and stopped only at the
        // token file: a retry then tries the removal and nothing else, so no
        // `ps` is started at each poll.
        let mut session_stopped = false;
        loop {
            let kept = if let Some(ended) = read(&exit)? {
                match builtin::remove_token(&dir) {
                    Ok(()) => return Ok(Some(ended)),
                    Err(error) => io_failed(&token)(error),
                }
            } else {
                let lock = dir.join("lock");
                let lock = read(&lock)?.ok_or_else(|| failed(format!("no job under key {key}")))?;
                if lock.trim() == STOPPED {
                    // A stop took the lock and its `exit` may not be written yet.
                    self.end(key, &lock, "stopped", "the job was stopped")?;
                    return Ok(Some("stopped".to_string()));
                }
                if !dead && (!ask_alive.due(begun.elapsed()) || alive(&lock)) {
                    let now = Instant::now();
                    if now >= until {
                        return Ok(None);
                    }
                    thread::sleep(POLL.min(until - now));
                    continue;
                }
                dead = true;
                // It may have written `exit` just before it ended.
                if let Some(ended) = read(&exit)? {
                    match builtin::remove_token(&dir) {
                        Ok(()) => return Ok(Some(ended)),
                        Err(error) => io_failed(&token)(error),
                    }
                } else {
                    match self.end_job(key, &lock, "lost", LOST_NOTE, session_stopped) {
                        Ok(()) => return Ok(Some("lost".to_string())),
                        Err(EndError::TokenKept(error)) => {
                            session_stopped = true;
                            error
                        }
                        Err(EndError::Other(error)) => return Err(error),
                    }
                }
            };
            let now = Instant::now();
            if now >= until {
                eprintln!("yard: {key} has not ended: {kept}; trying again");
                return Ok(None);
            }
            thread::sleep(POLL.min(until - now));
        }
    }

    /// Stop the supervisor's session and what it started: kill the session
    /// and see it empty, then remove a check's temp dir. Then, unless the supervisor
    /// wrote `exit`, record `ended` with `note`. Any step that fails is an
    /// error and nothing is recorded.
    ///
    /// A `lock` a stop took (see [`supervise`]) names no supervisor and
    /// nothing was started: only `exit` is written, as `stopped`.
    fn end(&self, key: &str, lock: &str, ended: &str, note: &str) -> Result<(), PortError> {
        self.end_job(key, lock, ended, note, false)
            .map_err(PortError::from)
    }

    /// [`Self::end`], saying whether it stopped at a token file it could not
    /// remove: the job is then still to end, and the removal is tried again.
    ///
    /// `session_stopped` says an earlier call stopped the session and left
    /// only the token file: the session is not stopped again.
    fn end_job(
        &self,
        key: &str,
        lock: &str,
        ended: &str,
        note: &str,
        session_stopped: bool,
    ) -> Result<(), EndError> {
        let dir = self.dir(key);
        let exit = dir.join("exit");
        if lock.trim() == STOPPED {
            if read(&exit)?.is_some() {
                return Ok(());
            }
            return Ok(supervise::write_atomic(&exit, STOPPED).map_err(io_failed(&exit))?);
        }
        let model = self.kind(key)? != JobKind::Check;
        if model && !session_stopped && read(&exit)?.is_none() && builtin::stop(&dir) {
            // Asked to stop, the supervisor stops its harness and records
            // the end; its session is killed after, if it has not.
            let until = Instant::now() + CTL_STOP_WAIT;
            while read(&exit)?.is_none() && Instant::now() < until {
                thread::sleep(POLL / 4);
            }
        }
        // An empty lock names no supervisor: there is no session to stop.
        if !session_stopped && read(&exit)?.is_none() && !lock.trim().is_empty() {
            stop_session(lock)?;
        }
        // A model job's harness ran in the supervisor's session: nothing
        // else to stop. A token file it left, killed before it removed it,
        // goes with it.
        if model {
            builtin::remove_token(&dir)
                .map_err(|e| EndError::TokenKept(io_failed(&dir.join(builtin::TOKEN_FILE))(e)))?;
        }
        if !model {
            let tmp = self.config.check_tmp.join(key);
            supervise::remove_tree(&tmp).map_err(io_failed(&tmp))?;
        }
        // The supervisor may have written `exit` just before it was stopped.
        if read(&exit)?.is_some() {
            return Ok(());
        }
        let _ = supervise::append(&dir.join("stdout"), &format!("\nyard: {note}\n"));
        Ok(supervise::write_atomic(&exit, ended).map_err(io_failed(&exit))?)
    }

    /// The harness session id a job resuming the ended model job `key`
    /// continues, when its stream showed one.
    fn resumable_id(&self, key: &str) -> Result<String, PortError> {
        check_key(key)?;
        let id = match self.kind(key)? {
            JobKind::Check => None,
            _ => builtin::session(&self.dir(key)),
        };
        id.ok_or_else(|| failed(format!("job {key} has no harness session to resume")))
    }

    /// The model job's record once it has ended, waiting at most `timeout`:
    /// `None` while it runs, `Err(state)` when it is decided without one.
    /// The record is the one its supervisor kept.
    fn ended_record(
        &self,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<Result<Option<Value>, JobState>>, PortError> {
        let Some(ended) = self.supervised(key, timeout)? else {
            return Ok(None);
        };
        if ended.trim() != "0" {
            return Ok(Some(Err(JobState::Failed)));
        }
        Ok(Some(Ok(builtin::read_record(&self.dir(key)))))
    }

    /// The lane worktree a check ran in, as its inputs recorded it.
    fn lane(&self, key: &str) -> Result<PathBuf, PortError> {
        let path = self.dir(key).join("worktree");
        let lane =
            read(&path)?.ok_or_else(|| failed(format!("{}: no worktree", path.display())))?;
        Ok(PathBuf::from(lane))
    }

    /// The tests a check's log names as failed. Empty when it has no log.
    pub(crate) fn check_failed(&self, key: &str) -> Result<Vec<String>, PortError> {
        Ok(self.check_named(key)?.0)
    }

    /// The tests a check's log names as failed (its test report, when the
    /// repo sets `test_report`), and, when it was killed at its timeout, the
    /// tests its log names as still running then. Each empty when it has no
    /// log or report.
    fn check_named(&self, key: &str) -> Result<(Vec<String>, Vec<String>), PortError> {
        let log = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
        let named = match (self.report(key), &self.config.failed_test_pattern) {
            (Some(report), _) => report.failed(),
            (None, Some(patterns)) => patterns.compile().map_err(failed)?.failed_tests(&log),
            (None, None) => failed_tests(&log),
        };
        if !self.timed_out_check(key)? {
            return Ok((named, Vec::new()));
        }
        let pattern = self
            .config
            .running_test_pattern
            .as_deref()
            .unwrap_or(RUNNING_TEST_PATTERN);
        let running = FailedTestPattern::for_key("running_test_pattern", pattern)
            .map_err(failed)?
            .failed_tests(&log)
            .into_iter()
            // A test that warned and then finished before the kill (libtest's
            // `test <name> ... ok`) is not the hang.
            .filter(|test| {
                !named.contains(test)
                    && !log
                        .lines()
                        .any(|line| line.contains(&format!("test {test} ... ")))
            })
            .collect();
        Ok((named, running))
    }

    /// The test report the run under `key` left, when the repo sets one.
    fn report(&self, key: &str) -> Option<Report> {
        let _ = self.config.test_report.as_ref()?;
        Some(Report::of_dir(&self.dir(key)))
    }

    /// What was wrong with the check's report, else its rerun's: `None` when
    /// each that ran was read, or the repo sets none.
    fn report_problem(&self, key: &str) -> Result<Option<String>, PortError> {
        let rerun = rerun_key(key);
        let reran = read(&self.dir(&rerun).join("exit"))?.is_some();
        let problem = |key: &str| self.report(key).and_then(|report| report.problem());
        Ok(problem(key).or_else(|| reran.then(|| problem(&rerun)).flatten()))
    }

    /// Whether the check (or base run) under `key` was killed at its timeout.
    fn timed_out_check(&self, key: &str) -> Result<bool, PortError> {
        let exit = read(&self.dir(key).join("exit"))?.unwrap_or_default();
        Ok(CheckEnd::of(&exit) == CheckEnd::TimedOut)
    }

    /// What a failed check leaves for the rest of the failed-check path
    /// after its rerun: the tests that failed again, and those that passed
    /// on the rerun (flaky). A check with no rerun keeps every test its log
    /// names. A rerun that passed leaves none failed: each test it ran by
    /// name is flaky, and one that ran the whole check names none (the
    /// conductor records that as the check's own flake). A rerun that failed
    /// as a run leaves flaky each test of the check that its log shows passing
    /// (its own `test <name> ... ok` line): a test it never reached, because
    /// an earlier command failed first, is not shown to pass, and stays
    /// failed. With `test_report` set, the rerun's report says which passed;
    /// one with no readable report shows none passing. A rerun
    /// that ended some other way (lost, timed out, stopped) leaves them all
    /// failed. A test the rerun names failed that the first run did not goes
    /// on beside the first run's unresolved ones. When every test is flaky
    /// yet the rerun failed, what the rerun itself names failed goes on.
    pub(crate) fn after_rerun(&self, key: &str) -> Result<(Vec<String>, Vec<String>), PortError> {
        let first = self.check_failed(key)?;
        let rerun = rerun_key(key);
        let Some(again) = read(&self.dir(&rerun).join("exit"))? else {
            return Ok((first, Vec::new()));
        };
        if again.trim() == "0" {
            // With a report, only a test it shows passing is flaky.
            let report = self.report(&rerun);
            let pass = |t: &String| report.as_ref().is_none_or(|r| r.passes(t));
            return Ok(match self.rerun_names(key)? {
                Some(_) => (Vec::new(), first.into_iter().filter(pass).collect()),
                None => (Vec::new(), Vec::new()),
            });
        }
        if CheckEnd::of(&again) != CheckEnd::Failed {
            return Ok((first, Vec::new()));
        }
        let named = self.check_failed(&rerun)?;
        let log = read(&self.dir(&rerun).join("stdout"))?.unwrap_or_default();
        let report = self.report(&rerun);
        let (flaky, still): (Vec<String>, Vec<String>) = first.into_iter().partition(|test| {
            !named.contains(test)
                && match &report {
                    Some(report) => report.passes(test),
                    None => passes_in(&log, test),
                }
        });
        if still.is_empty() {
            return Ok((named, flaky));
        }
        // A test the rerun names that the first run did not is a failure
        // too: it goes on beside the first run's unresolved ones.
        let fresh: Vec<String> = named
            .into_iter()
            .filter(|test| !still.contains(test))
            .collect();
        Ok((still.into_iter().chain(fresh).collect(), flaky))
    }

    /// The tests a failed check's rerun runs by name, or `None` when it runs
    /// the whole check: when the check's recorded order has no `check_tests`
    /// or its log names no failed test.
    fn rerun_names(&self, key: &str) -> Result<Option<Vec<String>>, PortError> {
        let names = self.check_failed(key)?;
        let tests = self.recorded_check_order(key)?.check_tests;
        Ok((tests.is_some() && !names.is_empty()).then_some(names))
    }

    /// The check settings the order of `key` recorded; this runner's own when
    /// it recorded none.
    fn recorded_check_order(&self, key: &str) -> Result<CheckOrder, PortError> {
        let recorded = read(&self.dir(key).join(ORDER))?;
        let recorded = recorded.and_then(|text| serde_json::from_str::<Order>(&text).ok());
        Ok(recorded
            .and_then(|order| order.check)
            .unwrap_or_else(|| self.check_order()))
    }

    /// Start a failed check's rerun, once, in the checkout the check ran in
    /// (its slot's, or its lane's worktree) on the head it checked: its failed tests with the check's `check_tests`, or the
    /// whole check ([`LiveJobRunner::rerun_names`]). It runs under the
    /// check's own limit: what is left of `check_timeout` after the check's
    /// run. With nothing left it is stopped before it starts, and the
    /// failure stands.
    fn start_rerun(&self, key: &str, rerun: &str) -> Result<(), PortError> {
        // Registered before the lock is read: a stop that takes the lock
        // after this read finds the start and waits for it, so the slot is
        // not freed while the start resets and cleans its checkout; one that
        // took it before is seen by the read, and nothing is touched.
        let _start = RerunStart::register(self.dir(rerun));
        self.write_base_inputs(rerun)?;
        let dir = self.dir(rerun);
        if dir.join("lock").exists() {
            return Ok(());
        }
        // The check ran with a token this runner lost in a restart (tokens
        // are never on disk): a rerun with none would fail to authenticate.
        // It is stopped before it starts and the failure stands, so the
        // check's own failed-check path goes on as it would with no rerun.
        if self.lost_token(key) {
            return self.stop_run(rerun);
        }
        // The check's settings are the ones its order recorded, as for the
        // run it reruns.
        let recorded = self.recorded_order(key)?;
        let mut order = self.recorded_check_order(key)?;
        let names = self.rerun_names(key)?.unwrap_or_default();
        let limit = Duration::from_millis(order.check_timeout_ms);
        let left = limit.saturating_sub(self.ran_for(key));
        if left < Duration::from_secs(1) {
            return self.stop_run(rerun);
        }
        let shell = match (&order.check_tests, names.is_empty()) {
            (Some(tests), false) => {
                let mut shell = vec![
                    "-c".to_string(),
                    format!("{tests} \"$@\""),
                    "sh".to_string(),
                ];
                shell.extend(names.iter().cloned());
                shell
            }
            _ => vec!["-c".to_string(), order.check.clone()],
        };
        order.check_timeout_ms = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
        // The rerun runs where the check ran: in its slot's checkout, made
        // ready again for the commit it checked, with `check_env` filled for
        // that slot (repos.md section 3). A check with no slot runs in its
        // lane's worktree.
        let (cwd, order) = match &recorded {
            Some(recorded) => {
                let rev = recorded.head.as_ref().map(|head| head.0.as_str());
                self.ready_slot(key, recorded, &order, rev)?
            }
            None => {
                let order = CheckOrder {
                    check_env: slots::fill_check_env(&order.check_env, None),
                    ..order
                };
                (self.lane(key)?, order)
            }
        };
        let mut command = self.check_command_for(rerun, &dir, &cwd, &shell, &order)?;
        // The rerun uses its check's tools.
        self.tools_env(&mut command, &self.dir(key), &[]);
        let command = self.with_lane_token(command, self.lane_token(key).as_ref())?;
        self.spawn_supervisor(&dir, command)
    }

    /// How long the job under `key` ran: from its supervisor taking the lock
    /// to its `exit`. Zero when either time cannot be read.
    fn ran_for(&self, key: &str) -> Duration {
        let dir = self.dir(key);
        let modified = |name: &str| fs::metadata(dir.join(name)).and_then(|meta| meta.modified());
        match (modified("lock"), modified("exit")) {
            (Ok(start), Ok(end)) => end.duration_since(start).unwrap_or_default(),
            _ => Duration::ZERO,
        }
    }

    /// The inputs of a check's base run or rerun, written once.
    fn write_base_inputs(&self, base: &str) -> Result<(), PortError> {
        if self.dir(base).join("kind").is_file() {
            return Ok(());
        }
        self.write_dir(base, |temp| {
            let kind = temp.join("kind");
            fs::write(&kind, JobKind::Check.to_string()).map_err(io_failed(&kind))?;
            let findings = temp.join("findings");
            fs::write(&findings, "[]").map_err(io_failed(&findings))
        })
    }

    /// Start the base run of a failed check within `timeout`: `true` once it
    /// is started, or stopped. The start runs on its own thread, since git may
    /// wait on the clone lock; a start still running at the timeout is
    /// awaited by the next call.
    fn start_base_within(
        &self,
        key: &str,
        base: &str,
        names: &[String],
        timeout: Duration,
    ) -> Result<bool, PortError> {
        if self.dir(base).join("lock").exists() {
            return Ok(true);
        }
        let dir = self.dir(base);
        let setup = SETUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(dir.clone())
            .or_insert_with(|| self.spawn_base(key, base, names))
            .clone();
        let state = setup.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut state, _) = setup
            .done
            .wait_timeout_while(state, timeout, |state| !state.finished)
            .unwrap_or_else(PoisonError::into_inner);
        if !state.finished {
            return Ok(false);
        }
        let result = state.result.take();
        drop(state);
        SETUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&dir);
        match result {
            Some(started) => started.map(|()| true),
            // Another call took the result: the start is over, and was
            // either made or refused there.
            None => Ok(true),
        }
    }

    fn spawn_base(&self, key: &str, base: &str, names: &[String]) -> Arc<Setup> {
        let setup = Arc::new(Setup::default());
        let runner = LiveJobRunner::new(self.config.clone()).with_tokens(self.tokens.clone());
        let (key, base, names) = (key.to_string(), base.to_string(), names.to_vec());
        let finishing = Finishing(setup.clone());
        thread::spawn(move || {
            let result = runner.start_base(&key, &base, &names);
            finishing.0.finish(result);
        });
        setup
    }

    /// Start the base run of a failed check: `names` run again with the repo's
    /// `check_tests` on a worktree at the base branch's tip, under the check's
    /// own supervisor and timeout. Idempotent: a checkout or a run already
    /// there is kept. A stop that claimed the run first leaves neither a run
    /// nor a checkout.
    fn start_base(&self, key: &str, base: &str, names: &[String]) -> Result<(), PortError> {
        let Some(tests) = &self.config.check_tests else {
            return Err(failed(
                "a check with no check_tests has no base run".to_string(),
            ));
        };
        // The check ran with a token this runner no longer holds (it
        // restarted while the check ran, and tokens are never on disk): a
        // rerun with none would fail to authenticate and blame the lane for
        // a failure the base also has. `wait_check` makes no start for such
        // a check; refuse one here all the same.
        if self.lost_token(key) {
            return Err(failed(format!(
                "check {key} ran with a lane token this runner lost in a restart: its base run cannot run as the lane"
            )));
        }
        self.write_base_inputs(base)?;
        let dir = self.dir(base);
        // A stop that claimed the run first has locked it: the slot's
        // checkout is left as the check left it.
        if dir.join("lock").exists() {
            return Ok(());
        }
        // The same slot checks out the base branch, as last fetched, and
        // runs the failed tests there (repos.md section 3).
        let order = self
            .recorded_order(key)?
            .ok_or_else(|| failed(format!("check {key} recorded no order")))?;
        let check = order.check.clone().unwrap_or_else(|| self.check_order());
        let rev = format!("refs/remotes/origin/{}", self.config.base_branch);
        let (checkout, check) = match order.slot {
            Some(_) => self.ready_slot(key, &order, &check, Some(&rev))?,
            // A check started with no slot, outside the gate, has its base
            // run in a checkout of its own, removed when it ends. Always
            // through the clone's lock, which tests for the checkout: one
            // that exists may be one another start is still writing.
            None => {
                let checkout = dir.join("checkout");
                self.git_for(key).add_base_worktree(
                    &self.lane(key)?,
                    &checkout,
                    &self.config.base_branch,
                )?;
                let check = CheckOrder {
                    check_env: slots::fill_check_env(&check.check_env, None),
                    ..check
                };
                (checkout, check)
            }
        };
        // Read after the checkout: a stop that claimed the run before this
        // read has locked it, and one that claims it later removes the
        // checkout, or, in a slot, waits for this start to end first.
        if read(&dir.join("lock"))?.is_some_and(|lock| lock.trim() == STOPPED) {
            return self.drop_base(key, base);
        }
        if !dir.join("lock").exists() {
            let script = format!("{tests} \"$@\"");
            let mut shell = vec!["-c".to_string(), script, "sh".to_string()];
            shell.extend(names.iter().cloned());
            let mut command = self.base_command(base, &dir, &checkout, &shell, &check)?;
            // The base run uses its check's tools.
            self.tools_env(&mut command, &self.dir(key), &[]);
            let command = self.with_lane_token(command, self.lane_token(key).as_ref())?;
            self.spawn_supervisor(&dir, command)?;
        }
        Ok(())
    }

    /// Remove a base run's worktree, once that run has ended. A check that
    /// never recorded its lane has no worktree to remove.
    fn drop_base(&self, key: &str, base: &str) -> Result<(), PortError> {
        if !self.dir(base).join("checkout").exists() || !self.dir(key).join("worktree").exists() {
            return Ok(());
        }
        let lane = self.lane(key)?;
        self.git_for(key)
            .remove_base_worktree(&lane, &self.dir(base).join("checkout"))
    }

    /// Where the check `order` runs, at `rev`, and its settings with
    /// `check_env` filled (repos.md section 3). A check that holds a slot
    /// runs in that slot's checkout, made ready for `rev` (the commit to
    /// check, or the base branch for its base run), with `{slot}`,
    /// `{cache}` and `{slot_dir}` filled and the slot's directory made, or
    /// removed first when over `cache_max_gb`. Any failure is the start's:
    /// no check runs. One with no slot, or no commit, runs in the lane's
    /// worktree, and the entries that use a placeholder are left out.
    fn ready_slot(
        &self,
        key: &str,
        order: &Order,
        check: &CheckOrder,
        rev: Option<&str>,
    ) -> Result<(PathBuf, CheckOrder), PortError> {
        let mut check = check.clone();
        let (Some(slot), Some(rev)) = (order.slot, rev) else {
            check.check_env = slots::fill_check_env(&check.check_env, None);
            return Ok((order.worktree.clone(), check));
        };
        let worktrees = &self.config.worktrees;
        let repo = slots::repo_of(worktrees, &order.worktree).ok_or_else(|| {
            failed(format!(
                "{} is not a lane under {}",
                order.worktree.display(),
                worktrees.display()
            ))
        })?;
        let paths = slots::SlotPaths::new(worktrees, &repo, slot);
        self.git_for(key)
            .ready_slot_checkout(&order.worktree, &paths.checkout, rev)?;
        paths
            .make(check.cache_max_gb)
            .map_err(io_failed(&paths.slot_dir))?;
        check.check_env = slots::fill_check_env(&check.check_env, Some(&paths));
        Ok((paths.checkout, check))
    }

    /// The order recorded in the job dir `key`, if it can be read.
    fn recorded_order(&self, key: &str) -> Result<Option<Order>, PortError> {
        let text = read(&self.dir(key).join(ORDER))?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// The check settings this runner's config gives.
    pub(crate) fn check_order(&self) -> CheckOrder {
        let config = &self.config;
        CheckOrder {
            check: config.check.clone(),
            check_tests: config.check_tests.clone(),
            base_branch: config.base_branch.clone(),
            check_timeout_ms: u64::try_from(config.check_timeout.as_millis()).unwrap_or(u64::MAX),
            check_env: config.check_env.clone(),
            base_timeout_ms: Some(
                u64::try_from(config.base_timeout.as_millis()).unwrap_or(u64::MAX),
            ),
            failed_test_pattern: config.failed_test_pattern.clone(),
            cache_max_gb: config.cache_max_gb,
            running_test_pattern: config.running_test_pattern.clone(),
            test_report: config.test_report.clone(),
            builds: config.builds,
            build_threads: self.build_threads,
        }
    }

    /// Resolve what policy decides about a job: for a model job its model,
    /// after the cross-family rule, and its filled brief; for a check the
    /// repo's check settings.
    pub fn prepare(&self, spec: &JobSpec) -> Result<Order, PortError> {
        self.prepare_refusing(spec, &self.config.harness.refuse)
    }

    /// [`LiveJobRunner::prepare`] for a host that refuses the harnesses
    /// `refused`: no entry on one of them is picked, and an activation
    /// whose model runs on one is refused.
    pub fn prepare_refusing(&self, spec: &JobSpec, refused: &[String]) -> Result<Order, PortError> {
        let mut order = self.prepare_order(spec, refused)?;
        // Every model session yardd starts, on every harness, is told to
        // run its commands in the foreground (harness.md, section 1). It
        // rides beside the prompt, not in it: a resume replaces the prompt,
        // and the supervisor puts the section last, after `ending`.
        if order.prompt.is_some() {
            order.every_job = Some(self.config.briefs.read(EVERY_JOB_BRIEF).map_err(failed)?);
        }
        if let Some(model) = &order.model {
            order.harness = self.config.harness.serving(model);
            harness_of(&order)?;
        }
        refuse(&order, refused, "the job")?;
        Ok(order)
    }

    fn prepare_order(&self, spec: &JobSpec, refused: &[String]) -> Result<Order, PortError> {
        let mut order = Order {
            kind: spec.kind,
            ticket: spec.ticket,
            worktree: spec.worktree.clone(),
            findings: spec.findings.iter().map(|finding| finding.id.0).collect(),
            prompt: None,
            model: None,
            check: None,
            job_timeout_ms: None,
            resume: None,
            env: Vec::new(),
            start_within_secs: Some(START_WITHIN_SECS),
            token: spec.token.clone(),
            tools: None,
            pin_tools: false,
            review: None,
            harness: None,
            restore: None,
            compact_window_tokens: None,
            session_keep_days: None,
            slot: None,
            head: None,
            permission: None,
            format: None,
            ending: None,
            every_job: None,
            token_limit: spec.token_limit,
        };
        if spec.kind == JobKind::Check {
            let mut check = CheckOrder {
                builds: spec.builds,
                ..self.check_order()
            };
            // The merge step's check runs the repo's `merge_check` under the
            // check's timeout and environment; it names no test, so it has
            // no base run.
            if let Some(command) = &spec.command {
                check.check = command.run.clone();
                check.check_tests = None;
                if let Some(timeout) = command.timeout {
                    check.check_timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
                }
            }
            order.check = Some(check);
            order.slot = spec.slot;
            order.head = spec.head.clone();
            return Ok(order);
        }
        // An activation's model is its role's, and its prompt the brief
        // `yardd` built: no list, no template.
        if spec.kind == JobKind::Activation {
            let job = spec
                .activation
                .as_ref()
                .ok_or_else(|| failed("an activation job names no activation".to_string()))?;
            order.model = Some(job.model.clone());
            order.prompt = Some(spec.brief.clone());
            order.job_timeout_ms = Some(job.timeout_ms);
            order.env = vec![
                ("YARD_ACTIVATION".to_string(), job.id.to_string()),
                ("YARD_TOKEN".to_string(), job.token.clone()),
                (
                    "CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_string(),
                    job.compact_window_tokens.to_string(),
                ),
            ];
            order.permission = job.permission_wait_secs.map(|wait_secs| {
                Box::new(super::permission::PermissionOrder {
                    wait_secs,
                    ask: None,
                })
            });
            return Ok(order);
        }
        // A helper job's model and prompt are the activation's choice, and
        // it runs with the activation's id, marked delegated, and no token
        // (`docs/design/harness.md`, section 1): the `yard` it runs refuses
        // every write.
        if spec.kind == JobKind::Helper {
            let job = spec
                .activation
                .as_ref()
                .ok_or_else(|| failed("a helper job names no activation".to_string()))?;
            order.model = Some(job.model.clone());
            order.prompt = Some(spec.brief.clone());
            order.job_timeout_ms = Some(job.timeout_ms);
            order.token = None;
            order.env = helper_env(job.id);
            return Ok(order);
        }
        order.model = Some(self.model(spec, refused)?);
        // The author's jobs end by formatting their change; a merge repair
        // does not, so the resolution its review measures is its own.
        if matches!(spec.kind, JobKind::Build | JobKind::Fix) && spec.conflict.is_none() {
            order.format = self.config.format.clone();
        }
        order.job_timeout_ms = self
            .config
            .job_timeout
            .map(|limit| u64::try_from(limit.as_millis()).unwrap_or(u64::MAX));
        let name = match (&spec.conflict, &spec.merge_review) {
            (Some(_), _) => MERGE_BRIEF.to_string(),
            (None, Some(_)) => MERGE_REVIEW_BRIEF.to_string(),
            (None, None) => format!("{}.md", spec.kind),
        };
        let briefs = &self.config.briefs;
        let template = briefs.read(&name).map_err(failed)?;
        order.ending = Some(briefs.read(ENDING_BRIEF).map_err(failed)?);
        let mut spec = spec.clone();
        if spec.kind == JobKind::Questions && spec.ticket_kind == TicketKind::Task {
            let section = briefs.read(TASK_QUESTIONS_BRIEF).map_err(failed)?;
            spec.brief = format!("{}\n\n{}", spec.brief, section.trim_end());
        }
        order.restore = spec.lane.restore.clone();
        order.compact_window_tokens = spec.lane.compact_window_tokens;
        order.session_keep_days = spec
            .lane
            .restore
            .as_ref()
            .map(|_| self.config.session_keep_days);
        if let Some(failure) = &spec.repair {
            let output = check_output(&self.config.state, &failure.log);
            let repair = briefs.read(REPAIR_BRIEF).map_err(failed)?;
            let section = repair_section(repair.trim_end(), failure, &output);
            // A repair that resumes the session that wrote the code is
            // sent the failure, what is new and how to end: it holds the
            // ticket and its own work already.
            if let Some(news) = &spec.lane.news {
                let end = template.find(HOW_TO_END).map_or("", |at| &template[at..]);
                let end = fill(end, &spec, &self.config.base_branch);
                order.prompt = Some(format!(
                    "{section}\n\n{}\n\n{end}",
                    resumed_brief(briefs, news)?.trim_end()
                ));
                return Ok(order);
            }
            spec.brief = format!("{}\n\n{}", spec.brief, section);
        }
        // A resumed node is sent its ask, its own input and how to end, with
        // what is new on the ticket in place of the ticket: the session read
        // the ticket and the repo docs already.
        if let Some(news) = &spec.lane.news {
            spec.brief = resumed_brief(briefs, news)?;
            spec.docs = String::new();
        }
        order.prompt = Some(fill(&template, &spec, &self.config.base_branch));
        Ok(order)
    }

    /// Start the job `order` describes under `key`: write its job dir once,
    /// then start its supervisor. A job already started under `key` is kept.
    pub fn launch(&self, key: &str, order: &Order) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        let refused = &self.config.harness.refuse;
        refuse(order, refused, &format!("job {key}"))?;
        // A job that would reach `yardd` as admin is refused before its dir
        // is written, so nothing of it is left to start later.
        let tokened = order.token.is_some()
            || self.config.token.is_some()
            || order.env.iter().any(|(name, _)| name == "YARD_TOKEN");
        if tokened {
            self.api_url()?;
        }
        let dir = self.dir(key);
        if !dir.exists() {
            // Checked before the job dir exists: a resume that cannot start
            // leaves no inputs behind, so the fresh start under this key is
            // not bound to the resume's order.
            if let Some(from) = &order.resume {
                self.resumable_id(from)?;
            }
            self.write_order(key, order)?;
        }
        // The inputs on disk decide, whoever wrote them: the order a job dir
        // recorded is the one that runs, so the settings the worker reads back
        // from it to process the result are the ones the job ran with.
        let recorded = read(&dir.join(ORDER))?;
        let recorded: Option<Order> = recorded.and_then(|text| serde_json::from_str(&text).ok());
        // The token is not on disk: it comes with this launch, in the order
        // or, on another host, beside the API's address.
        let token = order
            .token
            .clone()
            .or_else(|| self.config.token.clone().map(LaneToken));
        let order = recorded.as_ref().unwrap_or(order);
        refuse(order, refused, &format!("job {key}"))?;
        let kind = self.kind(key)?;
        let command = match (kind, &order.check) {
            (JobKind::Check, Some(check)) => {
                let shell = ["-c".to_string(), check.check.clone()];
                let rev = order.head.as_ref().map(|head| head.0.clone());
                let (cwd, check) = self.ready_slot(key, order, check, rev.as_deref())?;
                let mut command = self.check_command_for(key, &dir, &cwd, &shell, &check)?;
                self.tools_env(&mut command, &dir, &[]);
                command
            }
            (JobKind::Check, None) => {
                return Err(failed(format!("the order for check {key} has no check")));
            }
            _ => {
                // A model job's tool runs build too: the shared sccache server
                // is started outside its group first, as for a check.
                self.start_sccache(&order.worktree, &self.model_job_env(&order.env))?;
                self.model_command(kind, &dir, order)?
            }
        };
        // Only a check's token is kept, for its base run; a model job's runs
        // with it in its environment and nothing remembers it.
        if let (JobKind::Check, Some(token)) = (kind, &token) {
            let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
            tokens.insert(key.to_string(), token.clone());
        }
        // An activation's token is in its order's environment: no lane
        // token to set, and none to remove, but it reaches `yardd` as its
        // token says all the same.
        let mut command = match kind {
            JobKind::Activation => {
                let mut command = command;
                if order.env.iter().any(|(name, _)| name == "YARD_TOKEN") {
                    self.reach_as_lane(&mut command)?;
                }
                command
            }
            // A helper holds no token, whatever the host's or the order's,
            // and nothing in its order's environment can give it one; nor a
            // job key, since it ends no ticket's job.
            JobKind::Helper => {
                let mut command = self.with_lane_token(command, None)?;
                command.env_remove("YARD_JOB");
                for (name, value) in helper_env_of(order) {
                    command.env(name, value);
                }
                command
            }
            _ => self.with_lane_token(command, token.as_ref())?,
        };
        // A model job names itself to `yard job end` by its key.
        if !matches!(kind, JobKind::Activation | JobKind::Check | JobKind::Helper) {
            command.env("YARD_JOB", key);
            // Where `yard job end` finds the job's worktree: the caller's
            // directory is no evidence of it.
            command.env("YARD_WORKTREE", &order.worktree);
        }
        self.spawn_supervisor(&dir, command)?;
        Ok(JobHandle(key.to_string()))
    }

    /// Leave a [`STOPPED`] tombstone under `key`, and under a check's base
    /// key, when nothing was ever launched there, then stop it as
    /// [`JobRunner::stop`] does: a launch handled later starts nothing.
    pub fn tombstone(&self, key: &str, kind: JobKind) -> Result<(), PortError> {
        check_key(key)?;
        if !self.dir(key).is_dir() {
            self.write_dir(key, |temp| {
                let kind_path = temp.join("kind");
                fs::write(&kind_path, kind.to_string()).map_err(io_failed(&kind_path))?;
                let findings = temp.join("findings");
                fs::write(&findings, "[]").map_err(io_failed(&findings))
            })?;
        }
        self.stop(key)
    }

    /// Lock the job dir, if no supervisor has, with [`STOPPED`], then end the
    /// job as stopped.
    fn stop_run(&self, key: &str) -> Result<(), PortError> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = self.dir(key);
        let lock_path = dir.join("lock");
        if !lock_path.exists() {
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            let tag = format!("stop.{}.{n}", std::process::id());
            supervise::take_lock(&dir, &tag, STOPPED).map_err(io_failed(&lock_path))?;
        }
        let lock = read(&lock_path)?.ok_or_else(|| failed(format!("no lock under key {key}")))?;
        self.end(key, &lock, "stopped", "the job was stopped")
    }

    /// Stop a job and, for a check, its base run and the base checkout.
    fn stop_job_and_base(&self, key: &str) -> Result<(), PortError> {
        self.stop_run(key)?;
        if self.kind(key)? == JobKind::Check {
            // A check's base run goes with it. Claimed before any checkout is
            // made, so a start that comes later finds it stopped.
            let base = base_key(key);
            self.write_base_inputs(&base)?;
            self.stop_run(&base)?;
            self.await_base_start(&base);
            self.drop_base(key, &base)?;
            // So does its rerun, claimed the same way.
            let rerun = rerun_key(key);
            self.write_base_inputs(&rerun)?;
            self.stop_run(&rerun)?;
            // A start of it on another thread may be readying the slot's
            // checkout: the slot is not freed until that has ended.
            self.await_base_start(&rerun);
        }
        Ok(())
    }

    /// Stop the base run of a check, if one was started, and remove its
    /// checkout. A run that was started and outlived a restart, or a change
    /// that unset `check_tests`, must not be left running.
    fn stop_base(&self, key: &str) -> Result<(), PortError> {
        let base = base_key(key);
        if !self.dir(&base).is_dir() {
            return Ok(());
        }
        self.stop_run(&base)?;
        self.await_base_start(&base);
        self.drop_base(key, &base)
    }

    /// Wait for a start of the base run `base` still running on its own
    /// thread: it may be checking out the slot's checkout, which must not
    /// change once the slot is freed for the next build.
    fn await_base_start(&self, base: &str) {
        // `base` may be a rerun: both are registered in `SETUPS`.
        let dir = self.dir(base);
        let setup = SETUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&dir)
            .cloned();
        if let Some(setup) = setup {
            let mut state = setup.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiting += 1;
            setup.done.notify_all();
            drop(
                setup
                    .done
                    .wait_while(state, |state| !state.finished)
                    .unwrap_or_else(PoisonError::into_inner),
            );
            SETUPS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&dir);
        }
    }

    /// How long the model job `key` has left before its order's timeout,
    /// counted from when its supervisor took the job dir: `None` when the
    /// order sets none, or the job dir holds no order or no lock.
    fn time_left(&self, key: &str) -> Result<Option<Duration>, PortError> {
        let Some(limit) = self.job_timeout_ms(key)? else {
            return Ok(None);
        };
        let lock = self.dir(key).join("lock");
        let started = match fs::metadata(&lock).and_then(|meta| meta.modified()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            started => started.map_err(io_failed(&lock))?,
        };
        let ran = started.elapsed().unwrap_or_default();
        Ok(Some(Duration::from_millis(limit).saturating_sub(ran)))
    }

    /// The timeout the order in the job dir `key` sets, in milliseconds.
    fn job_timeout_ms(&self, key: &str) -> Result<Option<u64>, PortError> {
        let order = read(&self.dir(key).join(ORDER))?;
        let order: Option<Order> = order.and_then(|text| serde_json::from_str(&text).ok());
        Ok(order.and_then(|order| order.job_timeout_ms))
    }

    /// End the model job `key`, which ran past its timeout, as failed: mark
    /// its dir [`TIMED_OUT`] first, so a call that dies partway is taken up
    /// again by the next wait, then stop it as [`JobRunner::stop`] does.
    fn time_out(&self, key: &str) -> Result<JobState, PortError> {
        let dir = self.dir(key);
        let marker = dir.join(TIMED_OUT);
        if !marker.exists() {
            let limit = self.job_timeout_ms(key)?.unwrap_or(0);
            let note = supervise::timeout_note(Duration::from_millis(limit));
            let _ = supervise::append(&dir.join("stderr"), &format!("\n{note}"));
            supervise::write_atomic(&marker, &note).map_err(io_failed(&marker))?;
        }
        let lock = dir.join("lock");
        let lock = read(&lock)?.ok_or_else(|| failed(format!("no lock under key {key}")))?;
        self.end(key, &lock, "timeout", "the job ran past its timeout")?;
        Ok(JobState::Failed)
    }

    /// Wait for a check. A check that failed as a run (see [`CheckEnd`]) is
    /// run again once on the same head first (D-424-1): a rerun that passes
    /// makes the check succeed, its failed tests flaky. Of a rerun that
    /// fails, only the tests that failed again go on. Those run again on the
    /// base when the repo sets `check_tests` and the branch holds the base's
    /// head (a branch behind it gets no base run: it is stale, and the
    /// conductor merges the base in first): its result says which fail there
    /// too. A check killed at its timeout gets no rerun: it runs its failed
    /// tests and the ones still running at the kill on the base. A check that
    /// ended some other way gets neither. One that names no test, a build
    /// error for one, or that has no `check_tests` fails with no base run.
    /// Such a check also stops any base run left from before, so none keeps
    /// running or holds a checkout.
    fn wait_check(&self, key: &str, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let begun = Instant::now();
        let Some(ended) = self.supervised(key, timeout)? else {
            return Ok(None);
        };
        if check_state(&ended) == JobState::Succeeded {
            return Ok(Some(JobState::Succeeded));
        }
        let end = CheckEnd::of(&ended);
        let failed = if end == CheckEnd::Failed {
            let rerun = rerun_key(key);
            if !self.dir(&rerun).join("lock").exists() {
                self.start_rerun(key, &rerun)?;
            }
            let left = timeout.saturating_sub(begun.elapsed());
            let Some(again) = self.supervised(&rerun, left)? else {
                return Ok(None);
            };
            if check_state(&again) == JobState::Succeeded {
                self.stop_base(key)?;
                return Ok(Some(JobState::Succeeded));
            }
            self.after_rerun(key)?.0
        } else {
            let (failed, running) = self.check_named(key)?;
            failed.into_iter().chain(running).collect()
        };
        let no_base = self.config.check_tests.is_none();
        let ran = matches!(end, CheckEnd::Failed | CheckEnd::TimedOut);
        if failed.is_empty() || no_base || !ran {
            self.stop_base(key)?;
            return Ok(Some(JobState::Failed));
        }
        // A branch that lacks main's head is stale whatever failed: the
        // conductor merges main in and checks again before any base verdict,
        // so no base run is made for it (D-241-1).
        let lane = self.lane(key)?;
        if self
            .git_for(key)
            .lacks_base(&lane, &self.config.base_branch)?
        {
            self.stop_base(key)?;
            return Ok(Some(JobState::Failed));
        }
        let base = base_key(key);
        // A check whose token this runner lost in a restart gets no base
        // run: one with no token would fail to authenticate. The check
        // fails marked `token_lost`, and the conductor runs it again as a
        // new job with a fresh token (D-497-1). A base run already started
        // keeps going.
        if !self.dir(&base).join("lock").exists() && self.lost_token(key) {
            let marker = self.dir(key).join(TOKEN_LOST);
            fs::write(&marker, "").map_err(io_failed(&marker))?;
            self.stop_base(key)?;
            return Ok(Some(JobState::Failed));
        }
        let left = timeout.saturating_sub(begun.elapsed());
        if !self.start_base_within(key, &base, &failed, left)? {
            return Ok(None);
        }
        let left = timeout.saturating_sub(begun.elapsed());
        if self.supervised(&base, left)?.is_none() {
            return Ok(None);
        }
        self.drop_base(key, &base)?;
        Ok(Some(JobState::Failed))
    }
}

/// Write a job's inputs from its order into `temp`.
fn fill_inputs(temp: &Path, order: &Order) -> Result<(), PortError> {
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

/// Whether `log` shows `test` passing: its own libtest line
/// `test <test> ... ok`, with or without the timestamp prefix. A name in a
/// failure message, a longer name or a runner that prints no pass line shows
/// nothing.
fn passes_in(log: &str, test: &str) -> bool {
    let line = format!("test {test} ... ok");
    log.lines().any(|text| {
        text.trim_end()
            .strip_suffix(line.as_str())
            .is_some_and(|head| {
                !head
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
    })
}

/// The key of a failed check's rerun.
fn rerun_key(key: &str) -> String {
    format!("{key}{RERUN_SUFFIX}")
}

/// Whether the process a `lock` file names, `<pid> <start time>`, still runs:
/// a pid that is gone, or that something else has since taken, does not.
/// A pid with no process at all is known gone without running `ps`.
pub(crate) fn alive(lock: &str) -> bool {
    #[cfg(test)]
    ALIVE_ASKS.with(|asks| asks.set(asks.get() + 1));
    let (pid, start) = lock.split_once(' ').unwrap_or((lock, ""));
    let Ok(pid) = pid.parse::<u32>() else {
        return false;
    };
    // SAFETY: kill takes plain integers and touches no memory; signal 0
    // only asks whether the pid exists.
    let gone = unsafe { kill(pid as i32, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    !gone && !start.is_empty() && process_start(pid).as_deref() == Some(start)
}

/// What the host says of a process's start time.
#[derive(Debug, PartialEq)]
pub(crate) enum Start {
    /// The process runs, and started then.
    At(String),
    /// There is no such process, or it only waits to be reaped.
    Gone,
    /// The host could not say: `ps` did not run or its answer was not read.
    Unreadable,
}

/// The start time of `pid` as the host gives it, telling a process that is
/// gone from a start time that could not be read.
fn read_start(pid: u32) -> Start {
    let Ok(out) = Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Start::Unreadable;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let text = text.trim();
    if text.is_empty() {
        return match out.status.success() {
            true => Start::Unreadable,
            false => Start::Gone,
        };
    }
    match text.split_once(' ') {
        Some((state, _)) if state.starts_with('Z') => Start::Gone,
        Some((_, start)) if out.status.success() && !start.trim().is_empty() => {
            Start::At(start.trim().to_string())
        }
        _ => Start::Unreadable,
    }
}

/// Whether the supervisor a `lock` file names, `<pid> <start time>`, still
/// holds its job, as a listing of the job dirs reads it: [`alive`], except
/// that where the start time cannot be had, from the lock (the host gave none
/// to its supervisor) or from the host now, the pid alone decides.
pub(crate) fn lock_held(lock: &str) -> bool {
    lock_held_with(lock, read_start)
}

fn lock_held_with(lock: &str, start_of: impl Fn(u32) -> Start) -> bool {
    let (pid, start) = lock.split_once(' ').unwrap_or((lock, ""));
    let Ok(pid) = pid.trim().parse::<u32>() else {
        return false;
    };
    // SAFETY: kill takes plain integers and touches no memory; signal 0
    // only asks whether the pid exists.
    let gone = unsafe { kill(pid as i32, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    if gone {
        return false;
    }
    let start = start.trim();
    if start.is_empty() {
        return true;
    }
    match start_of(pid) {
        Start::At(now) => now == start,
        Start::Gone => false,
        Start::Unreadable => true,
    }
}

#[cfg(test)]
mod lock_held_tests {
    use super::*;

    /// A recorded start time the host cannot now read falls back to the pid.
    #[test]
    fn a_start_time_the_host_cannot_read_falls_back_to_the_pid_test() {
        let me = std::process::id();
        let lock = format!("{me} Thu Jan  1 00:00:00 1970");
        assert!(lock_held_with(&lock, |_| Start::Unreadable));
        assert!(!lock_held_with(&lock, |_| Start::At("other".to_string())));
        assert!(!lock_held_with(&lock, |_| Start::Gone));
        assert!(lock_held_with(&lock, |_| Start::At(
            "Thu Jan  1 00:00:00 1970".to_string()
        )));
    }
}

/// Block until the process `pid` ends, at most `timeout`: `true` once it has
/// ended (or there was none), `false` when it still runs at the timeout. Any
/// process's end, not only a child's, so a test can wait for a supervisor.
#[doc(hidden)]
pub fn wait_gone(pid: u32, timeout: Duration) -> io::Result<bool> {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    wait_pid(pid, timeout)
}

#[cfg(target_os = "linux")]
fn wait_pid(pid: libc::pid_t, timeout: Duration) -> io::Result<bool> {
    // SAFETY: pidfd_open takes plain integers and returns a new fd we own.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ESRCH) => Ok(true),
            _ => Err(error),
        };
    }
    let fd = fd as libc::c_int;
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: `poll` is one valid pollfd; `fd` is ours and closed once.
    let ready = unsafe { libc::poll(&mut poll, 1, millis) };
    let error = io::Error::last_os_error();
    // SAFETY: as above.
    unsafe { libc::close(fd) };
    match ready {
        0 => Ok(false),
        n if n > 0 => Ok(true),
        _ => Err(error),
    }
}

#[cfg(not(target_os = "linux"))]
fn wait_pid(pid: libc::pid_t, timeout: Duration) -> io::Result<bool> {
    // SAFETY: kqueue takes no arguments and returns a new fd we own.
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: kevent is plain data, valid zeroed.
    let mut change: libc::kevent = unsafe { std::mem::zeroed() };
    change.ident = pid as libc::uintptr_t;
    change.filter = libc::EVFILT_PROC;
    change.flags = libc::EV_ADD | libc::EV_ONESHOT;
    change.fflags = libc::NOTE_EXIT;
    // SAFETY: as above.
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    let wait = libc::timespec {
        tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_nsec: libc::c_long::from(timeout.subsec_nanos() as i32),
    };
    // SAFETY: one change and room for one event, both valid; `queue` is ours.
    let ready = unsafe { libc::kevent(queue, &change, 1, &mut event, 1, &wait) };
    let error = io::Error::last_os_error();
    // SAFETY: `queue` is ours and closed once.
    unsafe { libc::close(queue) };
    match ready {
        0 => Ok(false),
        // A process already gone cannot be watched: it has ended.
        n if n > 0 && event.flags & libc::EV_ERROR != 0 => match event.data as i32 {
            libc::ESRCH => Ok(true),
            code => Err(io::Error::from_raw_os_error(code)),
        },
        n if n > 0 => Ok(true),
        _ if error.raw_os_error() == Some(libc::ESRCH) => Ok(true),
        _ => Err(error),
    }
}

/// When the process `pid` started, as `ps` prints it, or `None` when there is
/// no such process, or it has ended and only waits to be reaped. With the pid
/// it names one process: a pid another process has since taken has another
/// start time.
pub(crate) fn process_start(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (state, start) = text.trim().split_once(' ')?;
    let start = start.trim();
    (out.status.success() && !state.starts_with('Z') && !start.is_empty())
        .then(|| start.to_string())
}

/// Kill the process group `pid` leads, reap its leader when it is ours, and
/// wait for the group to empty, however long that takes: SIGKILL arrives
/// asynchronously, so members can outlive the leader for a while. When this
/// process leads its own session, as the supervisor does, every other member
/// of that session is killed too, which reaches a descendant that moved to a
/// process group of its own.
pub(super) fn kill_group(pid: u32, child: Option<&mut std::process::Child>) {
    let group = format!("-{pid}");
    let killed = Command::new("kill")
        .args(["-KILL", "--", &group])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Some(child) = child {
        if !killed.is_ok_and(|status| status.success()) {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
    let me = std::process::id() as i32;
    // SAFETY: getsid takes a plain integer and touches no memory.
    if unsafe { getsid(0) } == me {
        let _ = end_session(me, SIGKILL, true, STOP_WAIT);
    }
    wait_until_gone(|| {
        let alive = group_alive(pid as i32);
        if alive {
            // SAFETY: kill takes plain integers and touches no memory.
            unsafe { kill(-(pid as i32), SIGKILL) };
        }
        alive
    });
}

/// Poll `alive` until it answers `false`. There is no deadline: a member stuck
/// in the kernel still holds the checkout, so the caller, and the slot behind
/// it, stays held until the member is gone rather than count a wait that ran
/// out as a clean exit.
fn wait_until_gone(mut alive: impl FnMut() -> bool) {
    while alive() {
        thread::sleep(POLL / 4);
    }
}

/// Whether the process group `pgid` has any member, a dying one included:
/// macOS answers EPERM for a member that is still being torn down.
fn group_alive(pgid: i32) -> bool {
    // SAFETY: kill takes plain integers and touches no memory; signal 0 only
    // asks whether the group exists.
    let answer = unsafe { kill(-pgid, 0) };
    answer == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

unsafe extern "C" {
    fn getsid(pid: i32) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
}

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

/// The live processes, zombies left out, whose session id is `sid`. `pgrep`
/// has no session option on macOS, so this lists every process with `ps` and
/// asks `getsid` about each; one that ended meanwhile is no member.
fn session_members(sid: i32) -> Result<Vec<i32>, PortError> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,stat="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| failed(format!("ps: {error}")))?;
    if !out.status.success() {
        return Err(failed(format!("ps: {}", out.status)));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let live = text.lines().filter_map(|line| {
        let (pid, state) = line.trim().split_once(' ')?;
        let pid: i32 = pid.parse().ok()?;
        (!state.trim_start().starts_with('Z')).then_some(pid)
    });
    // SAFETY: getsid takes a plain integer and touches no memory.
    Ok(live.filter(|pid| unsafe { getsid(*pid) } == sid).collect())
}

/// Send `signal` to every process in the session `sid` and wait up to `wait`
/// for it to empty. With `repeat`, members that appear meanwhile are signalled
/// too, so no process escapes by forking.
fn end_session(sid: i32, signal: i32, repeat: bool, wait: Duration) -> Result<bool, PortError> {
    let deadline = Instant::now() + wait;
    let mut sent = false;
    loop {
        let members = session_members(sid)?;
        if members.is_empty() {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        if repeat || !sent {
            for pid in members
                .into_iter()
                .filter(|pid| *pid != std::process::id() as i32)
            {
                // SAFETY: kill takes plain integers and touches no memory.
                unsafe { kill(pid, signal) };
            }
            sent = true;
        }
        thread::sleep(POLL / 4);
    }
}

/// Stop every process in the session of the supervisor a `lock` file names,
/// `<pid> <start time>`: TERM, a bounded wait, then KILL, and confirm the
/// session is empty. The supervisor's session id is its pid, and no pid is
/// reused while a session of that id has members. So a process now running
/// under that pid with another start time is a stranger and the session is
/// empty; a pid whose process cannot be told from the supervisor is an error.
fn stop_session(lock: &str) -> Result<(), PortError> {
    let (sid, start) = lock.trim().split_once(' ').unwrap_or((lock.trim(), ""));
    let sid: i32 = sid
        .parse()
        .ok()
        .filter(|sid| *sid > 1)
        .ok_or_else(|| failed(format!("not a supervisor lock: {lock:?}")))?;
    match process_start(sid as u32) {
        Some(_) if start.is_empty() => {
            return Err(failed(format!(
                "cannot tell process {sid} from the supervisor"
            )));
        }
        Some(now) if now != start => return Ok(()),
        _ => {}
    }
    if end_session(sid, SIGTERM, false, STOP_WAIT)? || end_session(sid, SIGKILL, true, STOP_WAIT)? {
        return Ok(());
    }
    Err(failed(format!("session {sid} outlived SIGKILL")))
}

fn check_state(ended: &str) -> JobState {
    match ended.trim() {
        "0" => JobState::Succeeded,
        _ => JobState::Failed,
    }
}

/// The section a repair job's prompt gets, in the briefs dir: the failed
/// tests, the end of the check's output, the path of its log and the
/// repair's end form. A repair resumes the session that wrote the code, so
/// its rules are a section and not a brief of their own
/// (`docs/design/pipeline.md`, section 5).
pub const REPAIR_BRIEF: &str = "repair.md";

/// The heading a brief's ending lines start under.
const HOW_TO_END: &str = "## How to end";

/// What a resumed session is told in place of the ticket, in the briefs
/// dir: `{{news}}` is what is new on it since the session's last prompt,
/// empty when nothing is.
pub const RESUMED_BRIEF: &str = "resumed.md";

fn resumed_brief(briefs: &crate::briefs::Briefs, news: &str) -> Result<String, PortError> {
    let text = briefs
        .fill(RESUMED_BRIEF, &[("news", news.trim())])
        .map_err(failed)?;
    Ok(format!("{}\n", text.trim_end()))
}

/// What a session that does not get the job's environment is told so it
/// can end its job, in the briefs dir: `{{facts}}`, `{{command}}` and
/// `{{build}}` are filled in by the supervisor (`builtin.rs`).
pub const ENDING_BRIEF: &str = "ending.md";

/// What every model session's prompt ends with, in the briefs dir, on every
/// harness: run each command in the foreground and never end a turn waiting
/// on a background task, which a non-interactive session stops.
pub const EVERY_JOB_BRIEF: &str = "every-job.md";

/// The section a `task` ticket's question brief gets, in the briefs dir.
pub const TASK_QUESTIONS_BRIEF: &str = "questions-task.md";

/// The brief of a fix job sent a merge of main that conflicts, in the briefs
/// dir, in place of the fix brief.
pub const MERGE_BRIEF: &str = "merge.md";

/// The brief of the review of a merge of main's resolution, in the briefs
/// dir, in place of the review brief.
pub const MERGE_REVIEW_BRIEF: &str = "review-merge.md";

/// How many lines from the end of the check's output a repair brief quotes.
const REPAIR_LINES: usize = 200;

/// The repair section: the failed tests, `output` (the end of the check's
/// output) and the path of the full log.
/// A check killed at `check_timeout_secs` lists its failed tests, then the
/// ones still running at the kill.
fn repair_section(template: &str, failure: &CheckFailure, output: &str) -> String {
    let failed = failure.tests.iter().map(|test| format!("- `{test}`\n"));
    let tests: String = match &failure.running {
        None if failure.tests.is_empty() => "- (none named: the check failed before any test, such as a compile, format or lint error)\n".to_string(),
        None => failed.collect(),
        Some(running) if failure.tests.is_empty() && running.is_empty() => "- (none named: the check was killed at check_timeout_secs, and its log names no test as failed or still running; read the end of its output below)\n".to_string(),
        Some(running) => {
            let note = running.is_empty().then(|| "- the check was killed at check_timeout_secs, and its log names no test as still running\n".to_string());
            failed
                .chain(running.iter().map(|test| {
                    format!("- `{test}`: still running when the check was killed at check_timeout_secs\n")
                }))
                .chain(note)
                .collect()
        }
    };
    template
        .replace("{{tests}}", &tests)
        .replace("{{output}}", output)
        .replace("{{log}}", &failure.log)
}

/// The last [`REPAIR_LINES`] lines of the check's log at `log`, read only
/// when the log resolves, symlinks followed, to a file inside `state`, the
/// job dirs. `yardd` never opens a path a worker could have named: a log
/// anywhere else, such as a key or the store, is not read.
fn check_output(state: &Path, log: &str) -> String {
    let resolved = fs::canonicalize(state).and_then(|state| {
        let log = fs::canonicalize(log)?;
        match log.starts_with(&state) {
            true => Ok(log),
            false => Err(io::Error::other("it is outside yard's job dirs")),
        }
    });
    resolved
        .and_then(|log| fs::read(&log))
        .map(|bytes| {
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len().saturating_sub(REPAIR_LINES)..].join("\n")
        })
        .unwrap_or_else(|error| format!("(the log cannot be read: {error})"))
}

/// The prompt for a model job: the kind's template with its placeholders
/// filled. The brief goes in last, so text in it is never taken for a
/// placeholder.
/// `base` is the repo's base branch, the value of `{{base}}`.
fn fill(template: &str, spec: &JobSpec, base: &str) -> String {
    let findings: String = spec
        .findings
        .iter()
        .map(|finding| {
            let Finding {
                id, cause, body, ..
            } = finding;
            format!("- [{}] ({cause}) {body}\n", id.0)
        })
        .collect();
    let (main, files) = match &spec.conflict {
        Some(conflict) => (
            conflict.main.0.clone(),
            conflict
                .files
                .iter()
                .map(|file| format!("- `{file}`\n"))
                .collect(),
        ),
        None => (String::new(), String::new()),
    };
    let ticket = spec.ticket.to_string();
    let resolution = spec.merge_review.as_deref().unwrap_or_default();
    // One pass over the template: a value is never searched for placeholders,
    // so a finding, a diff or a brief that quotes `{{docs}}` reaches the job as
    // written.
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        filled.push_str(&rest[..start]);
        rest = &rest[start..];
        let value = [
            ("{{ticket}}", ticket.as_str()),
            ("{{main}}", main.as_str()),
            ("{{base}}", base),
            ("{{files}}", files.as_str()),
            ("{{findings}}", findings.as_str()),
            ("{{docs}}", spec.docs.as_str()),
            ("{{brief}}", spec.brief.as_str()),
            ("{{resolution}}", resolution),
        ]
        .into_iter()
        .find(|(name, _)| rest.starts_with(name));
        match value {
            Some((name, value)) => {
                filled.push_str(value);
                rest = &rest[name.len()..];
            }
            None => {
                filled.push_str("{{");
                rest = &rest[2..];
            }
        }
    }
    filled.push_str(rest);
    filled
}

/// Whether the record says `DONE` or `DONE_WITH_CONCERNS`.
fn done(record: &Value) -> bool {
    matches!(
        record.pointer(STATUS).and_then(Value::as_str),
        Some("DONE" | "DONE_WITH_CONCERNS")
    )
}

/// The record's final text, when it has one that is a string.
fn text(record: &Value) -> Option<&str> {
    record.pointer(TEXT).and_then(Value::as_str)
}

/// The token count: input plus output. `Ok(None)` when the record does not
/// give one, `Err` when it gives one that is not a whole number.
fn tokens(record: &Value) -> Result<Option<u64>, ()> {
    let count = |field| match record.pointer(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(()),
    };
    match (count(INPUT_TOKENS)?, count(OUTPUT_TOKENS)?) {
        (Some(input), Some(output)) => input.checked_add(output).map(Some).ok_or(()),
        _ => Ok(None),
    }
}

/// Every count and the cost the record gives; what it lacks, or gives in a
/// form that is not a whole count, a finite non-negative cost or a bool, is
/// unknown.
fn usage(record: &Value) -> Usage {
    let count = |field| record.pointer(field).and_then(Value::as_u64);
    let string = |field| {
        record
            .pointer(field)
            .and_then(Value::as_str)
            .map(String::from)
    };
    Usage {
        input_tokens: count(INPUT_TOKENS),
        output_tokens: count(OUTPUT_TOKENS),
        cache_read_tokens: count(CACHE_READ_TOKENS),
        cache_write_tokens: count(CACHE_WRITE_TOKENS),
        cost_usd: record
            .pointer(COST_USD)
            .and_then(Value::as_f64)
            .filter(|cost| cost.is_finite() && *cost >= 0.0),
        cost_estimated: record.pointer(COST_ESTIMATED).and_then(Value::as_bool),
        session_id: string("/yard/sessionId"),
        harness: string("/yard/harness"),
        harness_version: string("/yard/harnessVersion"),
        model_reported: string("/yard/modelReported"),
        retries: record
            .pointer("/yard/retries")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        sends_refused: record
            .pointer("/yard/sendsRefused")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        // The harness layer keeps a run's own cost apart from a resumed
        // session's earlier runs, and times no run: these were `delegate`'s.
        cost_per_session: None,
        duration_ms: None,
        compactions: record
            .pointer("/yard/compactions")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        last_context: count("/yard/lastContext"),
    }
}

/// The harness entry the order in job dir `dir` picked, when it has one.
fn ordered_harness(dir: &Path) -> Option<HarnessOrder> {
    let text = fs::read_to_string(dir.join(ORDER)).ok()?;
    serde_json::from_str::<Order>(&text).ok()?.harness
}

/// The usage of a job that left no record, from the turns its session log
/// kept: the cost estimated from them at its model's price, as the harness
/// does for a run that reports none, and unknown when the model has none.
fn logged_usage(used: &harness::Usage, picked: Option<&HarnessOrder>) -> Usage {
    let cost_usd = picked.and_then(|picked| harness::pricing::cost(&picked.model, used));
    Usage {
        input_tokens: Some(used.input),
        output_tokens: Some(used.output),
        cache_read_tokens: Some(used.cache_read),
        cache_write_tokens: Some(used.cache_write),
        cost_estimated: cost_usd.map(|_| true),
        cost_usd,
        ..Usage::default()
    }
}

/// A job succeeded only when its record says `DONE` or
/// `DONE_WITH_CONCERNS` (what a reviewer with findings ends on: the job did
/// its work, and the check and the reviews judge the result), its text is a string holding the output its kind must end with, and its
/// token count, if it has one, is well formed. Anything else failed: never a
/// guess. An author's job ends through `yard job end`: for it the record
/// says only whether its turn ended well, and what it recorded decides the
/// rest. A questions job or a diagnosis that ends `NEEDS_CONTEXT` ended its
/// turn well, as one that asked a question through the tool does.
fn record_state(kind: JobKind, record: Option<&Value>) -> JobState {
    let Some(record) = record else {
        return JobState::Failed;
    };
    let asked = matches!(kind, JobKind::Questions | JobKind::Diagnose)
        && record.pointer(STATUS).and_then(Value::as_str) == Some("NEEDS_CONTEXT");
    match (done(record) || asked) && text(record).is_some() && tokens(record).is_ok() {
        true => JobState::Succeeded,
        false => JobState::Failed,
    }
}

/// Walk `list` and take the first entry the rules of `docs/design/models.md`
/// section 3 allow. The family rules: a review, behaviour or verify job never
/// runs on a family recorded on the ticket's build and fix jobs; a fix job
/// takes the build's family when the list has an entry of it. An entry whose
/// `harness` the ticket is marked `not-harness:` for is passed over
/// (move.md section 9). The quota rules: an entry whose provider is out is
/// skipped (a job that fails on a limit marks its provider out, so its retry
/// takes another entry), as is one whose reading is `depleted` or under its
/// provider's `min_left`; of those left, an entry whose reading is known to
/// have room is taken before one with no reading, each in list order.
pub fn pick_from(list: &[Model], spec: &JobSpec) -> Pick {
    let reviews = matches!(
        spec.kind,
        JobKind::Review | JobKind::Behaviour | JobKind::Verify
    );
    let quota = &spec.quota;
    // Quota's own reason an entry may not run: its provider is out, or this
    // job already hit its limit on it.
    // A dispatch stop on this host bars the entry the same way.
    let quota_bar = |entry: &Model| {
        let name = entry.name();
        quota.stopped.get(&name).cloned().or_else(|| {
            quota
                .bar(&entry.provider, entry.quota_key.as_deref())
                .cloned()
                .or_else(|| {
                    quota
                        .tried
                        .contains(&name)
                        .then(|| QuotaView::tried_why(&name))
                })
        })
    };
    // The build's family is a preference only while the list has an entry of
    // it that may run: with every one out, or passed over for its harness, a
    // fix takes another family (section 3).
    let builder = match spec.kind {
        JobKind::Fix => spec.builder.as_ref().filter(|family| {
            list.iter().any(|entry| {
                &entry.family == *family && !marked_off(entry, spec) && quota_bar(entry).is_none()
            })
        }),
        _ => None,
    };
    let listed: Vec<(String, String)> = list
        .iter()
        .map(|entry| (entry.model.clone(), entry.provider.clone()))
        .collect();
    let marked: Vec<String> = list
        .iter()
        .filter(|entry| marked_off(entry, spec))
        .map(Model::name)
        .collect();
    // Each entry and why it may not run; `None` for one that may.
    let barred: Vec<Option<String>> = list
        .iter()
        .map(|entry| match builder {
            _ if marked_off(entry, spec) => Some(format!(
                "{MARKED_OFF}{}",
                entry.harness.as_deref().unwrap_or_default()
            )),
            _ if reviews && spec.authors.contains(&entry.family) => Some(family_why(&entry.family)),
            Some(family) if *family != entry.family => {
                Some(format!("not the build's family {family}"))
            }
            _ => quota_bar(entry),
        })
        .collect();
    let may = |i: &usize| barred[*i].is_none();
    let known = |i: &usize| quota.is_known(&list[*i].provider, list[*i].quota_key.as_deref());
    // The retry of a job that never reached a model stays on the entry that
    // job ran on, for any reason but its own rules: quota, read since, does
    // not move it (section 3).
    let same = quota.same.as_ref().and_then(|name| {
        let at = list.iter().position(|entry| entry.name() == *name)?;
        let rules = match builder {
            _ if marked_off(&list[at], spec) => false,
            _ if quota.stopped.contains_key(name) => false,
            _ if reviews && spec.authors.contains(&list[at].family) => false,
            Some(family) => *family == list[at].family,
            None => true,
        };
        rules.then_some(at)
    });
    // The lane's session's model is taken ahead of the list's order while
    // it may run: quota and the ticket's marks bar it, the build's family
    // does not, since the session is the build's own or replaced it
    // (`docs/design/pipeline.md`, section 4).
    let continues = spec.lane.session_model.as_deref().map(model_id);
    let session = continues.and_then(|id| {
        list.iter().position(|entry| {
            entry.model == id && !marked_off(entry, spec) && quota_bar(entry).is_none()
        })
    });
    let chosen = same.or(session).or_else(|| {
        (0..list.len())
            .filter(may)
            .find(known)
            .or_else(|| (0..list.len()).find(may))
    });
    let skipped = list
        .iter()
        .zip(&barred)
        .take(chosen.unwrap_or(list.len()))
        .map(|(entry, why)| {
            let why = match (&quota.same, same, why) {
                (Some(name), Some(_), _) => format!("the retry stays on {name}"),
                (_, _, Some(why)) => why.clone(),
                (..) if session.is_some() => format!(
                    "the lane's session runs on {}",
                    continues.unwrap_or_default()
                ),
                (..) => format!(
                    "no reading of {}: tried after an entry known to have room",
                    entry.provider
                ),
            };
            (entry.name(), why)
        })
        .collect();
    Pick {
        chosen: chosen.map(|i| JobModel {
            model: list[i].name(),
            family: list[i].family.clone(),
            provider: list[i].provider.clone(),
        }),
        skipped,
        list: listed,
        marked,
        harness_gap: false,
    }
}

/// The model id of an entry's name, `<model>[:<effort>]`, effort left out.
pub fn model_id(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((id, "low" | "medium" | "high" | "xhigh" | "max")) => id,
        _ => name,
    }
}

/// Why an entry of a family that wrote the change may not run a review,
/// behaviour or verify job.
pub fn family_why(family: &str) -> String {
    format!("family {family} wrote the change")
}

/// What a pick says of an entry passed over for its harness, before the
/// harness's name.
pub const MARKED_OFF: &str = "the ticket is marked not-harness:";

/// Whether the ticket's `not-harness:` marks pass `entry` over.
fn marked_off(entry: &Model, spec: &JobSpec) -> bool {
    entry
        .harness
        .as_ref()
        .is_some_and(|harness| spec.not_harness.contains(harness))
}

/// [`pick_from`] over `list` on a host that refuses the harness `refuses`
/// names for an entry: such an entry is passed over, with that reason, and
/// the pick is a harness gap when no entry is chosen and the ticket's
/// `not-harness` marks pass over each entry the host leaves (D-164-1).
pub fn pick_refused(
    list: &[Model],
    spec: &JobSpec,
    refuses: impl Fn(&Model) -> Option<String>,
) -> Pick {
    let usable: Vec<Model> = list
        .iter()
        .filter(|entry| refuses(entry).is_none())
        .cloned()
        .collect();
    let mut pick = pick_from(&usable, spec);
    pick.harness_gap = pick.chosen.is_none()
        && !list.is_empty()
        && usable.iter().all(|entry| marked_off(entry, spec));
    // Only an entry before the one chosen was passed over: a refused entry
    // after it is no fallback (models.md, section 3).
    let before = pick
        .chosen
        .as_ref()
        .and_then(|chosen| list.iter().position(|entry| entry.name() == chosen.model))
        .unwrap_or(list.len());
    for entry in &list[..before] {
        if let Some(name) = refuses(entry) {
            let why = format!("this host refuses harness {name}");
            pick.skipped.push((entry.name(), why));
        }
    }
    pick.list = list
        .iter()
        .map(|entry| (entry.model.clone(), entry.provider.clone()))
        .collect();
    pick.marked = list
        .iter()
        .filter(|entry| marked_off(entry, spec))
        .map(Model::name)
        .collect();
    pick
}

/// Why no entry of a step's list may run: each entry and the rule that
/// passed over it.
pub fn unusable(kind: JobKind, tier: Tier, skipped: &[(String, String)]) -> String {
    let entries: Vec<String> = skipped
        .iter()
        .map(|(model, why)| format!("{model} ({why})"))
        .collect();
    format!(
        "no entry of the {kind} list at tier {tier} is usable: {}",
        entries.join(", ")
    )
}

/// Keys name dirs, so only plain names are accepted.
pub(crate) fn check_key(key: &str) -> Result<(), PortError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    match !key.is_empty() && key.chars().all(plain) {
        true => Ok(()),
        false => Err(failed(format!("not a usable job key: {key:?}"))),
    }
}

impl JobRunner for LiveJobRunner {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.pick_entry(spec)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        let check = self.check_order();
        Some(
            std::iter::once(check.check)
                .chain(check.check_env)
                .collect(),
        )
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        // Checked on every launch, also when a dir is left from a failed start
        // with no lock: that dir may be older than the tier now set.
        let order = self.prepare(spec)?;
        self.launch(key, &order)
    }

    /// A job exists once its supervisor, or a stop, has taken the job dir's
    /// lock.
    fn ends_through_tool(&self, _kind: JobKind) -> bool {
        self.through_tool
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.through_tool || !crate::conductor::ends_only_through_tool(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.resumable_id(&job.0).is_ok()
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        let Some(was) = ordered_harness(&self.dir(&job.0)) else {
            return true;
        };
        self.config
            .harness
            .serving(model)
            .is_none_or(|now| now.name == was.name)
    }

    /// A new job under `key` that resumes `from`'s harness session
    /// with `prompt`. It is a job of `spec`'s kind in every other way: its
    /// model, findings and timeout come from `spec`.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        let mut order = self.prepare(spec)?;
        // A lane's resume has its prompt from `prepare`.
        if spec.lane.news.is_none() {
            order.prompt = Some(prompt.to_string());
        }
        order.resume = Some(from.0.clone());
        self.launch(key, &order)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        check_key(key)?;
        let found = self.dir(key).join("lock").exists();
        Ok(found.then(|| JobHandle(key.to_string())))
    }

    /// Stops it as a lost job is stopped (see the module docs): a model job
    /// is asked to stop on its `ctl` first.
    ///
    /// A job dir with no lock may have a supervisor on its way that has not
    /// locked yet. The stop takes the lock first, with [`STOPPED`] in it, so
    /// that supervisor exits with [`LOCKED`] and never runs the job. A
    /// supervisor that wins the race is stopped as usual. With no job dir no
    /// supervisor was started: its inputs are written before.
    fn stop(&self, key: &str) -> Result<(), PortError> {
        check_key(key)?;
        if !self.dir(key).is_dir() {
            return Ok(());
        }
        // The token is forgotten after the base checkout is removed, which
        // runs git as the lane.
        let stopped = self.stop_job_and_base(key);
        self.forget_token(key);
        stopped
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        loop {
            if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                return Ok(state);
            }
        }
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let kind = self.kind(key)?;
        if kind == JobKind::Check {
            let state = self.wait_check(key, timeout)?;
            if state.is_some() {
                self.forget_token(key);
                // The wait is over: its base run has ended, or none is due.
                let wait = self.dir(key).join(BASE_WAIT);
                match fs::remove_file(&wait) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        return Err(io_failed(&wait)(error));
                    }
                    _ => {}
                }
            }
            return Ok(state);
        }
        // The supervisor holds the job to its limit. A job it marked timed
        // out fails; so does one still running past the limit, for a
        // supervisor that died. One that ended within it keeps its end,
        // however late it is seen.
        if self.dir(key).join(TIMED_OUT).exists() {
            return self.time_out(key).map(Some);
        }
        let left = self.time_left(key)?;
        let timeout = left.map_or(timeout, |left| timeout.min(left));
        let ended = match self.ended_record(key, timeout)? {
            None => None,
            Some(Err(state)) => return Ok(Some(state)),
            Some(Ok(record)) => Some(record),
        };
        let Some(record) = ended else {
            return match self.time_left(key)? {
                Some(Duration::ZERO) => self.time_out(key).map(Some),
                _ => Ok(None),
            };
        };
        if self.dir(key).join(TIMED_OUT).exists() {
            return self.time_out(key).map(Some);
        }
        Ok(Some(record_state(kind, record.as_ref())))
    }

    /// A model job's supervisor is reached on its `ctl`; a check takes no
    /// message, and a host with `send_mid_run` false takes none.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if !self.send_mid_run || self.kind(key)? == JobKind::Check {
            return Ok(harness::Sent::Ended);
        }
        builtin::send(&self.dir(key), text).map_err(|e| failed(format!("send to {key}: {e}")))
    }

    /// A model job's total so far, from what its supervisor has written:
    /// the record once the job has ended, else the usage of the turns so
    /// far. `None` for a check and while no turn has reported any.
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if self.kind(key)? == JobKind::Check {
            return Ok(None);
        }
        let dir = self.dir(key);
        Ok(match builtin::read_record(&dir) {
            Some(record) => tokens(&record).ok().flatten(),
            None => builtin::tokens_so_far(&dir),
        })
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if self.kind(key)? == JobKind::Check {
            return Ok(None);
        }
        let events = read(&self.dir(key).join(builtin::EVENTS))?.unwrap_or_default();
        Ok(Some(compactions::in_events(&events, ended)))
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let kind = self.kind(key)?;
        let dir = self.dir(key);
        let failed_launch = |log: &str| JobResult {
            log: dir.join(log).display().to_string(),
            tokens: None,
            usage: Usage::default(),
            output: JobOutput::None,
            errors: None,
            cut: false,
        };
        if kind == JobKind::Check {
            let (failed, flaky) = self.after_rerun(key)?;
            let running = self.check_named(key)?.1;
            // With no `check_tests` there is no base run, so none fails there.
            // A base run killed at its timeout fails the tests it names as
            // still running too.
            let (on_base, base_timed_out) = match self.config.check_tests {
                Some(_) => {
                    let base = base_key(key);
                    let (mut on_base, running) = self.check_named(&base)?;
                    on_base.extend(running);
                    (on_base, self.timed_out_check(&base)?)
                }
                None => (Vec::new(), false),
            };
            // A base run killed at its timeout: every test it names is
            // failing on main, whether or not the branch's log named it.
            let failed_on_base = match base_timed_out {
                true => on_base,
                false => failed
                    .iter()
                    .chain(&running)
                    .filter(|test| on_base.contains(test))
                    .cloned()
                    .collect(),
            };
            return Ok(JobResult {
                log: dir.join("stdout").display().to_string(),
                tokens: None,
                usage: Usage::default(),
                errors: None,
                cut: false,
                output: JobOutput::Check {
                    failed,
                    failed_on_base,
                    exit: read(&dir.join("exit"))?
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    flaky,
                    running,
                    base_timed_out,
                    token_lost: dir.join(TOKEN_LOST).exists(),
                    test_report: self.report_problem(key)?,
                },
            });
        }
        // The runner a job's usage is recorded under: the harness its record
        // names, else the one its order picked, so a job that left no
        // record still says which runner wrote it.
        let picked = ordered_harness(&dir);
        let named = |mut usage: Usage| {
            if usage.harness.is_none() {
                usage.harness = picked.as_ref().map(|picked| picked.name.clone());
            }
            usage
        };
        let record = match self.ended_record(key, Duration::ZERO)? {
            None => return Err(failed(format!("job {key} has not ended"))),
            Some(Err(_)) => {
                let mut result = failed_launch("stderr");
                result.cut =
                    read(&dir.join("exit"))?.is_some_and(|exit| exit.trim() == supervise::LOST);
                // A stopped, timed out or lease-lost job still has the turns
                // it ran: its supervisor kept them in the record. One whose
                // supervisor died before writing the record has them in its
                // session log.
                if let Some(record) = builtin::read_record(&dir) {
                    result.tokens = tokens(&record).ok().flatten();
                    result.usage = usage(&record);
                } else if let Some(used) = builtin::usage_so_far(&dir) {
                    result.tokens = used.input.checked_add(used.output);
                    result.usage = logged_usage(&used, picked.as_ref());
                }
                result.usage = named(result.usage);
                return Ok(result);
            }
            Some(Ok(record)) => record,
        };
        let timed_out = read(&dir.join(TIMED_OUT))?;
        let record = record.as_ref();
        let kept = record.and_then(text).unwrap_or_default();
        let kept = match &timed_out {
            Some(note) => format!("{kept}\n{note}"),
            None => kept.to_string(),
        };
        // A format run that failed at the job's end says so in its last line.
        let kept = match super::format::read_note(&dir) {
            Some(note) => format!("{kept}\n{note}"),
            None => kept,
        };
        // Through a temp file renamed into place: a concurrent `result` or a
        // worker's `fetch` never sees `text` cut short.
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".text.{}.{n}.tmp", std::process::id()));
        fs::write(&temp, &kept).map_err(io_failed(&temp))?;
        let log = dir.join("text");
        fs::rename(&temp, &log).map_err(io_failed(&log))?;
        let output = match record_state(kind, record) {
            // Read here, on the host that ran the verify, as for a blocked
            // job: the `environment` park it leads to shows it. Its findings
            // are in its form, which yardd holds, so any verify that ended
            // well takes the reading.
            JobState::Succeeded if timed_out.is_none() && kind == JobKind::Verify => {
                Some(JobOutput::Reading {
                    reading: host_reading(&self.config.worktrees),
                })
            }
            _ => None,
        };
        Ok(JobResult {
            log: log.display().to_string(),
            tokens: record.and_then(|record| tokens(record).ok().flatten()),
            usage: named(record.map(usage).unwrap_or_default()),
            output: output.unwrap_or(JobOutput::None),
            // The harness's error or limit message is in `stderr` alone; the job's text never holds it.
            errors: dir
                .join("stderr")
                .is_file()
                .then(|| dir.join("stderr").display().to_string()),
            cut: record.is_some_and(builtin::cut_in),
        })
    }
}

#[cfg(test)]
mod machine_sccache;
mod sccache;
#[cfg(test)]
mod tests;
