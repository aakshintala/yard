//! The messages between `yardd` and a worker: one JSON object per line, each
//! with a `type`. See `docs/design/worker.md` section 2.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ports::job_runner::live::Order;
use crate::ports::job_runner::{JobKind, JobOutput, JobState, Usage};
use crate::types::TicketId;
use crate::update_helper::{Answer, UpdateOrder};

fn is_zero(value: &u64) -> bool {
    *value == 0
}

mod calls;
pub(crate) mod lifecycle;
mod relay;
pub use calls::{CacheCall, CallError, GitCall, JobGitCall, TestCall};
pub use relay::{RelayCommand, RelayRoute};

pub use crate::values::constants::VERSION;

/// The commit this binary was built from, its first 12 hex characters, or
/// `unknown` (`build.rs`).
pub const BUILD: &str = match option_env!("YARD_BUILD") {
    Some(build) => build,
    None => "unknown",
};

/// The same commit with all its digits; none when the build can't say.
pub(crate) const COMMIT: Option<&str> = option_env!("YARD_COMMIT");

/// What a `register` that names no build is shown as.
pub(crate) const UNKNOWN_BUILD: &str = "unknown";

/// A job dir under the worker's state root, as `register` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobEntry {
    pub key: String,
    pub state: JobDirState,
    /// The tools version the job's link names; none for an unpinned job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<String>,
}

/// The most bytes of job entries a `register` carries: well under yardd's
/// 16 MiB line limit, so the line fits however many job dirs the worker holds.
pub(crate) const REGISTER_JOBS_BUDGET: usize = 8 << 20;

/// `jobs` cut to [`REGISTER_JOBS_BUDGET`] bytes. Every pending, running or
/// lost entry stays; ended ones stay newest key first while they fit. An
/// ended dir left out is one yardd has long had a result for.
pub(crate) fn bounded_jobs(jobs: Vec<JobEntry>, budget: usize) -> Vec<JobEntry> {
    let size = |job: &JobEntry| serde_json::to_string(job).map_or(0, |text| text.len() + 1);
    let (mut kept, mut ended): (Vec<_>, Vec<_>) = jobs
        .into_iter()
        .partition(|job| job.state != JobDirState::Ended);
    let mut used: usize = kept.iter().map(size).sum();
    ended.sort_by(|a, b| b.key.cmp(&a.key));
    for job in ended {
        used += size(&job);
        if used > budget {
            break;
        }
        kept.push(job);
    }
    kept.sort_by(|a, b| a.key.cmp(&b.key));
    kept
}

/// A tools version a host holds: its name and the deploy number `n` it was
/// installed for (`docs/design/worker.md`, section 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsAt {
    pub(crate) version: String,
    pub(crate) n: u64,
}

/// The tools a job started with: its version, and the harnesses on its host
/// that offer no per-job skills dir, whose skills the job does not pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobTools {
    pub version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpinned: Vec<String>,
}

/// One file of a tools tree, as the runner reads it from the clone: its
/// path, its git mode (`100644`, `100755` or `120000` for a link) and its
/// bytes in base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TreeEntry {
    pub(crate) path: String,
    pub(crate) mode: String,
    pub(crate) data: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobDirState {
    Pending,
    Running,
    Ended,
    Lost,
}

/// The job files `yardd` copies, named as they are in its copy of the job
/// dir. `base/stdout` is the worker's `<key>-base/stdout`, the check's base
/// run. [`RERUN_LOG`] is listed only when it is the job's log. A name outside
/// this list is refused on both sides.
pub const FILES: [&str; 5] = ["text", "stdout", "stderr", "base/stdout", RERUN_LOG];

/// The worker's `<key>-rerun/stdout`: the log of a failed check whose failed
/// tests are its rerun's (t-1386).
pub(crate) const RERUN_LOG: &str = "rerun/stdout";

/// The reply to `cargo`: the user the runner runs as, and what
/// `cargo --version` did in each repo's clone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CargoReport {
    pub(crate) uid: u32,
    /// The name of `uid`, or the uid itself when the system has none.
    pub(crate) user: String,
    pub(crate) repos: Vec<CargoRun>,
}

