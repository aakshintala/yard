//! Jobs: one fresh piece of work per step. The real runner starts each model
//! job's harness through `yard supervise` and the `harness` crate.

mod activation_tmp;
pub(crate) mod build_tree;
pub(crate) mod builtin;
pub(crate) mod compactions;
pub mod fake;
mod fiber_env;
pub(crate) mod format;
pub mod live;
pub(crate) mod peak_mem;
pub(crate) mod pin;
pub(crate) mod placed;
pub(crate) mod reading;
pub mod remote;
pub(crate) mod role;
pub(crate) mod scans;
pub(crate) mod slot_waits;
pub mod slots;
pub(crate) mod split;
pub mod supervise;
pub(crate) mod test_report;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use split::{ARCHIVE, CheckPhase, CheckSplit, SOURCE};

use super::PortError;
use crate::store::{Cause, Finding, TicketKind};
use crate::types::{FindingId, TicketId, Tier};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Diagnose,
    Build,
    /// The bare local check.
    Check,
    /// The Standards and Spec review.
    Review,
    /// The behaviour review.
    #[serde(rename = "review-behaviour")]
    Behaviour,
    /// The question pass at claim: every question no doc answers.
    Questions,
    Fix,
    /// The scoped verify that judges a fix or a refutation.
    Verify,
    /// The plan of a ticket's change, posted on the ticket before the
    /// build (`docs/design/pipeline.md`, section 1).
    Plan,
    /// The read of a plan against the ticket and the docs, as a verify
    /// reads a fix: on a family other than the plan's
    /// (`docs/design/models.md`, section 3).
    #[serde(rename = "plan-verify")]
    PlanVerify,
    /// A role's activation (`docs/design/roles.md`, section 3): one session
    /// on one subject, its prompt the brief `yardd` built. Not a row in
    /// `jobs`.
    Activation,
    /// A job an activation starts with `yard job run`
    /// (`docs/design/harness.md`, section 1): it reads and computes for
    /// the activation, its parent, and writes nothing to the store. A row
    /// in `jobs` with no run.
    Helper,
}

/// Collection limits resolved by yardd, in MiB as for the jobs config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OutputLimits {
    pub(crate) files: u64,
    pub(crate) mb: u64,
    pub(crate) total_mb: u64,
}

/// What an activation's job needs beyond its brief.
#[derive(Clone, PartialEq, Eq)]
pub struct ActivationJob {
    /// Resolved limits for an opted-in slot helper only.
    pub(crate) outputs: Option<OutputLimits>,
    /// The activation's id, set in the job's environment as
    /// `YARD_ACTIVATION`.
    pub(crate) id: i64,
    /// The `--model` argument, effort included: the role's model.
    pub(crate) model: String,
    /// How long the job may run before its supervisor cancels it.
    pub(crate) timeout_ms: u64,
    /// The role's token for this activation, set in the job's environment
    /// as `YARD_TOKEN`: valid while the activation runs (roles.md
    /// section 7). Empty for a helper job, which runs with no token.
    pub(crate) token: String,
    /// The role's `compact_window_tokens`, set in the job's environment as
    /// `CLAUDE_CODE_AUTO_COMPACT_WINDOW` (roles.md section 10).
    pub(crate) compact_window_tokens: u64,
    /// The role's `command_output_max_chars`, set in the job's environment
    /// as `BASH_MAX_OUTPUT_LENGTH` (roles.md section 1). None leaves
    /// Claude Code's own limit.
    pub(crate) command_output_max_chars: Option<u64>,
    /// The role's prompt cache lifetime on Claude Code, `5m` or `1h`: `5m`
    /// sets `FORCE_PROMPT_CACHING_5M` in the job's environment (roles.md
    /// section 1). `None` on another harness.
    pub(crate) prompt_cache: Option<String>,
    /// Claude Code tool names configured for this role, if any.
    pub(crate) role_tools: Option<Vec<String>>,
    /// prompt tool, and a prompt waits this long for the owner (harness.md,
    /// H12). `None`: no prompt tool.
    /// The Claude Code settings an activation is launched with, JSON: the
    /// owner's `[roles] auto_mode_rules` and the authority file, built at
    /// its launch (`config::auto_mode::settings`). `None` for a helper job,
    /// which never ratifies.
    pub(crate) auto_mode_settings: Option<String>,
    /// The owner's posts the session is given after the brief or the resume
    /// prompt, each a message of its own, framed (roles.md section 10,
    /// "The owner's words"). Empty for a helper job.
    /// A cache warm-up (roles.md section 1): one request on the fixed part,
    /// with no token, no job brief added, one turn and no session kept.
    pub(crate) warm_up: bool,
    pub(crate) owner_messages: Vec<String>,
}

// The token is a credential: it is never printed.
impl fmt::Debug for ActivationJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActivationJob")
            .field("id", &self.id)
            .field("model", &self.model)
            .field("timeout_ms", &self.timeout_ms)
            .field("token", &"<redacted>")
            .field("compact_window_tokens", &self.compact_window_tokens)
            .field("warm_up", &self.warm_up)
            .finish()
    }
}

impl fmt::Display for JobKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f)
    }
}

/// A command a check job runs in place of the repo's check, under the
/// check's environment, with no base run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckCommand {
    pub run: String,
    /// In place of the repo's `check_timeout_secs`; `None` keeps it.
    pub(crate) timeout: Option<std::time::Duration>,
}

impl CheckCommand {
    /// `run` under the check's own timeout.
    pub(crate) fn new(run: &str) -> CheckCommand {
        CheckCommand {
            run: run.to_string(),
            timeout: None,
        }
    }
}

/// What a brief says in place of [`check_log_line`] when the job cannot be
/// given the failed check's log.
pub const NO_CHECK_LOG: &str = "The full log is not available.";

/// What the prompt `yardd` sends another host says for a log it sends beside
/// it, until that host writes the log and names it. A worker too old to do
/// so leaves it, and it is true.
pub const UNSENT_CHECK_LOG: &str =
    "The full log of the failed check is not available on this host.";

/// The sentence of a brief that names the failed check's full log.
pub fn check_log_line(path: &str) -> String {
    format!("The full log is at `{path}`.")
}

