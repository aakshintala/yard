//! The real job runner. Every job, a `delegate` model job or the local check,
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
//! [`supervise`]); its own errors go to `supervise.log`. For a model job,
//! `stdout` holds the `delegate run` output, whose first line is the job id;
//! once the job has ended this runner writes its final text, raw, to `text`,
//! which is the job's log. For a check, `stdout` holds the check's output and
//! is its log, and `worktree` the lane it ran in. A failed check that names
//! failing tests runs them again in `<key>-base` when the repo sets
//! `check_tests`: a detached worktree at the base branch's tip, removed once
//! that run ends. Its `stdout` is its log.
//!
//! A supervisor that died with no `exit` written leaves a job that may still
//! run. Before it is recorded as `lost`, and so before the ticket can start
//! another, this runner kills every process in the supervisor's session, whose
//! id is the pid in `lock`, and sees the session empty, cancels the `delegate` job if its id was recorded and sees it
//! stopped, and removes the check's temp dir.
//!
//! [`supervise`]: super::supervise

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::builtin;
use super::reading::host_reading;
use super::supervise::{self, LOCKED, STOPPED, TIMED_OUT};
use super::{
    Blocked, BlockedKind, CheckEnd, CheckFailure, Description, Diagnosis, JobHandle, JobKind,
    JobModel, JobOutput, JobResult, JobRunner, JobSpec, JobState, LaneToken, Pick, QuotaView,
    Quote, Usage,
};
use crate::config::{Harness, Via};
use crate::ports::PortError;
use crate::ports::git::live::LiveGit;
use crate::ports::github::{FailedTestPattern, failed_tests};
use crate::store::{Cause, Finding, TicketKind};
use crate::types::{FindingId, TicketId, Tier};

const STATUS: &str = "/status";
const TEXT: &str = "/result/text";
const INPUT_TOKENS: &str = "/result/usage/inputTokens";
const OUTPUT_TOKENS: &str = "/result/usage/outputTokens";
const CACHE_READ_TOKENS: &str = "/result/usage/cacheReadTokens";
const CACHE_WRITE_TOKENS: &str = "/result/usage/cacheWriteTokens";
const COST_USD: &str = "/result/costUsd";
const COST_ESTIMATED: &str = "/result/costEstimated";
const BACKEND: &str = "/result/backend";
const DURATION_MS: &str = "/result/durationMs";
/// The total a job still running has used so far: `delegate watch` prints
/// the record with this field on its timeout exit.
const PROGRESS_TOKENS: &str = "/progress/tokensSoFar";

/// `delegate watch` exits 0 when every job has ended and 1 when `--timeout`
/// ran out with a job still `RUNNING`. Any other code is an error.
const WATCH_TIMED_OUT: i32 = 1;
const RUNNING: &str = "RUNNING";

/// The environment names a check inherits. Everything else in this process's
/// environment, which may hold secrets, is left out.
const CHECK_ENV: [&str; 6] = ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];

/// The prelude of a check run whose rustc wrapper is sccache: start the shared
/// server with `TMPDIR` set to `$1`, then run the check's own shell from `$3`
/// on. A server already running makes the start fail, which is ignored.
const START_SCCACHE: &str =
    r#"TMPDIR="$1" "$2" --start-server >/dev/null 2>&1 || true; shift 2; exec "$@""#;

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
/// How long a stop waits for a `builtin` job's supervisor to stop its
/// harness and record the end, before its session is killed.
const CTL_STOP_WAIT: Duration = Duration::from_secs(15);
/// How long a lost job's session has to end after each signal.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// Every job record field this adapter reads, as JSON pointers into the record
/// `delegate watch` prints. The only other `delegate` output it reads: `run`
/// prints the job id on its first stdout line, `watch --timeout` exits 0 once
/// the job has ended and 1 on a timeout, and `status` prints `<id>: <STATE>`
/// first, which says whether a job that did not end is still running.
/// Of these, the cache counts and the cost are optional: a record without
/// them, or with one that is malformed, leaves that field unknown.
pub const RECORD_FIELDS: [&str; 11] = [
    STATUS,
    TEXT,
    INPUT_TOKENS,
    OUTPUT_TOKENS,
    CACHE_READ_TOKENS,
    CACHE_WRITE_TOKENS,
    COST_USD,
    COST_ESTIMATED,
    BACKEND,
    DURATION_MS,
    PROGRESS_TOKENS,
];

/// The fenced block a review job ends with:
/// `{"findings": [{"text": "...", "cause": "implementation"}, ...]}`.
pub const REVIEW_BLOCK: &str = "yard-review";
/// The fenced block a verify job ends with: `{"open": [<finding id>, ...]}`,
/// and optionally `"new": ["..."]`, `"surveyor": [<finding id>, ...]`,
/// `"preexisting": [<finding id>, ...]`, `"causes": {"<finding id>": "<cause>"}`
/// and `"elsewhere": ["..."]`.
pub const VERIFY_BLOCK: &str = "yard-verify";
/// The fenced block a question pass ends with: `{"questions": ["...", ...]}`.
pub const QUESTIONS_BLOCK: &str = "yard-questions";
/// The fenced block a diagnosis ends with: `{"verdict": "CAUSE CONFIRMED",
/// "file": "...", "line": 42, "test": "...", "command": null, "local": true,
/// "ci_job": null}` or `{"verdict": "CAUSE NOT FOUND", "ruled_out": ["..."]}`.
pub const DIAGNOSIS_BLOCK: &str = "yard-diagnosis";

/// The line a question pass gives before its block: which of the ticket's
/// opening parts are missing.
pub const DESCRIPTION_LINE: &str = "DESCRIPTION:";

/// The model a kind of job runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// A `delegate models` id, such as `fiber/codex/gpt-6-luna`.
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
    /// The entry's `harness` key: a ticket marked `not-harness:` with it
    /// skips the entry (move.md section 9).
    pub harness: Option<String>,
}

impl Model {
    /// The entry as `delegate --model` takes it: `<model>:<effort>`.
    fn name(&self) -> String {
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
    /// The `delegate` binary: a bare name is looked up on `path`.
    pub delegate: PathBuf,
    /// The `PATH` `delegate` and the check run with: this process's own when
    /// `None`.
    pub path: Option<OsString>,
    /// Where the runner keeps one dir per job.
    pub state: PathBuf,
    /// The installed brief templates, one `<kind>.md` per model job kind.
    pub briefs: PathBuf,
    /// The list of each model job kind at each ticket tier, in preference
    /// order. A kind with none for a tier cannot start.
    pub models: HashMap<(JobKind, Tier), Vec<Model>>,
    /// The repo's check command, run with `/bin/sh -c` in the worktree.
    pub check: String,
    /// The repo's command that runs the tests named in its arguments. A
    /// failed check's failing tests run again with it on the base branch,
    /// and with none set a failed check gets no base run.
    pub check_tests: Option<String>,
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
    /// The repo's `failed_test_pattern`: a regex whose first group names a
    /// failed test in the check's log. `None`: the libtest line.
    pub failed_test_pattern: Option<String>,
    /// How long a model job may run before it is cancelled and fails: `None`
    /// for no limit. A worker sets none: each order brings its own.
    pub job_timeout: Option<Duration>,
    /// The host's lease file, which each supervisor holds its job to
    /// (`yard supervise --lease`): a worker's `<state>/lease`. `None` in
    /// `yardd`, whose own jobs hold no lease.
    pub lease: Option<PathBuf>,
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
}

/// What a job on `yardd`'s own host is given to reach it as its token
/// says: the network API at `url`, and no `YARD_CONFIG`, which would send
/// its `yard` to the socket, where `yardd`'s own user is admin.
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
            builtin: harness.via == Via::Builtin,
            model: model.to_string(),
            effort: effort.map(String::from),
            idle_secs: self.idle_secs,
            tool_idle_secs: self.tool_idle_secs,
            session_log: self.session_log.clone(),
        })
    }
}