/// The reply to `tool`. `signed_in` is `None` when the tool has no way to
/// ask, or its program is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolReport {
    pub found: bool,
    pub signed_in: Option<bool>,
    /// The tool has a way to ask, and the asking did not finish: unlike a
    /// tool with none, nothing says it is signed in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub login_unread: bool,
    /// The first line `--version` prints; `None` when it could not be read.
    #[serde(default)]
    pub version: Option<String>,
    /// Whether the account's Fiber home could start a role on each of the
    /// `models` asked about, or why not; `None` when none was, or from a
    /// runner that does not check it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Result<(), String>>,
    /// The day, `YYYY-MM-DD`, the Claude sign-in the machine's roles share
    /// was made; `None` from an account that signed in its own way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_made: Option<String>,
}

/// The reply to `tool_check`: how an attempt at a tool's activation check
/// stands in the account the runner serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TargetCheck {
    /// The runner's config names no check.
    Unset,
    /// A check of the tool runs: this attempt, or an earlier one.
    Running,
    /// The attempt is over. `failure` says why its report does not count;
    /// `report` is what the check printed, `None` when it left nothing
    /// readable.
    Ended {
        failure: Option<String>,
        report: Option<String>,
    },
}

/// `cargo --version` in one repo's clone: its exit status (`None` when it
/// did not start or did not finish, with `output` saying why) and its
/// output, stdout then stderr, trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CargoRun {
    pub(crate) repo: String,
    pub(crate) status: Option<i32>,
    pub(crate) output: String,
}

/// The reply to `events`: the lines read, each a JSON object, and whether
/// the file had none after them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EventLines {
    pub(crate) lines: Vec<serde_json::Value>,
    pub(crate) eof: bool,
    /// The file ends in bytes with no newline: an event cut off or still
    /// being written, which `lines` leaves out.
    #[serde(default)]
    pub(crate) partial: bool,
    /// The supervisor has recorded that the job ended.
    #[serde(default)]
    pub(crate) ended: bool,
}

/// A job file and its size when the job ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobFile {
    pub(crate) name: String,
    pub(crate) bytes: u64,
}

/// What a worker says of a job that has ended: `finished`, and the reply to
/// `result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub state: JobState,
    /// The supervisor's `exit` file: `0`, `exit <n>`, `signal`, `timeout`,
    /// `cleanup`, `stopped` or `lost`.
    pub exit: String,
    /// The name, one of [`FILES`], of the job's log: `stdout` for a check
    /// ([`RERUN_LOG`] when its failed tests are its rerun's), `text` for a model job, `stderr` for a failed launch.
    pub log: String,
    pub tokens: Option<u64>,
    /// Absent from a worker that predates it.
    #[serde(default)]
    pub usage: Usage,
    pub output: JobOutput,
    /// The job was cut short ([`crate::ports::job_runner::JobResult::cut`]).
    /// Absent from a worker that predates it.
    #[serde(default)]
    pub cut: bool,
    /// The [`FILES`] the job dir holds.
    pub files: Vec<JobFile>,
    /// Absent for jobs that did not opt in and older workers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<crate::ports::job_runner::live::outputs::Manifest>,
}

impl Ended {
    /// The end of a check whose result cannot be read.
    pub fn lost_check() -> Ended {
        Ended {
            state: JobState::Failed,
            exit: crate::ports::job_runner::supervise::LOST.to_string(),
            log: "stdout".to_string(),
            tokens: None,
            usage: Usage::default(),
            output: JobOutput::lost_check(),
            cut: false,
            files: Vec::new(),
            manifest: None,
        }
    }
}

/// The reply to `fetch`: up to `max` bytes from `offset`, base64, and
/// whether they reach the end of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fetched {
    pub(crate) data: String,
    pub(crate) eof: bool,
}

/// A worker's scope, as its `register` says it: the review worker's has
/// `review` (identities.md ticket 6). A lane host's worker sends none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    #[serde(default)]
    pub(crate) review: bool,
}

/// A form in transit to the job's supervisor. Debug output must not reveal it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HandoffForm(pub(crate) String);

impl std::fmt::Debug for HandoffForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[handoff withheld]")
    }
}