/// What a job is started with. A job gets this and nothing else: never an
/// earlier job's context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSpec {
    pub ticket: TicketId,
    /// The ticket's kind. A `task` ticket's question brief gets one more
    /// section.
    pub ticket_kind: TicketKind,
    pub kind: JobKind,
    /// Whether this helper is an edit job with a runner-owned worktree.
    pub edit: bool,
    pub worktree: PathBuf,
    /// The ticket's text and, for a build, where the diagnosis report is.
    pub brief: String,
    /// The ticket revision `brief` begins with the text of. The conductor
    /// reads the revision again as it records the job's start, and builds the
    /// brief once more from the new text when an edit came between.
    pub revision: i64,
    /// The open findings a fix or verify job works on. Empty for other kinds.
    pub findings: Vec<Finding>,
    /// The model families recorded on the ticket's build and fix jobs, which
    /// wrote the change. A review or verify job may not run on any of them.
    pub authors: Vec<String>,
    /// `None` under `[models] review_family = "different"`: `authors` bar an
    /// entry. `Some` under `prefer_different`: they only rank it last
    /// (`docs/design/models.md`, section 3), and the families listed, a
    /// second review's first reviewers', rank just before them.
    pub family_preference: Option<Box<Vec<String>>>,
    /// The family recorded on the ticket's latest build job: a fix job
    /// prefers it. `None` before the build and for other kinds.
    pub builder: Option<String>,
    /// The ticket's effective review tier when the job starts. It picks the
    /// model of a review, behaviour or verify job.
    pub tier: Tier,
    /// For a build or fix job started again to repair the local check that
    /// failed on its commit: what failed. `None` for every other job.
    pub repair: Option<CheckFailure>,
    /// The failed check's log, on `yardd`'s host, that `brief` names by
    /// [`check_log_line`]: a job on another host is sent its contents.
    /// `repair.log` needs none.
    pub check_log: Option<String>,
    /// For a fix job sent a merge of main that conflicts: the main commit
    /// and the conflicted files. Its prompt is the merge brief, not the fix
    /// brief. `None` for every other job.
    pub conflict: Option<MergeConflict>,
    /// For the review of a merge of main's resolution (`merge.resolved`):
    /// the section naming the merge, what each side meant and the diff. Its
    /// prompt is the merge review brief, not the review brief. `None` for
    /// every other job.
    pub merge_review: Option<String>,
    /// For an activation: its id and model. `None` for every other job.
    pub activation: Option<ActivationJob>,
    /// The repo docs the job is named to read, as the brief's `{{docs}}`
    /// section (move.md section 9); empty when the repo's config names
    /// none. The conductor fills it as the job starts.
    pub docs: String,
    /// The harnesses the ticket's `not-harness:<name>` marks keep its jobs
    /// off (move.md section 9): the pick skips each list entry whose
    /// `harness` is one of them. Empty for an unmarked ticket.
    pub not_harness: Vec<String>,
    /// The lane token the job runs with, as `YARD_TOKEN` and nowhere else.
    /// Minted by yardd as the job starts, under the ticket's live claim;
    /// `None` until then.
    pub token: Option<LaneToken>,
    /// What the quota readings say as the job starts
    /// (`docs/design/models.md`, section 3). Empty when no reading is
    /// stored.
    pub quota: QuotaView,
    /// The step whose model list the job takes, when its pipeline node
    /// names one (`models = "fix"`); `None` takes the list of `kind`.
    pub models: Option<JobKind>,
    /// The commit the job is for, when the step names one: the head a
    /// review or verify judges. The review worker fetches it into a
    /// checkout of its own (identities.md ticket 6). `None` otherwise.
    pub head: Option<crate::types::CommitSha>,
    /// The build slot a check holds, numbered from 1 (repos.md section 3):
    /// it runs in that slot's checkout with `check_env` filled for it. Set
    /// by the gate as it takes the slot; `None` before, and for every job
    /// that takes none.
    pub slot: Option<u32>,
    /// For a check run at the merge step: the repo's `merge_check`, run in
    /// place of its check, with no base run; for a `command` node's run, its
    /// command. `None` for every other job, the local check included.
    pub command: Option<CheckCommand>,
    /// The host's build cap in effect as the job starts, which the gate
    /// fills for a job that takes a build slot: a check's runner divides the
    /// host's cores by it for `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS`
    /// (repos.md section 5). `None` before then, and where no gate runs.
    pub builds: Option<u32>,
    /// What an author's job of the lane's session carries
    /// (`docs/design/pipeline.md`, section 4). Empty for every other job.
    pub lane: LaneJob,
    /// The most input plus output tokens the job may use: its supervisor
    /// stops it once its turns reach this. `None`: no limit.
    pub token_limit: Option<u64>,
    /// For a check the gate splits across two slots (ci-throughput.md
    /// section 5): run the repo's `check_build` alone and keep its archive,
    /// for the gate to start `check_test` in a test slot once the build
    /// passes ([`JobRunner::start_test`]). Set by the gate; false for every
    /// other job, and where the repo does not split its check.
    pub build_only: bool,
    /// For a check, the tests the ticket's last failed check named, which
    /// it runs first, so a fix that did not work fails in seconds
    /// (ci-throughput.md section 5, "Order of tests"): the check's command
    /// gets them as `YARD_FAILED_FIRST`, one per line. Empty for every
    /// other job.
    pub failed_first: Vec<String>,
    /// For the check of a group (pipeline.md, "Groups"): a failure is
    /// compared with the base branch's head as last fetched even when the
    /// branch lacks it, and nothing is merged for it (D-1736-1). False for
    /// every other job.
    pub compare_base: bool,
}

/// What an author's job carries for the lane's session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneJob {
    /// The entry the lane's session runs on: a `continue` node's pick takes
    /// it ahead of the list's order while it may run.
    pub(crate) session_model: Option<String>,
    /// For a job that resumes the session: the key of the job it continues,
    /// and what is new on the ticket since the session's last prompt. Its
    /// prompt is then the node's ask, this, the node's own input and how to
    /// end, in place of the full brief.
    pub resume: Option<String>,
    pub news: Option<String>,
    /// What the session is given again when the harness compacts it: the
    /// ticket, every decision on it and the open findings.
    pub restore: Option<String>,
    /// Whether a job with a `restore` runs in a session that ends with it (a
    /// `fresh` node's), which is never recorded as the lane's.
    pub(crate) fresh: bool,
    /// The context size the harness compacts the session at.
    pub compact_window_tokens: Option<u64>,
    /// For a review or verify job: whether a push already carried its head
    /// to the branch. A head not yet pushed is only on its wip ref, and the
    /// review worker refuses it when the ref is missing or at another
    /// commit; a published head may be fetched by its sha.
    pub(crate) head_published: bool,
    /// For a fix job: whether it was sent a finding that an earlier fix was
    /// sent and a later verify left open (t-1816). Its brief then opens the
    /// findings with `fix-again.md`.
    pub fix_again: bool,
}