/// The harness a model job runs in, as its order carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessOrder {
    /// Its `[harness.<name>]`.
    pub name: String,
    pub program: String,
    /// `via = "builtin"`: `yard supervise` holds it, not `delegate`.
    pub builtin: bool,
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
    /// The key of an ended model job on this host whose `delegate` session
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
    /// A model job's harness. `None` in older orders, and for a model no
    /// configured harness serves: such a job runs through `delegate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessOrder>,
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
    pub failed_test_pattern: Option<String>,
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
        self
    }
}

/// The name of the order file in a job dir.
pub const ORDER: &str = "order.json";

/// An empty file in the job dir of a job launched with a lane token.
const TOKENED: &str = "tokened";

pub struct LiveJobRunner {
    config: LiveConfig,
    /// Adds and removes the base run's worktrees under the clone's lock.
    git: LiveGit,
    /// Base runs being started on their own thread, by base key. Git may wait
    /// on the clone lock, so a start can outlast the call that began it.
    setups: Mutex<HashMap<String, Receiver<Result<(), PortError>>>>,
    /// The lane token each launched check was given, by key, so its base run
    /// gets the same one. Held in memory only: never written to the job dir.
    tokens: Tokens,
    /// Whether the jobs it starts can run `yard job end`: set for `yardd`,
    /// whose jobs get a lane token. A `--direct` run has no service to take
    /// the call.
    through_tool: bool,
    /// `[hosts.<name>] send_mid_run`: false answers every `send` `ended`.
    send_mid_run: bool,
}

/// Lane tokens in memory, by job key.
pub type Tokens = Arc<Mutex<HashMap<String, LaneToken>>>;

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "job_runner",
        message,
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

/// What `delegate watch` printed for an ended job: the record, or the raw
/// output when it is not JSON.
struct Watched {
    record: Option<Value>,
    raw: String,
}