/// One lives per line read or written, briefly, so the size of `Launch`
/// costs nothing worth a box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// Memory-only form scrub using the named job supervisor's secret inventory.
    ScrubHandoff {
        id: u64,
        key: String,
        form: HandoffForm,
    },
    /// Check stored redacted evidence against a Claude transcript on the lane host.
    RecoverDenial {
        id: u64,
        session: String,
        stored: serde_json::Value,
        rules: serde_json::Value,
    },
    /// Trusted service installs a job-specific CLI relay on a configured role runner.
    OpenRoleRelay { id: u64, route: Box<RelayRoute> },
    /// Runner/worker: an existing CLI frame, attested by the account runner.
    RoleCommand { id: u64, command: Box<RelayCommand> },
    /// Route-scoped reconnect inventory of one role job. Never mixed with
    /// the lane runner's unscoped `jobs` inventory.
    RoleInventory { id: u64, key: String },
    /// Service/worker: the existing CLI response frame.
    RoleCommandReply { id: u64, response: String },
    /// Worker: the first line on every connection.
    Register {
        host: String,
        token: String,
        version: String,
        /// The commit the worker was built from ([`BUILD`]); absent from a
        /// worker before it, shown as [`UNKNOWN_BUILD`].
        #[serde(default, skip_serializing_if = "String::is_empty")]
        build: String,
        /// The worker's roots, which may differ from `yard.toml`'s.
        clones: PathBuf,
        worktrees: PathBuf,
        /// Whether the host keeps tools versions (`tools` in worker.toml),
        /// and the one its `current` names, if any.
        #[serde(default)]
        pinned: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<ToolsAt>,
        /// What the worker is for: `review` for the review worker, which
        /// runs review, behaviour and verify jobs and no lane's work.
        #[serde(default)]
        scope: Scope,
        /// The keys of the `yard slot-guard`s still running on the host, so
        /// a restarted yardd keeps their slots held (repos.md section 3).
        /// Absent from a worker before it: yardd cannot tell which run, so it
        /// keeps every hold of a guard it cannot check.
        #[serde(default)]
        guards: Option<Vec<String>>,
        /// The last answer of the host's update helper, or the worker's word
        /// that it never answered ([`crate::update_helper::UNANSWERED`]): how
        /// yardd learns the end of an install, which restarts the worker
        /// that asked for it. Absent on a host with no helper.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        update: Option<Answer>,
        /// Every job dir under the worker's jobs root. Last, so that a line
        /// too long for yardd to read before the token is proven still
        /// carries everything else in its first `MAX_REGISTER` bytes
        /// (`service::workers`).
        jobs: Vec<JobEntry>,
    },
    /// yardd: the worker is accepted.
    Registered {
        lease_secs: u64,
        stop: Vec<String>,
        /// When the worker's issued token ends, in Unix ms: set for a
        /// connection accepted on an issued token, absent for one accepted
        /// on the file (identities.md, the link takes the issued token).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_expires_at: Option<i64>,
    },
    /// worker: this host's own ceiling, after `registered` and again after
    /// the worker rereads its config (`SIGHUP`). `None` is no ceiling;
    /// `repos` are the `owner/name` clones present. `only_marked`: the host
    /// takes only tickets marked for it (identities.md section 3).
    Capacity {
        lanes: Option<u32>,
        builds: Option<u32>,
        /// The most model jobs at once (worker.md section 6a); absent from
        /// an older worker or one that sets none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jobs: Option<u32>,
        repos: Vec<String>,
        #[serde(default)]
        only_marked: bool,
        /// The harnesses the host runs no job on; empty from an older
        /// worker.
        #[serde(default)]
        refuse_harness: Vec<String>,
        /// The host's `check_env`, as `worker.toml` gives it: part of each
        /// check receipt's command (pipeline.md section 5).
        #[serde(default)]
        check_env: Vec<String>,
        /// The `RUST_TEST_THREADS` each model job on the host gets
        /// (worker.md section 6c), 0 for none; absent from an older worker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test_threads: Option<u32>,
        /// The host's OS, from the worker's build target: `mac` for macOS,
        /// `linux` (worker.md section 6, the placement by label). Absent
        /// from an older worker: its host is of no kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        os: Option<String>,
        /// The runner runs jobs as a user other than the worker's (the
        /// runner split of worker.md section 7). False from an older worker,
        /// read as one user: a stop while the host is down then waits for
        /// it to register (worker.md section 5).
        #[serde(default)]
        split: bool,
    },
    /// yardd: the worker is not accepted, and the connection closes.
    Refused {
        reason: String,
        /// For a lane host's worker of another build, when a deploy put
        /// yardd on its own: the order that brings the host to that build
        /// (worker.md section 9a). Only sent once the token is proven.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        update: Option<UpdateOrder>,
    },
    /// yardd: start the job `order` describes under `key`.
    Launch {
        id: u64,
        key: String,
        order: Box<Order>,
        /// The lane's token, which the job gets as `YARD_TOKEN` and the
        /// worker never writes to disk. Absent until yardd issues lane
        /// tokens (identities.md, ticket 3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// Trusted worker relay to one saved role route, never the lane runner.
    RoleCall {
        id: u64,
        route: Box<RelayRoute>,
        call: Box<Message>,
    },
    /// Trusted service: start on a provisioned target role runner, using an
    /// administrator-installed policy identified by its SHA-256 digest.
    RoleLaunch {
        id: u64,
        key: String,
        role: String,
        policy_digest: String,
        order: Box<Order>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// Worker: the reply to `launch`; the job runs.
    Started {
        id: u64,
        key: String,
        handle: String,
        /// The tools the job runs with; none when it is unpinned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<JobTools>,
        /// From the review worker: the nonce and the head of the order the
        /// job dir keeps, which `yardd` checks against its job row before it
        /// writes the job's receipt (identities.md, the amendment of
        /// 2026-12-06). Absent from a lane host's worker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// yardd: the job started under `key`, if there is one.
    Find { id: u64, key: String },
    /// yardd: the tools the job under `key` runs with, as its link names
    /// them. The reply carries a [`JobTools`], or null for an unpinned job
    /// or none. What `yardd` asks for a job it finds but never recorded the
    /// version of, since it stopped between the start and the record.
    ToolsOf { id: u64, key: String },
    /// yardd: the result of the job under `key`; null while it runs.
    Result { id: u64, key: String },
    /// yardd: the token total the job under `key` has reported so far.
    /// The reply is a number, or null when it has reported none.
    Tokens { id: u64, key: String },
    /// yardd, to a role's own runner: what the model job under `key`
    /// left on record, a [`SessionFacts`], which a resume is judged by.
    /// `ended` says whether yardd takes the job as ended. yardd reads none
    /// of it itself: the job's directory is in the role's home.
    Session { id: u64, key: String, ended: bool },
    /// yardd: does Fiber's hub that the job under `key` connected to answer
    /// within `within_ms`? The reply is `true` or `false`
    /// (`docs/design/parks.md`, section 1).
    HubAnswers {
        id: u64,
        key: String,
        within_ms: u64,
    },
    /// yardd: stop the Fiber session `session` that the job under `key`
    /// started, on the hub it connected to, within `within_ms`. The reply is
    /// a `SessionStop` (`docs/design/parks.md`, section 1).
    StopSession {
        id: u64,
        key: String,
        session: String,
        within_ms: u64,
    },
    /// yardd: give the running session of the job under `key` the message
    /// `text` (`docs/design/harness.md` section 2). The worker writes it to
    /// the job's supervisor itself, on its `ctl` socket, and never through
    /// the runner: the supervisor takes a message only from a user other
    /// than the jobs'. The reply is `"sent"`, `"held"` or `"ended"`, once
    /// the supervisor answers; a job with no supervisor listening has
    /// ended.
    Send { id: u64, key: String, text: String },
    /// yardd: up to `max` bytes of the job file `file`, one of [`FILES`],
    /// from `offset`. The reply carries a [`Fetched`].
    Fetch {
        id: u64,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        offset: u64,
        max: u64,
    },
    /// yardd: stop the job under `key`, or tombstone the key.
    Cancel { id: u64, key: String, kind: JobKind },
    /// yardd: one `Git` port call for `ticket`, under its lock, with
    /// `base_branch` as the repo's main.
    Git {
        id: u64,
        ticket: TicketId,
        base_branch: String,
        /// Number of ticket.reopened events when yardd sent this call.
        #[serde(default, skip_serializing_if = "is_zero")]
        reopens: u64,
        #[serde(flatten)]
        call: GitCall,
        /// The lane's token, which the git command gets as `YARD_TOKEN`;
        /// never the worker's own. Absent as for `launch`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// Edit-job git: only the worker pushes, from its bare repository.
    JobGit {
        id: u64,
        job: i64,
        base_branch: String,
        #[serde(flatten)]
        call: JobGitCall,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// yardd: have the host's update helper carry out `order` (worker.md
    /// section 9a). The reply is the helper's last [`Answer`]; an install
    /// restarts the worker, so it seldom comes, and the same order asked
    /// again gives it. The worker answers this itself, not the runner.
    Update { id: u64, order: UpdateOrder },
    /// yardd: one call on the test half of the split check under `key`.
    Test {
        id: u64,
        key: String,
        #[serde(flatten)]
        call: TestCall,
    },
    /// yardd: one call on the host's repo caches.
    Cache {
        id: u64,
        #[serde(flatten)]
        call: CacheCall,
    },
    /// Worker: the reply to any call but `launch` that went well. `find`
    /// gets a handle or null, `result` an [`Ended`] or null while the job
    /// runs, `tokens` a number or null, `fetch` a [`Fetched`], `cancel` null.
    Reply {
        id: u64,
        #[serde(default)]
        ok: serde_json::Value,
    },
    /// Worker: the reply to a call that failed.
    Error { id: u64, error: CallError },
    /// Worker: a job ended. Sent once; not acknowledged.
    Finished {
        key: String,
        #[serde(flatten)]
        ended: Ended,
    },
    /// Worker: still here, with `running` jobs, and what the host read of
    /// its disks and memory (`docs/design/repos.md`, section 5).
    Heartbeat {
        seq: u64,
        running: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gauges: Option<crate::gauges::Gauges>,
        /// The keys of the slot guards the runner finds running, as
        /// `register.guards`; `None` when it could not tell, which drops no
        /// hold (repos.md, The command).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guards: Option<Vec<String>>,
    },
    HeartbeatAck {
        seq: u64,
        /// As `registered`'s: when the token the connection was accepted on
        /// ends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_expires_at: Option<i64>,
    },
    /// Worker to its runner: every job dir under the state root and how it
    /// stands, what `register.jobs` lists. The reply carries a
    /// `[JobEntry]`.
    Jobs { id: u64 },
    /// Worker to its runner: the `owner/name` of each clone under the
    /// runner's `clones` root, what `capacity.repos` lists. The reply
    /// carries a `[String]`. The worker cannot read the clones itself: they
    /// belong to the runner's user.
    Repos { id: u64 },
    /// `yard doctor` to the runner: run `cargo --version` in the clone of
    /// each of `repos` (`owner/name`), as the runner's user and with the
    /// environment a check gets, so a repo's `rust-toolchain.toml` picks
    /// the toolchain. The reply carries a [`CargoReport`] (D-1067-1).
    Cargo { id: u64, repos: Vec<String> },
    /// yardd's doctor, to a role's own runner: whether `harness`'s
    /// `program` is on the runner's `path` and signed in, as the runner's
    /// user. `models` are the role's models on Fiber, whose home is then
    /// checked as a start checks it. The reply carries a [`ToolReport`].
    Tool {
        id: u64,
        harness: String,
        program: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        models: Vec<String>,
    },
    /// yardd to a placed role's account runner: what became of the attempt
    /// `run` to check `version` of `harness`'s `program`, started now when it
    /// never was and no other check of the tool runs. The command is the
    /// runner's own config's. The reply carries a [`TargetCheck`].
    ToolCheck {
        id: u64,
        harness: String,
        program: String,
        version: String,
        run: String,
    },
    /// Doctor asks the runner which build is running, not which is on disk.
    Build { id: u64 },
    /// Runner to the worker: a job ended. The worker sends yardd a
    /// `finished` built from it. Sent once to each worker connected then.
    Ended {
        key: String,
        #[serde(flatten)]
        ended: Ended,
    },
    /// yardd: install the tools repo `repo` at `sha` as deploy `n`, and move
    /// `current` to it if `n` is the highest yet. No file under `bin/` may
    /// hold a `forbid` string. Answered with `tools_ok` or `tools_failed`.
    Tools {
        sha: String,
        n: u64,
        repo: String,
        #[serde(default)]
        forbid: Vec<String>,
    },
    /// Worker: deploy `n` is installed as `version`.
    ToolsOk { n: u64, version: String },
    /// Worker: deploy `n` of `sha` could not be installed.
    ToolsFailed { n: u64, sha: String, reason: String },
    /// Worker to its runner, where the runner is another user: the tree of
    /// `repo` at `sha`, read from the runner's clone. The reply carries a
    /// `[TreeEntry]`. A commit the clone lacks is fetched by the runner's
    /// git with `github_token`, a 1-hour GitHub token for `repo` that the
    /// worker got from `yardd` itself, as `YARD_GIT_TOKEN` in that one git
    /// process's environment (the helper every yard git command runs
    /// answers git with it): never the worker's own token, never written to
    /// disk or sent on, and never in the `tools` message of `yardd`.
    ToolsTree {
        id: u64,
        repo: String,
        sha: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        github_token: Option<crate::ports::job_runner::LaneToken>,
    },
    /// Clone `repo` under the runner's `clones` root; a clone already there
    /// with that origin is done. `yardd` sends it with no token. The worker
    /// gets a read-only one for `repo` and adds it for its runner, as for
    /// `tools_tree`. The reply's value is null.
    CloneRepo {
        id: u64,
        repo: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        github_token: Option<crate::ports::job_runner::LaneToken>,
    },
    /// Remove the runner's clone of `repo`, refused while the repo has a
    /// worktree there. None there is done. The reply's value is null.
    RemoveClone { id: u64, repo: String },
    /// Worker to its runner: end the job under `key` as failed, with `note`
    /// in its log. The worker sends it for a job whose tools version is gone
    /// and cannot be installed again, so the ticket parks `job_failed` with
    /// the version named, not a job that runs on a dangling link.
    Fail { id: u64, key: String, note: String },
    /// yardd: move the job under `key` to the tools version `to`, or to the
    /// host's `current` when none. The reply carries `{from, to}`.
    Retool {
        id: u64,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// Worker: events `from` on of the session log of the job under `job`,
    /// lines of its `events.jsonl` with their secrets already removed
    /// (`docs/design/harness.md`, section 3). `yardd` stores them only when
    /// `from` is the number it expects next, and answers `log.next` either
    /// way. A batch with no events asks for that number alone.
    #[serde(rename = "log.append")]
    LogAppend {
        job: String,
        from: u64,
        #[serde(default)]
        events: Vec<serde_json::Value>,
    },
    /// yardd: the number the next event of `job`'s log must have. The
    /// worker sends again from it. `closed` says the job's ticket is closed
    /// in `yardd`'s store, merged or not (a parked ticket is open): once the
    /// job has ended and its log is whole, the worker has its directories
    /// removed (D21).
    #[serde(rename = "log.next")]
    LogNext {
        job: String,
        next: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        closed: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        refused: bool,
    },
    /// Worker to runner: keep a final log refusal in the job directory.
    LogRefused { id: u64, key: String, mark: bool },
    /// Worker to its runner: remove the directories of the job under `key`
    /// (with a check's base run and rerun), once it and they have ended.
    /// Refused while any of them has not; the worker asks again later.
    Remove { id: u64, key: String },
    /// Worker to its runner: the whole lines of the job's `events.jsonl`
    /// from line `from` on, at most about `max` bytes of them and at least
    /// one. The reply carries an [`EventLines`].
    Events {
        id: u64,
        key: String,
        from: u64,
        max: u64,
    },
    /// yardd: re-exec yourself, with your own binary and argv, once every
    /// call in flight has written what it writes. Carries nothing the worker
    /// executes. Not answered: the connection drops and the new process
    /// registers. Jobs outlive it (section 5).
    Restart,
}

/// What a model job left on record, as [`Message::Session`] asks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionFacts {
    /// Whether its session can be resumed.
    pub(crate) can_resume: bool,
    /// The harness it ran on, where its order is on record.
    #[serde(default)]
    pub(crate) harness: Option<String>,
    /// When it ended, in milliseconds since the epoch.
    #[serde(default)]
    pub(crate) finished_at: Option<i64>,
    /// The compactions its session confirmed.
    #[serde(default)]
    pub(crate) compactions: Option<u32>,
    /// Whether its supervisor is gone with no end recorded.
    #[serde(default)]
    pub(crate) supervisor_gone: bool,
}

impl Message {
    /// The id of a call or of the reply to one; `None` for any other line.
    pub fn id(&self) -> Option<u64> {
        match self {
            Message::ScrubHandoff { id, .. }
            | Message::RecoverDenial { id, .. }
            | Message::RoleInventory { id, .. }
            | Message::RoleCall { id, .. }
            | Message::OpenRoleRelay { id, .. }
            | Message::RoleCommand { id, .. }
            | Message::RoleCommandReply { id, .. }
            | Message::RoleLaunch { id, .. }
            | Message::Launch { id, .. }
            | Message::Started { id, .. }
            | Message::Find { id, .. }
            | Message::Result { id, .. }
            | Message::ToolsOf { id, .. }
            | Message::Tokens { id, .. }
            | Message::Session { id, .. }
            | Message::HubAnswers { id, .. }
            | Message::StopSession { id, .. }
            | Message::Send { id, .. }
            | Message::Fetch { id, .. }
            | Message::Cancel { id, .. }
            | Message::Git { id, .. }
            | Message::Test { id, .. }
            | Message::Cache { id, .. }
            | Message::Reply { id, .. }
            | Message::Error { id, .. }
            | Message::Jobs { id }
            | Message::Repos { id }
            | Message::Cargo { id, .. }
            | Message::Tool { id, .. }
            | Message::ToolCheck { id, .. }
            | Message::Build { id }
            | Message::ToolsTree { id, .. }
            | Message::CloneRepo { id, .. }
            | Message::RemoveClone { id, .. }
            | Message::Fail { id, .. }
            | Message::Retool { id, .. }
            | Message::Events { id, .. }
            | Message::JobGit { id, .. }
            | Message::Update { id, .. }
            | Message::LogRefused { id, .. }
            | Message::Remove { id, .. } => Some(*id),
            _ => None,
        }
    }

    /// The same call or reply under the id `to`; any other line unchanged.
    pub(crate) fn with_id(mut self, to: u64) -> Message {
        match &mut self {
            Message::ScrubHandoff { id, .. }
            | Message::RecoverDenial { id, .. }
            | Message::RoleInventory { id, .. }
            | Message::RoleCall { id, .. }
            | Message::OpenRoleRelay { id, .. }
            | Message::RoleCommand { id, .. }
            | Message::RoleCommandReply { id, .. }
            | Message::RoleLaunch { id, .. }
            | Message::Launch { id, .. }
            | Message::Started { id, .. }
            | Message::Find { id, .. }
            | Message::Result { id, .. }
            | Message::ToolsOf { id, .. }
            | Message::Tokens { id, .. }
            | Message::Session { id, .. }
            | Message::HubAnswers { id, .. }
            | Message::StopSession { id, .. }
            | Message::Send { id, .. }
            | Message::Fetch { id, .. }
            | Message::Cancel { id, .. }
            | Message::Git { id, .. }
            | Message::Test { id, .. }
            | Message::Cache { id, .. }
            | Message::Reply { id, .. }
            | Message::Error { id, .. }
            | Message::Jobs { id }
            | Message::Repos { id }
            | Message::Cargo { id, .. }
            | Message::Tool { id, .. }
            | Message::ToolCheck { id, .. }
            | Message::Build { id }
            | Message::ToolsTree { id, .. }
            | Message::CloneRepo { id, .. }
            | Message::RemoveClone { id, .. }
            | Message::Fail { id, .. }
            | Message::Retool { id, .. }
            | Message::Events { id, .. }
            | Message::JobGit { id, .. }
            | Message::Update { id, .. }
            | Message::LogRefused { id, .. }
            | Message::Remove { id, .. } => *id = to,
            _ => {}
        }
        self
    }

    /// The message as one line, newline included.
    pub fn line(&self) -> String {
        let mut line = serde_json::to_string(self).unwrap_or_default();
        line.push('\n');
        line
    }
}

#[cfg(test)]
mod tests;