/// The quota readings as a pick reads them. A reading is keyed by its
/// provider, or by `<provider>#<quota_key>` for one limit inside it
/// ([`QuotaView::key`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaView {
    /// The providers a job refused on their limit, each with why:
    /// `<provider> depleted until <time>`. Every entry of the provider is
    /// out, whatever its `quota_key` and whatever the feed says since.
    pub(crate) held: std::collections::BTreeMap<String, String>,
    /// The readings that keep an entry out, each with why: the feed's
    /// `depleted`, or `left` under the provider's `min_left`.
    pub(crate) out: std::collections::BTreeMap<String, String>,
    /// The `critical` readings, each with why: they pass for a ticket in
    /// flight and not to launch one ([`QuotaView::launching`]).
    pub(crate) critical: std::collections::BTreeMap<String, String>,
    /// The readings known to have room (`healthy`, `warning` or
    /// `critical`): their entries are tried before those with no reading.
    pub(crate) known: std::collections::BTreeSet<String>,
    /// The pace of each reading that has one, in hundredths (110 is 1.1): a
    /// limit's percent left over the percent of its period still to run,
    /// and for a provider the lowest of its limits'. Read among a list's
    /// equal entries only (models.md, section 3).
    pub(crate) paces: std::collections::BTreeMap<String, i64>,
    /// The entries (`<model>[:<effort>]`) this logical job has already
    /// started on in the pass, each of which failed on a limit: a quota
    /// retry never takes one again, so the retries are bounded by the
    /// list's length whatever the readings say (section 3).
    pub(crate) tried: std::collections::BTreeSet<String>,
    /// The entry the failed job before this one ran on, when that job never
    /// reached a model and this is its one retry: the retry starts on the
    /// same entry, whatever the readings say now (section 3).
    pub(crate) same: Option<String>,
    /// The entries (`<model>[:<effort>]`) of this step stopped on the host
    /// the job runs on, each with why: repeated instant failures stopped
    /// dispatch there until a resume (models.md, amendment 2026-12-11). A
    /// pick passes them over, a retry's `same` too.
    pub(crate) stopped: std::collections::BTreeMap<String, String>,
    /// The entry a role pinned the step to with `yard unpark --model`: the
    /// job runs on it alone, waiting on quota while its provider is out
    /// (models.md, section 3; D-185-1).
    /// Boxed: `JobSpec` holds a `QuotaView`, and `run_job`'s frame sits near
    /// the stack lint.
    pub(crate) pin: Option<Box<crate::store::ModelPin>>,
    /// The entry whose build job quit with nothing changed: a build pick of
    /// the ticket passes it over unless the pin names it (models.md, section
    /// 3). It is no quota reason, so it opens no quota wait by itself.
    pub(crate) gave_up: Option<String>,
}

impl QuotaView {
    /// What joins a provider and its `quota_key` in a reading's key.
    pub(crate) const KEY_SEP: char = '#';

    /// The key of the reading an entry reads: its provider's, or its
    /// `quota_key`'s inside the provider when it has one.
    pub(crate) fn key(provider: &str, quota_key: Option<&str>) -> String {
        match quota_key {
            Some(quota_key) => format!("{provider}{}{quota_key}", Self::KEY_SEP),
            None => provider.to_string(),
        }
    }

    /// Why quota keeps the entry on `provider` (and `quota_key`) out, or
    /// `None` when it may run.
    pub(crate) fn bar(&self, provider: &str, quota_key: Option<&str>) -> Option<&String> {
        self.held
            .get(provider)
            .or_else(|| self.out.get(&Self::key(provider, quota_key)))
    }

    /// Whether the entry's reading is known to have room.
    pub(crate) fn is_known(&self, provider: &str, quota_key: Option<&str>) -> bool {
        self.known.contains(&Self::key(provider, quota_key))
    }

    /// The pace of the entry's reading, in hundredths, when it has one.
    pub(crate) fn pace(&self, provider: &str, quota_key: Option<&str>) -> Option<i64> {
        self.paces.get(&Self::key(provider, quota_key)).copied()
    }

    /// The view for launching a ticket, or for its first job: a `critical`
    /// reading keeps its entries out too (section 3: finish what is
    /// started before starting more).
    pub(crate) fn launching(mut self) -> QuotaView {
        for (key, why) in std::mem::take(&mut self.critical) {
            self.out.entry(key).or_insert(why);
        }
        self
    }

    /// Whether no reading keeps any entry out.
    pub(crate) fn is_clear(&self) -> bool {
        self.held.is_empty() && self.out.is_empty()
    }

    /// Whether `why`, the reason an entry was passed over, is a dispatch
    /// stop's.
    pub(crate) fn stops(&self, why: &str) -> bool {
        self.stopped.values().any(|stopped| stopped == why)
    }

    /// Why a quota retry passes over `entry`.
    pub(crate) fn tried_why(entry: &str) -> String {
        format!("{entry} hit its limit on this job")
    }

    /// Whether `why`, the reason an entry was passed over, is one quota
    /// gives: its provider is out, or this job already hit its limit on it.
    pub(crate) fn gives(&self, why: &str) -> bool {
        self.held
            .values()
            .chain(self.out.values())
            .any(|out| out == why)
            || self.tried.iter().any(|entry| Self::tried_why(entry) == why)
    }
}

/// A lane token, on its way to a job's environment. Its `Debug` never
/// shows the value, so a logged spec or order leaks nothing.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LaneToken(pub String);

impl fmt::Debug for LaneToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LaneToken(..)")
    }
}

/// A merge of main left in progress with conflicts, as the job sent to
/// repair it is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflict {
    pub main: crate::types::CommitSha,
    pub files: Vec<String>,
    /// The conflicted files the repo's `generated` matches, taken from
    /// main's copy and not in `files`: the job regenerates them once the
    /// rest is resolved (repos.md section 2). Empty for most merges.
    pub generated: Vec<Regenerate>,
}

/// Generated files a merge of main took from main's copy, and the command
/// that writes them again from the merged code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regenerate {
    /// The `generated` entry's glob, as written in the repo's settings.
    pub glob: String,
    /// The conflicted files it matched.
    pub paths: Vec<String>,
    /// The entry's `regenerate`, a shell command run in the worktree.
    pub command: String,
}

/// A failed local check, as a repair job is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFailure {
    /// The failed tests the check named; empty for a compile, format or lint
    /// error.
    pub tests: Vec<String>,
    /// For a check killed at `check_timeout_secs`, the tests still running
    /// at the kill; `None` for a check that ended on its own.
    pub running: Option<Vec<String>>,
    /// Where the check's full output is.
    pub log: String,
}

/// The entry a job runs on: the model at its effort, written
/// `<model>:<effort>`, its family, the provider it draws on and, when the
/// runner knows it at the pick, the `[harness.<name>]` that serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobModel {
    pub(crate) model: String,
    pub(crate) family: String,
    pub(crate) provider: String,
    pub(crate) harness: Option<String>,
}

impl JobModel {
    /// An entry with no provider of its own: `model:<model>`.
    pub fn of(model: &str, family: &str) -> JobModel {
        JobModel {
            model: model.to_string(),
            family: family.to_string(),
            provider: format!("model:{model}"),
            harness: None,
        }
    }
}