/// The environment a check gets from its `check_env` entries, after the
/// built-in names: an entry `NAME` passes on the worker's own `NAME`, when it
/// has one, and `NAME=value` sets it, so a host's entry, which comes later,
/// overrides the repo's. `path` stands for `PATH`.
fn check_env_values<'a>(
    entries: impl Iterator<Item = &'a str>,
    path: Option<&OsString>,
) -> Vec<(&'a str, std::ffi::OsString)> {
    let mut values: Vec<(&str, std::ffi::OsString)> = Vec::new();
    for entry in entries {
        let (name, value) = match entry.split_once('=') {
            Some((name, value)) => (name, Some(value.into())),
            None => match (entry, path) {
                ("PATH", Some(path)) => (entry, Some(path.into())),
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
            setups: Mutex::new(HashMap::new()),
            tokens: Tokens::default(),
            through_tool: false,
            send_mid_run: true,
        }
    }

    /// This runner with `[hosts.<name>] send_mid_run` as given: false
    /// answers every `send` `ended` (`docs/design/harness.md` section 2).
    pub fn with_send_mid_run(mut self, send_mid_run: bool) -> LiveJobRunner {
        self.send_mid_run = send_mid_run;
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

    fn lane_token(&self, key: &str) -> Option<LaneToken> {
        let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens.get(key).cloned()
    }

    /// The root of the job dirs.
    pub fn state(&self) -> &Path {
        &self.config.state
    }

    /// The `PATH` `delegate` and the check run with, when one is configured.
    pub fn path(&self) -> Option<&std::ffi::OsStr> {
        self.config.path.as_deref()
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

    /// A `delegate` command: `args`, no stdin, and the configured `PATH`.
    fn delegate(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.config.delegate);
        command.args(args).stdin(Stdio::null());
        if let Some(path) = &self.config.path {
            command.env("PATH", path);
        }
        command
    }

    /// The pick over the list of `spec`'s kind at its tier. `None` for a
    /// kind with no list.
    fn pick_entry(&self, spec: &JobSpec) -> Option<Pick> {
        self.pick_refusing(spec, &self.config.harness.refuse)
    }

    /// The pick as on a host that refuses the harnesses `refused`: an entry
    /// whose harness it refuses is passed over, with that reason.
    pub fn pick_refusing(&self, spec: &JobSpec, refused: &[String]) -> Option<Pick> {
        let list = self.config.models.get(&(spec.kind, spec.tier))?;
        Some(pick_refused(list, spec, |entry| {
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
        if let Some(lease) = &self.config.lease {
            command.arg("--lease").arg(lease);
        }
        command
    }

    /// The supervisor command for a model job: `delegate run` with the
    /// prompt in the job dir.
    fn model_command(
        &self,
        kind: JobKind,
        dir: &Path,
        order: &Order,
    ) -> Result<Command, PortError> {
        let model = order
            .model
            .as_deref()
            .ok_or_else(|| failed(format!("the order for a {kind} job names no model")))?;
        let prompt = dir.join("prompt.md");
        // A pinned job runs the `delegate` its version holds, through its
        // link, so a retool moves it too. An activation's is named by its
        // path: its `PATH` starts with the shim.
        let delegate = match (&order.tools, kind) {
            (Some(_), _) => dir.join(TOOLS_LINK).join("bin").join("delegate"),
            (None, JobKind::Activation) => self.control_delegate(),
            (None, _) => self.config.delegate.clone(),
        };
        let mut command = self.supervisor(dir);
        if let Some(limit) = order.job_timeout_ms {
            command.arg("--job-timeout-ms").arg(limit.to_string());
        }
        if is_builtin(order) {
            // The supervisor reads the order and the resumed job's session
            // from the job dirs itself.
            if let Some(from) = &order.resume {
                self.resumable_id(from, true)?;
            }
            command.arg("--builtin");
            if self.config.own_uid_sends {
                command.arg("--own-uid-sends");
            }
            if let (Some(sends), Some(key)) = (&self.config.send_dir, dir.file_name()) {
                command.arg("--send-socket").arg(sends.join(key));
            }
        } else {
            // What watches and cancels the job is never its pinned version
            // (`docs/design/worker.md`, section 9): the supervisor holds the
            // job with the host's own `delegate`, by a path no link moves.
            command.arg("--control").arg(self.control_delegate());
            match &order.resume {
                // `delegate resume` takes no `--cwd`: the session keeps its own,
                // and the supervisor runs where the job's worktree is.
                Some(from) => {
                    let id = self.resumable_id(from, false)?;
                    command
                        .arg("--cwd")
                        .arg(&order.worktree)
                        .arg("--")
                        .arg(&delegate)
                        .args(["resume", &id, "--model", model]);
                }
                None => {
                    command
                        .arg("--")
                        .arg(&delegate)
                        .args(["run", "--model", model, "--cwd"])
                        .arg(&order.worktree);
                }
            }
            command.arg("--prompt-file").arg(&prompt);
        }
        if let Some(path) = &self.config.path {
            command.env("PATH", path);
        }
        self.git_env(&mut command)?;
        for (name, value) in &order.env {
            command.env(name, value);
        }
        let skills = order.tools.as_ref().map_or(&[][..], |tools| &tools.skills);
        self.tools_env(&mut command, dir, skills);
        if kind == JobKind::Activation {
            delegate_shim(&mut command, dir, &delegate)?;
        }
        Ok(command)
    }

    /// The host's own `delegate`, as a path: a bare name is looked up on
    /// the runner's `PATH` here, since a pinned job's `PATH` starts with its
    /// version's `bin`, which holds another `delegate`.
    fn control_delegate(&self) -> PathBuf {
        let configured = &self.config.delegate;
        if configured.components().count() > 1 {
            return configured.clone();
        }
        let path = self
            .config
            .path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        std::env::split_paths(&path)
            .map(|dir| dir.join(configured))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| configured.clone())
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
        let base = self
            .config
            .path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let paths = std::iter::once(link.join("bin")).chain(std::env::split_paths(&base));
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
    ) -> Result<Command, PortError> {
        let mut order = self.check_order();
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
        command.env_clear();
        let names = CHECK_ENV
            .into_iter()
            .chain(check.check_env.iter().map(String::as_str));
        let mut env = HashMap::new();
        for (name, value) in check_env_values(names, self.config.path.as_ref()) {
            command.env(name, &value);
            env.insert(name, value);
        }
        command.env("TMPDIR", &tmp);
        self.git_env(&mut command)?;
        command.args(["--", "/bin/sh"]);
        // A cargo that finds no sccache server starts one, and the server
        // keeps that cargo's `TMPDIR`. The run's own `TMPDIR` is removed when
        // it ends, which would break every later build on the machine, so the
        // shared server is started first under the parent of every run's
        // `TMPDIR`. One already running refuses, and the run's cargo uses it.
        // The server is shared: it is never stopped here. Tests must not use
        // the real wrapper: a test's `check_tmp` is inside a temp dir it
        // deletes, so a test that starts the server here breaks every later
        // build on the machine. Each test that runs a check puts
        // `no_rustc_wrapper` at the root of its temp dir.
        if let Some(wrapper) = sccache_wrapper(cwd, &|name| env.get(name).cloned()) {
            command
                .args(["-c", START_SCCACHE, "sh"])
                .arg(&self.config.check_tmp)
                .arg(wrapper)
                .arg("/bin/sh");
        }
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
    /// is recorded as `lost`.
    fn supervised(&self, key: &str, timeout: Duration) -> Result<Option<String>, PortError> {
        let dir = self.dir(key);
        let exit = dir.join("exit");
        let until = Instant::now() + timeout;
        loop {
            if let Some(ended) = read(&exit)? {
                return Ok(Some(ended));
            }
            let lock = dir.join("lock");
            let lock = read(&lock)?.ok_or_else(|| failed(format!("no job under key {key}")))?;
            if lock.trim() == STOPPED {
                // A stop took the lock and its `exit` may not be written yet.
                self.end(key, &lock, "stopped", "the job was stopped")?;
                return Ok(Some("stopped".to_string()));
            }
            if !alive(&lock) {
                // It may have written `exit` just before it ended.
                if let Some(ended) = read(&exit)? {
                    return Ok(Some(ended));
                }
                self.record_lost(key, &lock)?;
                return Ok(Some("lost".to_string()));
            }
            let now = Instant::now();
            if now >= until {
                return Ok(None);
            }
            thread::sleep(POLL.min(until - now));
        }
    }

    /// Stop what a dead supervisor started, then record the job `lost`. Any
    /// step that fails is an error and nothing is recorded, so the job is not
    /// yet ended and no other can start in its place.
    fn record_lost(&self, key: &str, lock: &str) -> Result<(), PortError> {
        let note = "the job's supervisor ended with no exit recorded";
        self.end(key, lock, "lost", note)
    }

    /// Stop the supervisor's session and what it started: kill the session
    /// and see it empty, then remove a check's temp dir, or cancel a model
    /// job's `delegate` job and see it stopped. Then, unless the supervisor
    /// wrote `exit`, record `ended` with `note`. Any step that fails is an
    /// error and nothing is recorded.
    ///
    /// A `lock` a stop took (see [`supervise`]) names no supervisor and
    /// nothing was started: only `exit` is written, as `stopped`.
    fn end(&self, key: &str, lock: &str, ended: &str, note: &str) -> Result<(), PortError> {
        let dir = self.dir(key);
        let exit = dir.join("exit");
        if lock.trim() == STOPPED {
            if read(&exit)?.is_some() {
                return Ok(());
            }
            return supervise::write_atomic(&exit, STOPPED).map_err(io_failed(&exit));
        }
        let builtin = self.builtin(key)?;
        if builtin && read(&exit)?.is_none() && builtin::stop(&dir) {
            // Asked to stop, the supervisor stops its harness and records
            // the end; its session is killed after, if it has not.
            let until = Instant::now() + CTL_STOP_WAIT;
            while read(&exit)?.is_none() && Instant::now() < until {
                thread::sleep(POLL / 4);
            }
        }
        if read(&exit)?.is_none() {
            stop_session(lock)?;
        }
        if self.kind(key)? == JobKind::Check {
            let tmp = self.config.check_tmp.join(key);
            supervise::remove_tree(&tmp).map_err(io_failed(&tmp))?;
        } else if builtin {
            // The harness ran in the supervisor's session: nothing else to stop.
        } else if let Some(id) = self.delegate_id(key)? {
            self.cancel(&id)?;
        }
        // The supervisor may have written `exit` just before it was stopped.
        if read(&exit)?.is_some() {
            return Ok(());
        }
        let _ = supervise::append(&dir.join("stdout"), &format!("\nyard: {note}\n"));
        supervise::write_atomic(&exit, ended).map_err(io_failed(&exit))
    }

    /// The ids `delegate list --tag <tag>` prints, only the running ones
    /// with `running`.
    fn tagged(&self, tag: &str, running: bool) -> Result<Vec<String>, PortError> {
        let mut args = vec!["list", "--tag", tag];
        if running {
            args.push("--running");
        }
        let out = self
            .delegate(&args)
            .output()
            .map_err(io_failed(&self.config.delegate))?;
        if !out.status.success() {
            return Err(failed(format!(
                "delegate list --tag {tag}: {}",
                stderr_of(&out)
            )));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let ids = text.lines().map(str::trim).filter(|id| !id.is_empty());
        Ok(ids.map(str::to_string).collect())
    }

    /// Input plus output tokens of the ended `delegate` job `id`, from its
    /// record's `result.usage`: `Ok(None)` when `delegate watch` ran and its
    /// record gives none (or no record, or a count that is not a whole
    /// number, which a retry would not mend), `Err` when it could not run or
    /// exited nonzero, so the caller tries again and no job is counted as
    /// using nothing for want of a read. Never its cost, which reads as
    /// cumulative on a resumed job (switchyard#2337).
    fn delegated_tokens(&self, id: &str) -> Result<Option<u64>, PortError> {
        let out = self.watch_once(id, "1")?;
        if out.status.code() != Some(0) {
            return Err(watch_error(id, &out));
        }
        Ok(watched(&out.stdout)
            .record
            .and_then(|record| tokens(&record).ok().flatten()))
    }

    /// Cancel the `delegate` job `id` and confirm from its record that it no
    /// longer runs.
    fn cancel(&self, id: &str) -> Result<(), PortError> {
        // Its exit code is not trusted: the state read after it decides.
        let _ = self
            .delegate(&["cancel", id])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(io_failed(&self.config.delegate))?;
        match self.job_state(id)?.as_str() {
            RUNNING => Err(failed(format!("delegate job {id} still runs after cancel"))),
            _ => Ok(()),
        }
    }

    /// The `delegate` job id of a model job whose `delegate run` succeeded.
    fn delegate_id(&self, key: &str) -> Result<Option<String>, PortError> {
        let stdout = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
        let id = stdout.lines().next().unwrap_or("").trim();
        Ok((!id.is_empty()).then(|| id.to_string()))
    }

    /// The id a job resuming the ended model job `key` continues, when its
    /// session can be resumed: for a `builtin` resume the harness's session
    /// id that job's stream showed, else the id its `delegate run` printed.
    fn resumable_id(&self, key: &str, builtin: bool) -> Result<String, PortError> {
        check_key(key)?;
        let id = match (self.kind(key)?, builtin) {
            (JobKind::Check, _) => None,
            (_, true) => builtin::session(&self.dir(key)),
            (_, false) => self.delegate_id(key)?,
        };
        let what = if builtin { "harness" } else { "delegate" };
        id.ok_or_else(|| failed(format!("job {key} has no {what} session to resume")))
    }

    /// Whether the job `key` runs on a `builtin` harness, as its order says.
    fn builtin(&self, key: &str) -> Result<bool, PortError> {
        let order = read(&self.dir(key).join(ORDER))?;
        let order: Option<Order> = order.and_then(|text| serde_json::from_str(&text).ok());
        Ok(order.as_ref().is_some_and(is_builtin))
    }

    /// The ids of the findings the job `key` was sent.
    fn sent(&self, key: &str) -> Result<Vec<FindingId>, PortError> {
        let path = self.dir(key).join("findings");
        let text = fs::read_to_string(&path).map_err(io_failed(&path))?;
        let ids: Vec<i64> = serde_json::from_str(&text)
            .map_err(|error| failed(format!("{}: {error}", path.display())))?;
        Ok(ids.into_iter().map(FindingId).collect())
    }

    /// The model job's `delegate` id once `delegate run` has ended well,
    /// `Err(state)` when the job is already decided without one.
    fn model_id(
        &self,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<Result<String, JobState>>, PortError> {
        let Some(ended) = self.supervised(key, timeout)? else {
            return Ok(None);
        };
        if ended.trim() != "0" {
            return Ok(Some(Err(JobState::Failed)));
        }
        Ok(Some(self.delegate_id(key)?.ok_or(JobState::Failed)))
    }

    /// The model job's result once it has ended, waiting at most `timeout`:
    /// `None` while it runs, `Err(state)` when it is decided without one. A
    /// `builtin` job's is the record its supervisor kept; a `delegate` one's
    /// is what `delegate watch` printed.
    fn ended_record(
        &self,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<Result<Watched, JobState>>, PortError> {
        if self.builtin(key)? {
            let Some(ended) = self.supervised(key, timeout)? else {
                return Ok(None);
            };
            if ended.trim() != "0" {
                return Ok(Some(Err(JobState::Failed)));
            }
            let record = builtin::read_record(&self.dir(key));
            let raw = String::new();
            return Ok(Some(Ok(Watched { record, raw })));
        }
        let begun = Instant::now();
        Ok(match self.model_id(key, timeout)? {
            None => None,
            Some(Err(state)) => Some(Err(state)),
            Some(Ok(id)) => self
                .watch(&id, timeout.saturating_sub(begun.elapsed()))?
                .map(Ok),
        })
    }

    /// Wait up to `timeout` for a `delegate` job and return what `watch`
    /// printed, or `None` while it still runs.
    ///
    /// `delegate watch` exits 0 when the job has ended and 1 on a timeout. A
    /// timeout is not taken as "running" on the exit code alone: the job's own
    /// state is read from `delegate status`, and a job that has ended is
    /// watched once more, which returns at once. Never loops.
    fn watch(&self, id: &str, timeout: Duration) -> Result<Option<Watched>, PortError> {
        let seconds = timeout.as_millis().div_ceil(1000).max(1).to_string();
        let out = self.watch_once(id, &seconds)?;
        match out.status.code() {
            Some(0) => Ok(Some(watched(&out.stdout))),
            Some(WATCH_TIMED_OUT) => {
                let state = self.job_state(id)?;
                if state == RUNNING {
                    return Ok(None);
                }
                let again = self.watch_once(id, "1")?;
                match again.status.code() {
                    Some(0) => Ok(Some(watched(&again.stdout))),
                    code => Err(failed(format!(
                        "delegate watch {id}: exit {code:?} though the job is {state}"
                    ))),
                }
            }
            _ => Err(watch_error(id, &out)),
        }
    }

    fn watch_once(&self, id: &str, seconds: &str) -> Result<Output, PortError> {
        self.delegate(&["watch", id, "--timeout", seconds])
            // Under Claude Code `delegate watch` ignores `--timeout`, which
            // would hold the claim unrenewed until the job ends.
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .output()
            .map_err(io_failed(&self.config.delegate))
    }

    /// The state `delegate status` prints for the job: `RUNNING`, `DONE`, ...
    fn job_state(&self, id: &str) -> Result<String, PortError> {
        let out = self
            .delegate(&["status", id])
            .output()
            .map_err(io_failed(&self.config.delegate))?;
        if !out.status.success() {
            return Err(failed(format!("delegate status {id}: {}", stderr_of(&out))));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let prefix = format!("{id}: ");
        let line = text.lines().find_map(|line| line.strip_prefix(&prefix));
        let state = line.and_then(|line| line.split_whitespace().next());
        state
            .map(str::to_string)
            .ok_or_else(|| failed(format!("delegate status {id}: no state in {text:?}")))
    }

    /// The findings a verify job was sent; nothing is needed for other kinds.
    fn sent_for(&self, kind: JobKind, key: &str) -> Result<Vec<FindingId>, PortError> {
        match kind {
            JobKind::Verify => self.sent(key),
            _ => Ok(Vec::new()),
        }
    }

    /// The lane worktree a check ran in, as its inputs recorded it.
    fn lane(&self, key: &str) -> Result<PathBuf, PortError> {
        let path = self.dir(key).join("worktree");
        let lane =
            read(&path)?.ok_or_else(|| failed(format!("{}: no worktree", path.display())))?;
        Ok(PathBuf::from(lane))
    }

    /// The tests a check's log names as failed. Empty when it has no log.
    fn check_failed(&self, key: &str) -> Result<Vec<String>, PortError> {
        let log = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
        match &self.config.failed_test_pattern {
            Some(pattern) => Ok(FailedTestPattern::new(pattern)
                .map_err(failed)?
                .failed_tests(&log)),
            None => Ok(failed_tests(&log)),
        }
    }

    /// The inputs of a check's base run, written once.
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
        let mut setups = self.setups.lock().unwrap_or_else(PoisonError::into_inner);
        let setup = match setups.remove(base) {
            Some(setup) => setup,
            None => self.spawn_base(key, base, names),
        };
        drop(setups);
        match setup.recv_timeout(timeout) {
            Ok(started) => started.map(|()| true),
            Err(RecvTimeoutError::Timeout) => {
                let mut setups = self.setups.lock().unwrap_or_else(PoisonError::into_inner);
                setups.insert(base.to_string(), setup);
                Ok(false)
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(failed(format!("the start of {base} ended with no result")))
            }
        }
    }

    fn spawn_base(
        &self,
        key: &str,
        base: &str,
        names: &[String],
    ) -> Receiver<Result<(), PortError>> {
        let (sent, received) = mpsc::channel();
        let runner = LiveJobRunner::new(self.config.clone()).with_tokens(self.tokens.clone());
        let (key, base, names) = (key.to_string(), base.to_string(), names.to_vec());
        thread::spawn(move || {
            let _ = sent.send(runner.start_base(&key, &base, &names));
        });
        received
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
        // a failure the base also has. Refuse it, so the start fails loudly.
        if self.dir(key).join(TOKENED).exists() && self.lane_token(key).is_none() {
            return Err(failed(format!(
                "check {key} ran with a lane token this runner lost in a restart: its base run cannot run as the lane"
            )));
        }
        let lane = self.lane(key)?;
        self.write_base_inputs(base)?;
        let dir = self.dir(base);
        let checkout = dir.join("checkout");
        // Always through the clone's lock, which tests for the checkout: a
        // checkout that exists may be one another start is still writing.
        self.git_for(key)
            .add_base_worktree(&lane, &checkout, &self.config.base_branch)?;
        // Read after the checkout: a stop that claimed the run before this read
        // has locked it, and one that claims it later removes the checkout.
        if read(&dir.join("lock"))?.is_some_and(|lock| lock.trim() == STOPPED) {
            return self.drop_base(key, base);
        }
        if !dir.join("lock").exists() {
            let script = format!("{tests} \"$@\"");
            let mut shell = vec!["-c".to_string(), script, "sh".to_string()];
            shell.extend(names.iter().cloned());
            let mut command = self.base_command(base, &dir, &checkout, &shell)?;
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
        if let Some(model) = &order.model {
            order.harness = self.config.harness.serving(model);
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
        };
        if spec.kind == JobKind::Check {
            order.check = Some(self.check_order());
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
            // Every `delegate` job it starts carries its tag, and none runs
            // on a `fiber/*` route, whose hub would not pass on the
            // environment the shim sets (roles.md section 3, "An activation
            // delegates").
            order.env = vec![
                ("YARD_ACTIVATION".to_string(), job.id.to_string()),
                ("YARD_TOKEN".to_string(), job.token.clone()),
                ("DELEGATE_TAG".to_string(), super::activation_tag(job.id)),
                ("DELEGATE_NO_FIBER".to_string(), "1".to_string()),
            ];
            return Ok(order);
        }
        order.model = Some(self.model(spec, refused)?);
        order.job_timeout_ms = self
            .config
            .job_timeout
            .map(|limit| u64::try_from(limit.as_millis()).unwrap_or(u64::MAX));
        let name = match (&spec.conflict, &spec.merge_review) {
            (Some(_), _) => MERGE_BRIEF.to_string(),
            (None, Some(_)) => MERGE_REVIEW_BRIEF.to_string(),
            (None, None) => format!("{}.md", spec.kind),
        };
        let template = self.config.briefs.join(name);
        let template = fs::read_to_string(&template).map_err(io_failed(&template))?;
        let mut spec = spec.clone();
        if spec.kind == JobKind::Questions && spec.ticket_kind == TicketKind::Task {
            let path = self.config.briefs.join(TASK_QUESTIONS_BRIEF);
            let section = fs::read_to_string(&path).map_err(io_failed(&path))?;
            spec.brief = format!("{}\n\n{}", spec.brief, section.trim_end());
        }
        if let Some(failure) = &spec.repair {
            let path = self.config.briefs.join(REPAIR_BRIEF);
            let section = fs::read_to_string(&path).map_err(io_failed(&path))?;
            let output = check_output(&self.config.state, &failure.log);
            let section = repair_section(&section, failure, &output);
            spec.brief = format!("{}\n\n{}", spec.brief, section);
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
                self.resumable_id(from, is_builtin(order))?;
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
                let mut command =
                    self.check_command_for(key, &dir, &order.worktree, &shell, check)?;
                self.tools_env(&mut command, &dir, &[]);
                command
            }
            (JobKind::Check, None) => {
                return Err(failed(format!("the order for check {key} has no check")));
            }
            _ => self.model_command(kind, &dir, order)?,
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
        let mut command = if kind == JobKind::Activation {
            let mut command = command;
            if order.env.iter().any(|(name, _)| name == "YARD_TOKEN") {
                self.reach_as_lane(&mut command)?;
            }
            command
        } else {
            self.with_lane_token(command, token.as_ref())?
        };
        // A model job names itself to `yard job end` by its key.
        if !matches!(kind, JobKind::Activation | JobKind::Check) {
            command.env("YARD_JOB", key);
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
            self.drop_base(key, &base)?;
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
        self.drop_base(key, &base)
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

    /// Wait for a check. A check that fails and names failing tests runs them
    /// again on the base when the repo sets `check_tests` and the branch holds
    /// the base's head (a branch behind it gets no base run: it is stale, and
    /// the conductor merges the base in first), unless it ended
    /// some other way than a failed run (see [`CheckEnd`]): its result says
    /// which fail there too. A check that
    /// names no test, a build error for one, or that has no `check_tests`
    /// fails at once with no base run. Such a check also stops any base run
    /// left from before, so none keeps running or holds a checkout.
    fn wait_check(&self, key: &str, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let begun = Instant::now();
        let Some(ended) = self.supervised(key, timeout)? else {
            return Ok(None);
        };
        if check_state(&ended) == JobState::Succeeded {
            return Ok(Some(JobState::Succeeded));
        }
        let failed = self.check_failed(key)?;
        let no_base = self.config.check_tests.is_none();
        if failed.is_empty() || no_base || CheckEnd::of(&ended) != CheckEnd::Failed {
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

/// Whether the order names a `builtin` harness.
fn is_builtin(order: &Order) -> bool {
    order
        .harness
        .as_ref()
        .is_some_and(|harness| harness.builtin)
}

/// The key of a failed check's base run.
fn base_key(key: &str) -> String {
    format!("{key}{BASE_SUFFIX}")
}

fn watched(stdout: &[u8]) -> Watched {
    Watched {
        record: serde_json::from_slice(stdout).ok(),
        raw: String::from_utf8_lossy(stdout).into_owned(),
    }
}

/// The dir in an activation's job dir that holds its `delegate` shim.
const SHIM_DIR: &str = "delegated";

/// Put a `delegate` shim first on an activation's `PATH`: it runs `real`
/// with every argument, its exit code passed through, without `YARD_TOKEN`
/// and with `YARD_DELEGATED=1`, so a job the activation delegates writes
/// nothing to the store (roles.md section 3, "An activation delegates";
/// D-196-4, 2).
///
/// The limit: the shim stops a forgotten prefix, not a hostile activation.
/// An activation that runs the real `delegate` by its full path skips the
/// shim, and the job it starts gets `YARD_TOKEN` and no `YARD_DELEGATED`,
/// so it can write as the role. That is accepted under roles.md's "This
/// stops a mistaken write, not a hostile job" (P-1416).
fn delegate_shim(command: &mut Command, dir: &Path, real: &Path) -> Result<(), PortError> {
    // A bare name would be looked up on the `PATH` the shim heads, and find
    // the shim again.
    if !real.is_absolute() {
        return Err(failed(format!(
            "an activation needs `delegate` by its path for its shim, and {} is not found on PATH",
            real.display()
        )));
    }
    let shim_dir = dir.join(SHIM_DIR);
    fs::create_dir_all(&shim_dir).map_err(io_failed(&shim_dir))?;
    let quoted = real.to_string_lossy().replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\n\
         # yard: a job an activation delegates writes nothing to the store.\n\
         unset YARD_TOKEN\n\
         YARD_DELEGATED=1\n\
         export YARD_DELEGATED\n\
         exec '{quoted}' \"$@\"\n"
    );
    let shim = shim_dir.join("delegate");
    supervise::write_atomic(&shim, &script).map_err(io_failed(&shim))?;
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).map_err(io_failed(&shim))?;
    let path = command
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value.map(OsString::from))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let paths = std::iter::once(shim_dir).chain(std::env::split_paths(&path));
    let path = std::env::join_paths(paths).map_err(|error| failed(error.to_string()))?;
    command.env("PATH", path);
    Ok(())
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).trim().to_string()
}

fn watch_error(id: &str, out: &Output) -> PortError {
    failed(format!("delegate watch {id}: {}", stderr_of(out)))
}

/// Whether the process a `lock` file names, `<pid> <start time>`, still runs:
/// a pid that is gone, or that something else has since taken, does not.
/// A pid with no process at all is known gone without running `ps`.
pub(crate) fn alive(lock: &str) -> bool {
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

/// Kill the process group `pid` leads, then reap its leader when it is ours.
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

/// The prompt for a model job: the kind's template with its placeholders
/// filled. The brief goes in last, so text in it is never taken for a
/// placeholder.
/// The section a repair job's brief gets after the ticket, in the briefs dir.
pub const REPAIR_BRIEF: &str = "check-repair.md";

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
fn repair_section(template: &str, failure: &CheckFailure, output: &str) -> String {
    let tests = match failure.tests.is_empty() {
        true => "- (none named: the check failed before any test, such as a compile, format or lint error)\n".to_string(),
        false => failure.tests.iter().map(|test| format!("- `{test}`\n")).collect(),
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

/// The JSON in the fenced block tagged `tag`, when the text holds exactly one
/// such block and nothing follows it but blank lines and at most one
/// `STATUS: <WORD>` line, which `delegate` tells every model to end with. An
/// example block before a different conclusion, two blocks, or anything else
/// after the block, is no output.
fn block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let text = text.trim_end();
    let text = match text.rsplit_once('\n') {
        Some((before, last)) if status_line(last) => before.trim_end(),
        _ => text,
    };
    let open = format!("```{tag}\n");
    if text.matches(&open).count() != 1 {
        return None;
    }
    let start = text.find(&open)? + open.len();
    let body = text[start..].strip_suffix("```")?;
    (!body.contains("```")).then_some(body)
}

/// The `DESCRIPTION:` line a question pass gives on the line before its
/// `yard-questions` block, or why it gives none that reads: the line is
/// absent, or holds a token other than `ok`, `problem`, `after` or
/// `problem,after`.
fn description_line(text: &str) -> Result<Description, String> {
    let open = format!("```{QUESTIONS_BLOCK}\n");
    let before = text.find(&open).map_or("", |at| &text[..at]);
    // Just before: a blank line between the two leaves the line empty.
    let line = before
        .strip_suffix('\n')
        .and_then(|before| before.rsplit('\n').next())
        .unwrap_or("");
    let Some(token) = line.trim().strip_prefix(DESCRIPTION_LINE) else {
        return Err(format!(
            "no `{DESCRIPTION_LINE}` line before the `{QUESTIONS_BLOCK}` block: read as ok"
        ));
    };
    Description::parse(token.trim()).ok_or_else(|| {
        format!(
            "the `{DESCRIPTION_LINE}` line holds {:?}, not ok, problem, after or \
             problem,after: read as ok",
            token.trim()
        )
    })
}

/// Whether `line` is a `STATUS: <WORD>` line: one word of capitals and
/// underscores, such as `DONE` or `DONE_WITH_CONCERNS`.
fn status_line(line: &str) -> bool {
    let word = line.strip_prefix("STATUS: ").unwrap_or("");
    !word.is_empty() && word.chars().all(|c| c.is_ascii_uppercase() || c == '_')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewBlock {
    findings: Vec<ReviewItem>,
}

/// One finding of a review: a bare string, a missing cause or a cause a
/// review may not give fails the parse.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewItem {
    text: String,
    cause: Cause,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyBlock {
    open: Vec<i64>,
    #[serde(default)]
    new: Vec<String>,
    #[serde(default)]
    surveyor: Vec<i64>,
    #[serde(default)]
    preexisting: Vec<i64>,
    #[serde(default)]
    causes: std::collections::BTreeMap<i64, Cause>,
    #[serde(default)]
    elsewhere: Vec<String>,
    #[serde(default)]
    quotes: std::collections::BTreeMap<i64, Quote>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestionsBlock {
    questions: Vec<String>,
}

/// A diagnosis's block, before the checks of review-rounds.md section 2a.
#[derive(Deserialize)]
#[serde(tag = "verdict", deny_unknown_fields)]
enum DiagnosisBlock {
    #[serde(rename = "CAUSE CONFIRMED")]
    Confirmed {
        file: Option<String>,
        line: Option<u64>,
        #[serde(default)]
        test: Option<String>,
        #[serde(default)]
        command: Option<String>,
        /// Absent or null fails the block: the verdict does not assert a
        /// location the diagnosis did not establish.
        #[serde(default)]
        local: Option<bool>,
        #[serde(default)]
        ci_job: Option<String>,
    },
    #[serde(rename = "CAUSE NOT FOUND")]
    NotFound {
        #[serde(default)]
        ruled_out: Vec<String>,
    },
}

impl DiagnosisBlock {
    /// The verdict, or why the block cannot stand: a confirmed cause with
    /// no file, no line, no reproduction or no `local`, or a cause not found that rules
    /// nothing out. A blank string counts as none.
    fn verdict(self) -> Result<Diagnosis, String> {
        let given = |field: Option<String>| field.filter(|text| !text.trim().is_empty());
        match self {
            DiagnosisBlock::Confirmed {
                file,
                line,
                test,
                command,
                local,
                ci_job,
            } => {
                let (test, command) = (given(test), given(command));
                let Some(file) = given(file) else {
                    return Err("a confirmed cause names no `file`".to_string());
                };
                let Some(line) = line else {
                    return Err("a confirmed cause names no `line`".to_string());
                };
                let Some(local) = local else {
                    return Err(
                        "a confirmed cause does not say whether it fails where the local check \
                         runs: `local` is absent or null"
                            .to_string(),
                    );
                };
                if test.is_none() && command.is_none() {
                    return Err(
                        "a confirmed cause gives no reproduction: `test` and `command` are both null"
                            .to_string(),
                    );
                }
                Ok(Diagnosis::Confirmed {
                    file,
                    line,
                    test,
                    command,
                    local,
                    ci_job: given(ci_job),
                })
            }
            DiagnosisBlock::NotFound { ruled_out } => {
                let ruled_out: Vec<String> = ruled_out
                    .into_iter()
                    .filter(|entry| !entry.trim().is_empty())
                    .collect();
                match ruled_out.is_empty() {
                    true => {
                        Err("a cause not found rules nothing out: `ruled_out` is empty".to_string())
                    }
                    false => Ok(Diagnosis::NotFound { ruled_out }),
                }
            }
        }
    }
}

/// Why a job's text gave no output.
#[derive(Debug, PartialEq, Eq)]
enum Unparsed {
    /// No block, or a block that does not parse: what was wrong.
    NoBlock(String),
    /// A block that parses but cannot be used: a finding the job was not
    /// sent, or one named twice.
    Invalid,
}

/// The output a kind of job ends with, or `None` when its text does not hold
/// one that parses. A verify job may only name findings it was `sent`.
fn parse_output(kind: JobKind, text: &str, sent: &[FindingId]) -> Option<JobOutput> {
    parse(kind, text, sent).ok()
}

/// The JSON of the block tagged `tag` in `text`, decoded, or why not.
fn decode<T: serde::de::DeserializeOwned>(text: &str, tag: &str) -> Result<T, Unparsed> {
    let body = block(text, tag).ok_or_else(|| {
        Unparsed::NoBlock(format!(
            "the last message does not end with one `{tag}` block"
        ))
    })?;
    serde_json::from_str(body)
        .map_err(|error| Unparsed::NoBlock(format!("the `{tag}` block does not parse: {error}")))
}

/// Whether `ids` names no finding twice.
fn distinct(ids: &[FindingId]) -> bool {
    let set: std::collections::HashSet<_> = ids.iter().collect();
    set.len() == ids.len()
}

/// [`parse_output`], saying why there is no output.
fn parse(kind: JobKind, text: &str, sent: &[FindingId]) -> Result<JobOutput, Unparsed> {
    match kind {
        JobKind::Review | JobKind::Behaviour => {
            let parsed: ReviewBlock = decode(text, REVIEW_BLOCK)?;
            let findings: Vec<(String, Cause)> = parsed
                .findings
                .into_iter()
                .map(|item| (item.text, item.cause))
                .collect();
            let given = findings
                .iter()
                .find(|(_, cause)| !Cause::REVIEW.contains(cause));
            match given {
                None => Ok(JobOutput::Review { findings }),
                Some((_, cause)) => Err(Unparsed::NoBlock(format!(
                    "the `{REVIEW_BLOCK}` block gives a cause a review may not give: {cause}"
                ))),
            }
        }
        JobKind::Verify => {
            let parsed: VerifyBlock = decode(text, VERIFY_BLOCK)?;
            let open: Vec<FindingId> = parsed.open.into_iter().map(FindingId).collect();
            let surveyor: Vec<FindingId> = parsed.surveyor.into_iter().map(FindingId).collect();
            let preexisting: Vec<FindingId> =
                parsed.preexisting.into_iter().map(FindingId).collect();
            let causes: Vec<(FindingId, Cause)> = parsed
                .causes
                .into_iter()
                .map(|(id, cause)| (FindingId(id), cause))
                .collect();
            if let Some((_, cause)) = causes
                .iter()
                .find(|(_, cause)| !Cause::VERIFY.contains(cause))
            {
                return Err(Unparsed::NoBlock(format!(
                    "the `{VERIFY_BLOCK}` block gives a cause a verify may not give: {cause}"
                )));
            }
            let quotes: Vec<(FindingId, Quote)> = parsed
                .quotes
                .into_iter()
                .map(|(id, quote)| (FindingId(id), quote))
                .collect();
            let known = open
                .iter()
                .chain(&preexisting)
                .chain(causes.iter().map(|(id, _)| id))
                .chain(quotes.iter().map(|(id, _)| id))
                .all(|id| sent.contains(id));
            let once = distinct(&open) && distinct(&surveyor) && distinct(&preexisting);
            // A finding held for surveyor stays open until surveyor settles it.
            let held = surveyor.iter().all(|id| open.contains(id));
            // A pre-existing finding closes here, so it cannot stay open too,
            // and its cause is `older`, so it takes no other.
            let apart = !preexisting
                .iter()
                .any(|id| open.contains(id) || causes.iter().any(|(named, _)| named == id));
            match known && once && held && apart {
                true => Ok(JobOutput::Verify {
                    reading: None,
                    open,
                    new: parsed.new,
                    surveyor,
                    preexisting,
                    causes,
                    elsewhere: parsed.elsewhere,
                    quotes,
                }),
                false => Err(Unparsed::Invalid),
            }
        }
        JobKind::Diagnose => {
            let parsed: DiagnosisBlock = decode(text, DIAGNOSIS_BLOCK)?;
            parsed.verdict().map(JobOutput::Diagnosis).map_err(|error| {
                Unparsed::NoBlock(format!(
                    "the `{DIAGNOSIS_BLOCK}` block does not stand: {error}"
                ))
            })
        }
        JobKind::Questions => {
            let parsed: QuestionsBlock = decode(text, QUESTIONS_BLOCK)?;
            let (description, warning) = match description_line(text) {
                Ok(description) => (description, None),
                Err(warning) => (Description::Ok, Some(warning)),
            };
            Ok(JobOutput::Questions {
                questions: parsed.questions,
                description,
                warning,
            })
        }
        _ => Ok(JobOutput::None),
    }
}

/// Whether a job of `kind` answers with a block.
fn answers_with_block(kind: JobKind) -> bool {
    matches!(
        kind,
        JobKind::Review
            | JobKind::Behaviour
            | JobKind::Verify
            | JobKind::Questions
            | JobKind::Diagnose
    )
}

/// Why a job of `kind` that ended with `record` failed only in delivering
/// its block: it says `DONE` (not `DONE_WITH_CONCERNS`, which parks at once)
/// and its token count is well formed, but its final text is missing, holds no block, or holds one
/// that does not parse. `None` for anything else.
fn no_block(kind: JobKind, record: Option<&Value>, sent: &[FindingId]) -> Option<String> {
    let record = record?;
    let done_clean = record.pointer(STATUS).and_then(Value::as_str) == Some("DONE");
    if !answers_with_block(kind) || !done_clean || tokens(record).is_err() {
        return None;
    }
    match text(record) {
        None => Some("the job has no last message".to_string()),
        Some(text) => match parse(kind, text, sent) {
            Err(Unparsed::NoBlock(error)) => Some(error),
            _ => None,
        },
    }
}

/// A build or fix that ends `STATUS: BLOCKED main_red: <what>` as its last
/// line: what fails on main and stops its check repair
/// (`docs/design/order.md`, section 4).
fn main_red(text: &str) -> Option<JobOutput> {
    let last = text.lines().rev().find(|line| !line.trim().is_empty())?;
    let what = last.trim().strip_prefix("STATUS: BLOCKED main_red:")?;
    Some(JobOutput::MainRed {
        what: what.trim().to_string(),
    })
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
        // Only a `builtin` job's record has these.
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
        // Claude Code reports a resumed session's cost so far; every other
        // harness `delegate` runs reports the run's own (P-467, read from
        // the job records of resumed sessions).
        cost_per_session: record
            .pointer(BACKEND)
            .and_then(Value::as_str)
            .map(|backend| backend == "claude"),
        duration_ms: count(DURATION_MS),
    }
}

/// A job succeeded only when `delegate` printed a record that says `DONE` or
/// `DONE_WITH_CONCERNS` (what a reviewer with findings ends on: the job did
/// its work, and the check and the reviews judge the result), its text is a string holding the output its kind must end with, and its
/// token count, if it has one, is well formed. Anything else failed: never a
/// guess. One exception: a questions job that ends `NEEDS_CONTEXT` with one
/// valid `yard-questions` block holding at least one question has done its
/// job, since asking is what it is for (t-100).
fn record_state(kind: JobKind, record: Option<&Value>, sent: &[FindingId]) -> JobState {
    let Some(record) = record else {
        return JobState::Failed;
    };
    let output = text(record).and_then(|text| parse_output(kind, text, sent));
    let asked = kind == JobKind::Questions
        && record.pointer(STATUS).and_then(Value::as_str) == Some("NEEDS_CONTEXT")
        && matches!(&output, Some(JobOutput::Questions { questions, .. }) if !questions.is_empty());
    match (done(record) || asked) && output.is_some() && tokens(record).is_ok() {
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
/// takes another entry); of those left, an entry whose provider is known to
/// have room is taken before one with no reading, each in list order.
pub fn pick_from(list: &[Model], spec: &JobSpec) -> Pick {
    let reviews = matches!(
        spec.kind,
        JobKind::Review | JobKind::Behaviour | JobKind::Verify
    );
    let quota = &spec.quota;
    // Quota's own reason an entry may not run: its provider is out, or this
    // job already hit its limit on it.
    let quota_bar = |entry: &Model| {
        quota.out.get(&entry.provider).cloned().or_else(|| {
            let name = entry.name();
            quota
                .tried
                .contains(&name)
                .then(|| QuotaView::tried_why(&name))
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
    let known = |i: &usize| quota.known.contains(&list[*i].provider);
    // The retry of a job that never reached a model stays on the entry that
    // job ran on, for any reason but its own rules: quota, read since, does
    // not move it (section 3).
    let same = quota.same.as_ref().and_then(|name| {
        let at = list.iter().position(|entry| entry.name() == *name)?;
        let rules = match builder {
            _ if marked_off(&list[at], spec) => false,
            _ if reviews && spec.authors.contains(&list[at].family) => false,
            Some(family) => *family == list[at].family,
            None => true,
        };
        rules.then_some(at)
    });
    let chosen = same.or_else(|| {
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
    for entry in list {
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
    fn ends_through_tool(&self) -> bool {
        self.through_tool
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.resumable_id(&job.0, false).is_ok() || self.resumable_id(&job.0, true).is_ok()
    }

    /// A new job under `key` that runs `delegate resume` on `from`'s session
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
        order.prompt = Some(prompt.to_string());
        order.resume = Some(from.0.clone());
        self.launch(key, &order)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        check_key(key)?;
        let found = self.dir(key).join("lock").exists();
        Ok(found.then(|| JobHandle(key.to_string())))
    }

    /// Stops it as a lost job is stopped (see the module docs). A model job
    /// whose `delegate run` has ended still has its `delegate` job cancelled.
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
            Some(Ok(watched)) => Some(watched),
        };
        let Some(watched) = ended else {
            return match self.time_left(key)? {
                Some(Duration::ZERO) => self.time_out(key).map(Some),
                _ => Ok(None),
            };
        };
        if self.dir(key).join(TIMED_OUT).exists() {
            return self.time_out(key).map(Some);
        }
        let sent = self.sent_for(kind, key)?;
        Ok(Some(record_state(kind, watched.record.as_ref(), &sent)))
    }

    /// A builtin job's supervisor is reached on its `ctl`; a job through
    /// `delegate` takes no message mid-run, and a host with `send_mid_run`
    /// false takes none.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if !self.send_mid_run || !self.builtin(key)? {
            return Ok(harness::Sent::Ended);
        }
        builtin::send(&self.dir(key), text).map_err(|e| failed(format!("send to {key}: {e}")))
    }

    /// Cancels each running job `delegate list --tag <tag> --running` names,
    /// then sums the usage of each `delegate list --tag <tag>` names. `own`
    /// are the jobs of the activation and of the ones before it in its
    /// session, whose `delegate run` or `delegate resume` carries a tag too;
    /// a `builtin` one ran no `delegate`.
    fn end_delegated(
        &self,
        tag: &str,
        own: &[JobHandle],
    ) -> Result<Option<crate::store::Delegated>, PortError> {
        let mut mine = Vec::new();
        for own in own {
            if !self.builtin(&own.0)?
                && let Some(id) = self.delegate_id(&own.0)?
            {
                mine.push(id);
            }
        }
        let theirs = |ids: Vec<String>| -> Vec<String> {
            ids.into_iter().filter(|id| !mine.contains(id)).collect()
        };
        for id in theirs(self.tagged(tag, true)?) {
            self.cancel(&id)?;
        }
        let mut ended = crate::store::Delegated::default();
        for id in theirs(self.tagged(tag, false)?) {
            ended.jobs += 1;
            match self.delegated_tokens(&id)? {
                Some(tokens) => ended.tokens += tokens,
                None => ended.unknown += 1,
            }
        }
        Ok(Some(ended))
    }

    /// A model job's total so far, from the record `delegate watch` prints
    /// on its timeout exit while the job runs, or the final one when it has
    /// ended. `None` for a check, a job with no `delegate` id yet and a
    /// record that gives none.
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if self.kind(key)? == JobKind::Check {
            return Ok(None);
        }
        if self.builtin(key)? {
            let dir = self.dir(key);
            return Ok(match builtin::read_record(&dir) {
                Some(record) => tokens(&record).ok().flatten(),
                None => builtin::tokens_so_far(&dir),
            });
        }
        let Some(id) = self.delegate_id(key)? else {
            return Ok(None);
        };
        let out = self.watch_once(&id, "1")?;
        let record = watched(&out.stdout).record;
        match (out.status.code(), record) {
            (Some(0), Some(record)) => Ok(tokens(&record).ok().flatten()),
            (Some(WATCH_TIMED_OUT), Some(record)) => {
                Ok(record.pointer(PROGRESS_TOKENS).and_then(Value::as_u64))
            }
            (Some(0 | WATCH_TIMED_OUT), None) => Ok(None),
            _ => Err(watch_error(&id, &out)),
        }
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
        };
        if kind == JobKind::Check {
            let failed = self.check_failed(key)?;
            // With no `check_tests` there is no base run, so none fails there.
            let on_base = match self.config.check_tests {
                Some(_) => self.check_failed(&base_key(key))?,
                None => Vec::new(),
            };
            let failed_on_base = failed
                .iter()
                .filter(|test| on_base.contains(test))
                .cloned()
                .collect();
            return Ok(JobResult {
                log: dir.join("stdout").display().to_string(),
                tokens: None,
                usage: Usage::default(),
                errors: None,
                output: JobOutput::Check {
                    failed,
                    failed_on_base,
                    exit: read(&dir.join("exit"))?
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                },
            });
        }
        let watched = match self.ended_record(key, Duration::ZERO)? {
            None => return Err(failed(format!("job {key} has not ended"))),
            Some(Err(_)) => {
                let mut result = failed_launch("stderr");
                // A stopped, timed out or lease-lost builtin job still has
                // the turns it ran: its supervisor kept them in the record.
                if self.builtin(key)?
                    && let Some(record) = builtin::read_record(&dir)
                {
                    result.tokens = tokens(&record).ok().flatten();
                    result.usage = usage(&record);
                }
                return Ok(result);
            }
            Some(Ok(watched)) => watched,
        };
        let timed_out = read(&dir.join(TIMED_OUT))?;
        let record = watched.record.as_ref();
        let kept = record.and_then(text).unwrap_or(&watched.raw);
        let kept = match &timed_out {
            Some(note) => format!("{kept}\n{note}"),
            None => kept.to_string(),
        };
        // Through a temp file renamed into place: a concurrent `result` or a
        // worker's `fetch` never sees `text` cut short.
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".text.{}.{n}.tmp", std::process::id()));
        fs::write(&temp, &kept).map_err(io_failed(&temp))?;
        let log = dir.join("text");
        fs::rename(&temp, &log).map_err(io_failed(&log))?;
        let sent = self.sent_for(kind, key)?;
        let output = match record_state(kind, record, &sent) {
            JobState::Succeeded if timed_out.is_none() => record
                .and_then(text)
                .and_then(|t| parse_output(kind, t, &sent))
                .map(|mut output| {
                    // Read here, on the host that ran the verify, as for a
                    // blocked job: the `environment` park it leads to shows it.
                    // A finding the verify leaves open may keep a cause an
                    // earlier verify gave it (the verify omits it from
                    // `causes`), so any open finding takes the reading.
                    if let JobOutput::Verify { open, reading, .. } = &mut output
                        && !open.is_empty()
                    {
                        *reading = Some(host_reading(&self.config.worktrees));
                    }
                    output
                }),
            JobState::Failed if timed_out.is_none() => record
                .and_then(text)
                .and_then(Blocked::parse)
                .map(|mut blocked| {
                    // Read here, on the host that ran the job: a worker's
                    // result is read by the worker, not by yardd.
                    if blocked.kind == BlockedKind::Environment {
                        blocked.reading = Some(host_reading(&self.config.worktrees));
                    }
                    JobOutput::Blocked(blocked)
                })
                .or_else(|| match kind {
                    JobKind::Build | JobKind::Fix => record.and_then(text).and_then(main_red),
                    _ => None,
                })
                .or_else(|| {
                    no_block(kind, record, &sent).map(|error| JobOutput::NoBlock { error })
                }),
            _ => None,
        };
        Ok(JobResult {
            log: log.display().to_string(),
            tokens: record.and_then(|record| tokens(record).ok().flatten()),
            usage: record.map(usage).unwrap_or_default(),
            output: output.unwrap_or(JobOutput::None),
            // A builtin harness's error or limit message is in `stderr`
            // alone; the job's text never holds it.
            errors: dir
                .join("stderr")
                .is_file()
                .then(|| dir.join("stderr").display().to_string()),
        })
    }
}

#[cfg(test)]
mod tests;