/// What a pick over a step's list found: the entry taken, `None` when no
/// entry may run, and each entry passed over before it with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub chosen: Option<JobModel>,
    pub(crate) skipped: Vec<(String, String)>,
    /// The usable equal entries whose paces the pick compared, each with
    /// its pace in hundredths, in list order. Empty when it compared none.
    pub(crate) paces: Vec<(String, i64)>,
    /// The `(model, provider)` of every entry of the list the pick walked,
    /// effort left out, so a later reader knows which list the job used.
    /// Empty from a runner that keeps no list.
    pub(crate) list: Vec<(String, String)>,
    /// The name of every entry of the whole list, past the one chosen too,
    /// that the ticket's `not-harness` marks pass over. A job an earlier
    /// pass left with its inputs written is kept only when its entry is not
    /// one of them.
    pub(crate) marked: Vec<String>,
    /// No entry was chosen, and every entry the host does not refuse the
    /// harness of is passed over by the ticket's `not-harness` marks (or the
    /// host refuses them all): the host can run no harness entry of the
    /// step (`host:<name>:harness`, parks.md section 1). Whether the host
    /// itself refused any is no part of it.
    pub(crate) harness_gap: bool,
}

/// The runner's own name for a job it started.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JobHandle(pub String);

/// How a job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobResult {
    /// Where the job's log or report is.
    /// For a check, the log that says its `failed` tests failed: its rerun's
    /// when they are the rerun's (`live::is_rerun_log`, t-1386).
    pub log: String,
    /// Input plus output tokens; `None` when the runner could not tell.
    pub tokens: Option<u64>,
    /// Every token count and the cost the job's record gives. Absent from a
    /// result sent by a worker that predates it.
    #[serde(default)]
    pub usage: Usage,
    pub output: JobOutput,
    /// Where the harness's own error output is, when the job has any: read
    /// only to tell a provider's limit message (`docs/design/models.md`,
    /// section 2), never shown as the job's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<String>,
    /// The job was cut short: its supervisor, or the host it ran on, went
    /// with no end recorded (`exit` is `lost`: a restart, a kill, a lost
    /// worker). A timeout, a stop or a harness that failed is not a cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// What a question pass's `DESCRIPTION:` line says of a ticket's two
/// opening parts, `## Problem` and `## After this`: both there, or which are
/// missing. Written as the line's own token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Description {
    #[default]
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "problem")]
    Problem,
    #[serde(rename = "after")]
    After,
    #[serde(rename = "problem,after")]
    Both,
}

impl Description {
    /// The line's token, `ok`, `problem`, `after` or `problem,after`, read
    /// with the whitespace around each comma-separated part trimmed, so
    /// `problem, after` is `problem,after`. `None` for anything else.
    pub(crate) fn parse(token: &str) -> Option<Description> {
        let parts: Vec<&str> = token.split(',').map(str::trim).collect();
        match parts.as_slice() {
            ["ok"] => Some(Description::Ok),
            ["problem"] => Some(Description::Problem),
            ["after"] => Some(Description::After),
            ["problem", "after"] => Some(Description::Both),
            _ => None,
        }
    }

    /// The parts the ticket is missing, as a note names them; empty for `ok`.
    pub(crate) fn missing(self) -> &'static [&'static str] {
        match self {
            Description::Ok => &[],
            Description::Problem => &["Problem"],
            Description::After => &["After this"],
            Description::Both => &["Problem", "After this"],
        }
    }
}

/// What came of stopping the session a lost job left behind
/// ([`JobRunner::stop_session`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionStop {
    /// Whether the session is known to run no more.
    pub stopped: bool,
    /// The session's tokens over its whole life, the job's own among them, as
    /// far as they could be read.
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default)]
    pub cache_write_tokens: Option<u64>,
}

/// What a job's record says it used. A field the record lacks is `None`:
/// unknown, never 0.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    /// Whether `cost_usd` is the runner's estimate rather than a billed figure.
    pub cost_estimated: Option<bool>,
    /// The harness's session id, the harness that ran the job, its version
    /// and the model id its stream gave. Set for a `builtin` harness only.
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub harness_version: Option<String>,
    #[serde(default)]
    pub model_reported: Option<String>,
    /// How many times a passing failure was retried; the counts above are
    /// summed over the attempts.
    #[serde(default)]
    pub retries: Option<u32>,
    /// How many messages the job's supervisor refused because they came
    /// from the job's own user (`docs/design/harness.md` section 2).
    #[serde(default)]
    pub sends_refused: Option<u32>,
    /// Whether `cost_usd` is the harness session's total rather than this
    /// run's own: a resumed job on Claude Code reports the session's cost
    /// so far (`docs/design/roles.md`, section 10; P-467). `None` when the
    /// record names no harness.
    #[serde(default)]
    pub cost_per_session: Option<bool>,
    /// The job's wall time as its record gives it.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// How many times the harness compacted the session in this run, and
    /// the context in tokens its newest turn read (`docs/design/roles.md`,
    /// section 10). Set for a `builtin` harness only.
    #[serde(default)]
    pub compactions: Option<u32>,
    #[serde(default)]
    pub last_context: Option<u64>,
    /// How many of an activation's owner messages, counted from the last,
    /// the session was not seen to take (`docs/design/harness.md`, section
    /// 1). `None` from a harness that takes one message.
    #[serde(default)]
    pub owner_unread: Option<u32>,
    /// Whether one shell command failed twice in the run with the same
    /// error text (`docs/design/roles.md`, section 10).
    #[serde(default)]
    pub repeated_error_at: Option<i64>,
    /// What a check's build measured as it ran (repos.md section 6).
    #[serde(default)]
    pub build: BuildMeasure,
    /// The build output a model job left in its lane's worktree when it
    /// ended, in MB (repos.md section 6, `worktree_build_gb`): measured for
    /// a repo whose `job_build_dir` is not `worktree`. `None` when not
    /// measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_build_mb: Option<u32>,
    /// How the job's harness or command ended when it did not end well:
    /// `timeout`, `exit <n>`, `signal`, `lost`, `cut` or `stopped`. `None`
    /// for a clean end, or from a runner that predates it. The store names a
    /// failed job's `jobs.reason` from it (`docs/design/pipeline.md`,
    /// "Why a job failed").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// What a build measured as it ran (repos.md section 6); a field it did not
/// measure is `None`. Small fields, as a [`Usage`] is copied often.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildMeasure {
    /// The most memory a run's process group held at once, in MB: the summed
    /// resident memory of the group, sampled every second. `None` for a run
    /// that ended before its first sample.
    #[serde(default)]
    pub(crate) peak_mem_mb: Option<u32>,
    /// The same for a check's rerun and its base run, which are builds of
    /// their own in the check's slot.
    #[serde(default)]
    pub(crate) rerun_peak_mem_mb: Option<u32>,
    #[serde(default)]
    pub(crate) base_peak_mem_mb: Option<u32>,
    /// A check's own run, and its base run, in ms.
    #[serde(default)]
    pub(crate) run_ms: Option<u32>,
    #[serde(default)]
    pub(crate) base_ms: Option<u32>,
    /// A split check's test half (ci-throughput.md section 7, measure 7):
    /// the most memory its test job's process group held, MB, and the bytes
    /// of the test slot's checkout when the check's result was read, MB.
    #[serde(default)]
    pub(crate) test_peak_mem_mb: Option<u32>,
    #[serde(default)]
    pub(crate) test_disk_mb: Option<u32>,
}

// A cost is read from JSON, which has no NaN.
impl Eq for Usage {}

impl Usage {
    /// Where the cost came from, as the job's row keeps it in
    /// `cost_source`: `none` when there is no cost, so a job with no cost
    /// says so, `estimated` when the runner estimated it, `reported`
    /// otherwise.
    pub(crate) fn cost_source(&self) -> &'static str {
        match (self.cost_usd, self.cost_estimated) {
            (None, _) => "none",
            (Some(_), Some(true)) => "estimated",
            (Some(_), _) => "reported",
        }
    }
}

/// A Verifier's evidence that a finding it keeps open still stands: `line`,
/// quoted from `file` at the commit it verified, still shows the defect, and
/// `why` says why the fix's named test does not cover it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub file: String,
    pub line: String,
    #[serde(default)]
    pub why: String,
}

/// One slice of a split ticket: the ticket yardd files for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slice {
    pub title: String,
    pub body: String,
    /// What the slice leaves working once it merges.
    pub leaves: String,
}

/// The part of a job's result the conductor parses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobOutput {
    None,
    /// Fiber's reviewer denied the last attempt to end this job.
    DeniedEnding {
        command: String,
        reason: String,
        /// A verify's host reading remains available if its form was recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<String>,
    },
    /// A review: one entry per blocking finding, its text and cause. No
    /// blocking findings means it approves.
    Review {
        findings: Vec<(String, Cause)>,
        /// The places in `findings` of those the reviewer marked
        /// `blocks_main`: the change does not fix its repo's red main
        /// (order.md, Amendment 2026-12-12).
        #[serde(default)]
        blocks_main: Vec<usize>,
        /// The findings the reviewer gave the severity `note`, each its text
        /// and cause: posted on the PR, never sent to a fix
        /// (review-rounds.md, section 1j).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notes: Vec<(String, Cause)>,
    },
    /// A verify: the findings that are still open; new findings on lines
    /// the fix diff changed; of the open ones, the `UNDECIDED` ones whose
    /// proposed doc line changes what a user sees, for surveyor; and the
    /// findings about behaviour this change did not introduce, which close
    /// and are filed as tickets of their own.
    Verify {
        open: Vec<FindingId>,
        new: Vec<String>,
        /// The places in `new` of those the verify marked `blocks_main`:
        /// on a red main's fix, the new defect leaves main red (t-683).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        blocks_main: Vec<usize>,
        surveyor: Vec<FindingId>,
        preexisting: Vec<FindingId>,
        /// Findings whose cause the verify changed, with the new cause.
        #[serde(default)]
        causes: Vec<(FindingId, Cause)>,
        /// Defects seen in code the fix did not touch, each to be filed as a
        /// ticket.
        #[serde(default)]
        elsewhere: Vec<String>,
        /// When the verify leaves a finding open (it may be one whose cause
        /// is `environment`, given by an earlier verify): memory, swap and
        /// disk as the host that ran the verify read them when it ended, so a
        /// worker's reading is the worker's. Absent when none is open.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<String>,
        /// For each open finding the verify quoted, the line that still
        /// shows it. An open finding with none, or whose quote the verified
        /// commit does not hold, is unverified (D-203-1).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        quotes: Vec<(FindingId, Quote)>,
        /// The title for each ticket filed from this verify: `"<finding
        /// id>"` for a finding in `preexisting`, `"elsewhere:<index>"` for an
        /// `elsewhere` string, counted from 0 (descriptions.md, section 7).
        /// A title missing, empty or too long falls back when filed.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        titles: std::collections::BTreeMap<String, String>,
        /// For each finding the verify gave the cause `environment`, the
        /// command that failed and its last error line, as
        /// "`<command>`: <error>" (t-819). A cause `environment` with none is
        /// refused by the form; one that arrives without it anyway is
        /// dropped by the conductor.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<(FindingId, String)>,
    },
    /// A question pass: one entry per question no doc answers, and its
    /// `DESCRIPTION:` line: which of the ticket's two opening parts it found
    /// missing (`docs/design/descriptions.md`, section 3). A missing or
    /// malformed line reads as `ok`, and `warning` says what was wrong.
    Questions {
        questions: Vec<String>,
        #[serde(default)]
        description: Description,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
        /// The job's estimate of the lines the ticket changes, as the split
        /// rule counts them; `None` when it gave none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimate: Option<u32>,
        /// The slices, in order, when the job split the ticket instead of
        /// letting it build (pipeline.md, "Splitting a big ticket").
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        split: Vec<Slice>,
    },
    /// A local check: the tests that failed, and of those and `running` the
    /// ones that fail on the base commit too. Both empty when the log names
    /// none. `exit` is how the check ended, as its supervisor recorded it
    /// (see [`CheckEnd::of`]); empty from a worker that predates it.
    /// `running`: for a check killed at its timeout, the tests its log says
    /// were still running (`running_test_pattern`); empty otherwise.
    /// `base_timed_out`: the base run was killed at `base_timeout_secs`, so
    /// the tests it names as failed or still running fail on the base.
    ///
    /// A check that failed as a run ([`CheckEnd::Failed`]) was run again
    /// once on the same head before this result (D-424-1): its failed tests
    /// with the repo's `check_tests`, or the whole check when it names none
    /// or has no `check_tests`. `failed` holds only the tests that failed
    /// again, and `flaky` those that passed on the rerun. A rerun that passed
    /// leaves the job succeeded with `exit` still the first run's failure:
    /// that is how a check that passed on its rerun is told from one that
    /// passed at once.
    ///
    /// `token_lost`: the check ran with a lane token its runner lost in a
    /// restart (tokens are never on disk), and was given no new one
    /// ([`JobRunner::give_token`]), as on a worker that predates that call:
    /// it got no base run and `failed_on_base` is empty. The conductor runs
    /// the check again as a new job with a fresh token (D-497-1).
    Check {
        failed: Vec<String>,
        failed_on_base: Vec<String>,
        #[serde(default)]
        exit: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        flaky: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        running: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        base_timed_out: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        token_lost: bool,
        /// For a repo that sets `test_report`, what was wrong with the
        /// report its run (or rerun) left: `test report missing` or `test
        /// report unreadable: <reason>`. Such a run names no test, so none
        /// is flaky. `None` when the report was read, or none is set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test_report: Option<String>,
    },
    /// A diagnosis: the cause confirmed, or what was ruled out
    /// (`docs/design/review-rounds.md`, section 2a).
    Diagnosis(Diagnosis),
    /// A plan: its form's `plan`, posted on the ticket
    /// (`docs/design/pipeline.md`, section 1).
    Plan {
        plan: String,
    },
    /// A plan verify: no findings passes the plan, any send it back to the
    /// planner.
    PlanVerify {
        #[serde(default)]
        findings: Vec<String>,
    },
    /// A verify that ended well, as the host that ran it read its memory,
    /// swap and disk at the end. Its findings are in its `yard job end`
    /// form, which the conductor reads; the reading goes with them when the
    /// form keeps a finding open.
    Reading {
        reading: String,
    },
    /// A build or fix job sent back to repair a failed local check that
    /// ended `blocked` with kind `main_red`: the failure is main's, which is
    /// red. `what` is the form's `details`. The job failed.
    MainRed {
        what: String,
    },
    /// A fix job that ended `blocked` with kind `flake`: a failing CI test
    /// it could not make fail locally, whose log shows no cause in the
    /// change (ci-throughput.md, section 3). `what` is the form's
    /// `details`. The job failed; a `fix_ci` job reruns CI once on it.
    Flake {
        what: String,
    },
    /// A job that ended `blocked` with kind `environment` or `denied`: the
    /// host or a tool stopped it, or a guard refused a command it needs
    /// (`docs/design/parks.md`, section 2). It parks.
    Blocked(Blocked),
}

/// A diagnosis's verdict, as `diagnose.done` records it: `verdict` is
/// `confirmed` or `not_found`, and each field the verdict has none of is
/// absent (`docs/design/review-rounds.md`, section 2a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Diagnosis {
    /// The cause, where it is, and a reproduction that fails now: a test,
    /// a command, or both. `local` says whether it fails where the repo's
    /// local check runs; `ci_job` names the CI job that runs where it does,
    /// or `host` the host in `[hosts]` whose local check does (section 2c).
    /// `written`: the diagnosis wrote the test itself; `test_patch` is the
    /// worktree's diff that holds it, which the conductor reads after the
    /// job (review-rounds.md, section 2e).
    Confirmed {
        file: String,
        line: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        local: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ci_job: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        written: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test_patch: Option<String>,
    },
    /// No cause found: what was ruled out, and how. Never empty.
    NotFound { ruled_out: Vec<String> },
}

/// What stopped a job that says it was blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedKind {
    /// The host or a tool failed, not the change.
    Environment,
    /// A permission guard refused a command the job needs.
    Denied,
}

impl BlockedKind {}

/// A job's `blocked` result, of kind `environment` or `denied`, from the
/// form it ended with through `yard job end`. `text` is its `details`; a
/// `denied` also gives `command`, `cwd` and `refused`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocked {
    pub kind: BlockedKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// For an `environment` block: memory, swap and disk as the host that
    /// ran the job read them when it ended. Set by the runner that ran the
    /// job, so a worker's reading is the worker's; absent from one that
    /// predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<String>,
}

impl JobOutput {
    /// The output of a check that ended with nothing yard can read of how:
    /// lost, so it runs again and is never taken as a failure of the change.
    pub fn lost_check() -> JobOutput {
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: supervise::LOST.to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    }
}

/// How a local check ended, read from its `exit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckEnd {
    Passed,
    /// The command ran and failed: `exit <n>`, n not 126 or 127. Only this
    /// is a failure the lane can repair.
    Failed,
    /// It ran past `check_timeout_secs` and was killed.
    TimedOut,
    /// It did not run to an end, and nothing says the change is at fault:
    /// its supervisor ended with no `exit` written, as when the service
    /// stops; it exited 75, the build slot's wait running out
    /// (`CARGO_SLOT_MAX_WAIT`); or a signal other than yard's timeout killed
    /// it, as the host running out of memory does.
    Lost,
    /// Anything else: the command never ran (`exit 126`, `exit 127`), was
    /// stopped by yard, or its temp dir could not be removed.
    NotRun(String),
}

impl CheckEnd {
    pub(crate) fn of(exit: &str) -> CheckEnd {
        let exit = exit.trim();
        match exit {
            "0" => CheckEnd::Passed,
            "timeout" => CheckEnd::TimedOut,
            "lost" | "signal" => CheckEnd::Lost,
            _ => match exit.strip_prefix("exit ").map(str::parse::<i32>) {
                Some(Ok(75)) => CheckEnd::Lost,
                Some(Ok(126 | 127)) | Some(Err(_)) | None => CheckEnd::NotRun(exit.to_string()),
                Some(Ok(_)) => CheckEnd::Failed,
            },
        }
    }
}

/// Runs a closure with a runner built from the values in force now.
pub type FreshBuilder<'a> = dyn Fn(&mut dyn FnMut(&dyn JobRunner)) -> bool + 'a;

/// A pass's jobs, with each launch built again from the values in force
/// then: a model list or timeout `yard set` stored while the pass runs is
/// the next job's, and a job already started keeps the one it started with
/// (`docs/design/settings.md`). Every other call goes to `held`, the runner
/// the pass began with, which finds, waits on and stops the jobs it started.
pub struct FreshJobs<'a> {
    pub held: &'a dyn JobRunner,
    /// Runs the closure it is given with a runner built from the values in
    /// force now; `false`, with the closure not run, when they cannot be
    /// read or the runner cannot be built: the launch then goes to `held`.
    pub fresh: &'a FreshBuilder<'a>,
}

impl FreshJobs<'_> {
    fn launching<R>(&self, call: impl FnOnce(&dyn JobRunner) -> R) -> R {
        let mut call = Some(call);
        let mut out = None;
        let ran = (self.fresh)(&mut |runner| {
            if let Some(call) = call.take() {
                out = Some(call(runner));
            }
        });
        match (ran, out, call) {
            (_, Some(out), _) => out,
            (_, None, Some(call)) => call(self.held),
            (_, None, None) => unreachable!("a launch ran twice"),
        }
    }
}

impl JobRunner for FreshJobs<'_> {
    fn await_stop(&self, ticket: TicketId) {
        self.held.await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.launching(|runner| runner.pick(spec))
    }

    fn ready(&self, key: &str) -> Result<(), PortError> {
        self.launching(|runner| runner.ready(key))
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.start(key, spec))
    }

    fn start_within(
        &self,
        key: &str,
        spec: &JobSpec,
        bound: Duration,
    ) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.start_within(key, spec, bound))
    }

    fn start_filled(
        &self,
        key: &str,
        spec: &JobSpec,
        bound: Option<Duration>,
        fill: &Fill,
    ) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.start_filled(key, spec, bound, fill))
    }

    fn resume_filled(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        fill: &Fill,
    ) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.resume_filled(key, from, spec, fill))
    }

    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.start_routed(key, spec, review))
    }

    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.resume(key, from, spec, prompt))
    }

    fn resume_routed(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.launching(|runner| runner.resume_routed(key, from, spec, prompt, review))
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.held.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.held.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.held.wait(job)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.held.wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.held.result(job)
    }

    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.held.reported_tokens(job)
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.held.hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.held.stop_session(job, session, within)
    }

    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        self.held.send(job, text)
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.held.tools(job)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.held.check_command()
    }

    fn splits_checks(&self) -> bool {
        self.launching(|runner| runner.splits_checks())
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.held.awaits_test(job)
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        self.held.test_slot_of(job)
    }

    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        self.held.start_test(job, slot, threads)
    }

    fn needs_token(&self, job: &JobHandle) -> bool {
        self.held.needs_token(job)
    }

    fn give_token(&self, job: &JobHandle, token: LaneToken) -> Result<(), PortError> {
        self.held.give_token(job, token)
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.held.ends_through_tool(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.held.can_resume(job)
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.held.recorded_lost(job)
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        self.held.supervisor_gone(key)
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.held.same_harness(job, model)
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        self.held.finished_at(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.held.recorded_by(kind)
    }
}
/// Adds to a spec what is read only for a job that starts
/// ([`JobRunner::start_filled`]).
pub type Fill<'a> = dyn Fn(&mut JobSpec) -> Result<(), PortError> + 'a;

pub trait JobRunner {
    /// The entry a job for `spec` starts on, picked from its step's list at
    /// the ticket's tier by the family rules, recorded on the job's row
    /// before it starts. `None` for a kind that runs no model, or a runner
    /// that cannot tell.
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        let _ = spec;
        None
    }

    /// Whether a job keyed `key` can be started now: an error when the
    /// runner it would go to cannot be reached, naming it. Asked before an
    /// activation is recorded as started. Default: yes.
    fn ready(&self, key: &str) -> Result<(), PortError> {
        let _ = key;
        Ok(())
    }

    /// Start a job under `key`, the caller's own name for this attempt. The
    /// caller records the key before it calls, so a handle lost in a crash
    /// can be had again from [`JobRunner::find`].
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError>;

    /// [`JobRunner::start`], waiting at most `bound` in the caller's thread
    /// for a build slot: one thread runs every member of a group, so a check
    /// queued for a slot must not hold back the reviews beside it. A start
    /// that got none keeps its place in the queue for the next ask, as one
    /// whose own wait ran out does. Default: a runner that queues for no
    /// slot starts as it always does.
    fn start_within(
        &self,
        key: &str,
        spec: &JobSpec,
        bound: Duration,
    ) -> Result<JobHandle, PortError> {
        let _ = bound;
        self.start(key, spec)
    }

    /// [`JobRunner::start`], or [`JobRunner::start_within`] with a `bound`,
    /// for a spec whose brief lacks texts that are read only for a job that
    /// starts: `fill` adds them. A runner that can refuse a start calls it
    /// only once the start is let through. Default: fill, then start.
    fn start_filled(
        &self,
        key: &str,
        spec: &JobSpec,
        bound: Option<Duration>,
        fill: &Fill,
    ) -> Result<JobHandle, PortError> {
        let mut spec = spec.clone();
        fill(&mut spec)?;
        match bound {
            Some(bound) => self.start_within(key, &spec, bound),
            None => self.start(key, &spec),
        }
    }

    /// [`JobRunner::resume`] as [`JobRunner::start_filled`] starts: the
    /// prompt is the filled spec's `lane.news`.
    fn resume_filled(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        fill: &Fill,
    ) -> Result<JobHandle, PortError> {
        let mut spec = spec.clone();
        fill(&mut spec)?;
        let news = spec.lane.news.clone().unwrap_or_default();
        self.resume(key, from, &spec, &news)
    }

    /// The job that was started under `key`, when there is one.
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError>;

    /// Stop the job started under `key` and return once it no longer runs.
    /// A job that already ended, or was never started, is left as it is.
    fn stop(&self, key: &str) -> Result<(), PortError>;

    /// Wait until a stop already under way has recorded its outcome before
    /// the conductor reads stopped jobs. Call with no store or slot lock held.
    /// Runners without a stop fence have nothing to wait for.
    fn await_stop(&self, ticket: TicketId) {
        let _ = ticket;
    }

    /// Block until the job ends.
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError>;

    /// Wait at most about `timeout` for the job to end: `None` while it still
    /// runs. The conductor waits in these slices and renews its claim between
    /// them, so a job longer than the lease does not lose the ticket. A runner
    /// whose jobs end at once can keep this default.
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let _ = timeout;
        self.wait(job).map(Some)
    }

    /// The result of a job that has ended.
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError>;

    /// The token total a job still running has reported so far, when its
    /// runner can tell; `None` when it cannot. An activation's daily cap
    /// counts it before the job ends (roles.md section 3).
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        let _ = job;
        Ok(None)
    }

    /// How many times the harness has compacted the session of `job`, with a
    /// later turn showing it ran on: the transcript is read, not the job's
    /// record. When `ended`, the job runs no more, so a compaction it ended
    /// right after counts too. `None` when its runner cannot tell (roles.md
    /// section 10).
    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        let _ = (job, ended);
        Ok(None)
    }

    /// Whether Fiber's hub that the ended job `job` connected to answers
    /// now, on the host and as the user it ran on. Asked once, and a hub
    /// silent for `within` does not answer: the conductor asks again before
    /// it retries a job that lost the hub (`docs/design/parks.md`, section
    /// 1). A runner with no hub to ask says it does.
    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        let _ = (job, within);
        Ok(true)
    }

    /// Stop the Fiber session `session` that the ended job `job` started, on
    /// the hub [`Self::hub_answers`] asks, giving it `within`, and read its
    /// tokens. Only that session is stopped, never the hub
    /// (`docs/design/parks.md`, section 1). A runner with no hub to ask
    /// cannot say the session stopped.
    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        let _ = (job, session, within);
        Ok(SessionStop::default())
    }

    /// Give the running session of `job` the message `text`
    /// (`docs/design/harness.md` section 2) and return the answer once its
    /// supervisor gives one: `Sent` when the model was given it mid-run,
    /// `Held` when it is given in one more turn before the job's end, and
    /// `Ended` when the job takes no more messages. A runner that reaches no
    /// running session answers `Ended`, and the message goes to the next
    /// brief.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        let _ = (job, text);
        Ok(harness::Sent::Ended)
    }

    /// The tools version the started job `job` runs with, and the harnesses
    /// on its host whose skills it does not pin, when its runner pins tools
    /// (`docs/design/worker.md`, section 9); `None` for an unpinned job.
    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        let _ = job;
        None
    }

    /// What a check of this runner's repo runs on its host, as configured:
    /// the command line, then each `check_env` entry, yard's own before the
    /// host's `worker.toml` ones, placeholders left unfilled. A check's
    /// receipt is keyed by its hash (pipeline.md section 5). `None` when the
    /// runner cannot tell: such a check neither uses a receipt nor writes
    /// one.
    fn check_command(&self) -> Option<Vec<String>> {
        None
    }

    /// The number of the build slot the job started under `key` holds, from
    /// 1, when its runner gives slots numbers: the check's `check.started`
    /// records it. `None` otherwise.
    fn slot(&self, key: &str) -> Option<u32> {
        let _ = key;
        None
    }

    /// Whether a build slot of `host` is kept for `ticket`, which waits for
    /// one and whose job `spec` starts next (worker.md section 6): one is
    /// when a slot is free and the slot order gives it to the ticket. `None`
    /// when the runner has no slot order for `host`.
    fn keep_slot(&self, host: &str, spec: &JobSpec) -> Option<bool> {
        let _ = (host, spec);
        None
    }

    /// Whether this runner runs a split check's two halves as two jobs when
    /// the gate asks ([`JobSpec::build_only`]): only a runner on the host the
    /// check runs on, with the repo's `check_build` and `check_test` set
    /// (ci-throughput.md section 5). `false` runs the whole check in its
    /// build slot, as with `test_slots = 0`.
    fn splits_checks(&self) -> bool {
        false
    }

    /// Whether `job`, a check launched [`JobSpec::build_only`], has ended
    /// its build in success and waits for its test job, which
    /// [`JobRunner::start_test`] starts: its wait said it succeeded, but the
    /// check is not over.
    fn awaits_test(&self, job: &JobHandle) -> bool {
        let _ = job;
        false
    }

    /// The test slot the test half of the split check `job` runs in, when
    /// it is running: how a restarted yardd restores the slot's hold.
    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        let _ = job;
        None
    }

    /// Start the test half of the split check `job`, whose build passed, in
    /// test slot `slot` with `threads` as `NEXTEST_TEST_THREADS`. Waits on
    /// `job` go on to wait for the test job, and its result is the check's.
    /// Started once: a second call starts nothing.
    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        let _ = (slot, threads);
        Err(PortError::Failed {
            port: "job runner",
            message: format!("{} cannot run a check's tests on their own", job.0),
        })
    }

    /// Whether the check `job` stands still for want of a lane token: the
    /// runner that held its own restarted, tokens are never on disk, and its
    /// test half, its rerun or its base run has yet to start. A wait on it
    /// answers failed until [`JobRunner::give_token`], which is no end of
    /// the check: its slot stays held.
    fn needs_token(&self, job: &JobHandle) -> bool {
        let _ = job;
        false
    }

    /// Give the check `job` a new lane token, kept in memory only. The next
    /// wait on it goes on from the run it had yet to start.
    fn give_token(&self, job: &JobHandle, token: LaneToken) -> Result<(), PortError> {
        let _ = (job, token);
        Ok(())
    }

    /// Whether this runner's model jobs of `kind` can run `yard job end`, as
    /// a job on a host with the CLI and a lane token can. The conductor
    /// requires an author's job to record its result through the tool only
    /// when they can. A live runner answers alike for every kind.
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        let _ = kind;
        false
    }

    /// Whether the conductor can learn the result of a `kind` job this runner
    /// starts, through `yard job end` or through [`JobRunner::result`]. A
    /// review, verify or diagnose job gives its result only through the
    /// tool, so a runner whose jobs cannot run it (a `--direct` run's)
    /// cannot give one, and the conductor starts none (D-474-1).
    fn reads_result(&self, kind: JobKind) -> bool {
        let _ = kind;
        true
    }

    /// Whether the ended job `job` can be resumed: its session kept, so a
    /// new prompt reaches the same model with what it already did.
    fn can_resume(&self, job: &JobHandle) -> bool {
        let _ = job;
        false
    }

    /// Whether the job ended `lost`: its supervisor died with no `exit`
    /// written, so no failure counts for it and its step runs again
    /// (D-883-1). Read from the job's own `exit`, so it is no part of a
    /// result, and worker messages stay as they were. Default: no.
    fn recorded_lost(&self, job: &JobHandle) -> bool {
        let _ = job;
        false
    }

    /// Whether the job `key` has a lock naming a supervisor that no longer
    /// runs and no `exit`: a stop of it ends it lost, not stopped (t-888,
    /// D-883-1). Default: no.
    fn supervisor_gone(&self, key: &str) -> bool {
        let _ = key;
        false
    }

    /// Whether the harness that serves `model` now is the one the ended job
    /// `job` ran in: a session id is the harness's own, so another harness
    /// cannot resume it. A runner that keeps one harness says so.
    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        let _ = (job, model);
        true
    }

    /// When the harness last ran the ended job `job`: when its supervisor
    /// wrote its end, not when `yardd` read it, which is later after a
    /// restart. `None` when the runner cannot tell; a prompt cache's age
    /// is then unknown and a session is not resumed for it.
    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        let _ = job;
        None
    }

    /// The actor the record of a `kind` job's result carries: the identity
    /// of the worker the job ran in when that worker writes the record, as
    /// the review worker does for review and verify jobs once trust is on
    /// (identities.md ticket 6). `None`: the conductor's own record, with
    /// no actor, as before trust.
    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        let _ = kind;
        None
    }

    /// Resume the ended job `from` under `key` with `prompt`, as a new job of
    /// `spec`'s kind: the session goes on, it is not started again. Fails on
    /// a runner or job that cannot be resumed; the caller then starts the job
    /// fresh with [`JobRunner::start`].
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        let _ = (key, spec, prompt);
        Err(PortError::Failed {
            port: "job_runner",
            message: format!("job {} cannot be resumed", from.0),
        })
    }

    /// [`JobRunner::start`] for a caller that counted the job's slot on a
    /// route: `review` is `Some(true)` for the review worker, `Some(false)`
    /// for the ticket's host. A runner that routes a job by what it reads as
    /// it launches (review trust) reads it once and refuses the launch when
    /// it reads the other route (`remote::REROUTED`), so a slot is never
    /// counted on a host the job does not run on. A runner that does not
    /// route ignores it.
    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        let _ = review;
        self.start(key, spec)
    }

    /// [`JobRunner::resume`] for a caller that counted the job's slot on a
    /// route, as for [`JobRunner::start_routed`].
    fn resume_routed(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        let _ = review;
        self.resume(key, from, spec, prompt)
    }
}
