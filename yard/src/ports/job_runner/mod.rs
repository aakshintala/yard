//! Jobs: one fresh piece of work per step. The real runner starts each model
//! job's harness through `yard supervise` and the `harness` crate.

pub mod builtin;
pub mod fake;
pub mod live;
pub mod reading;
pub mod remote;
pub mod supervise;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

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
    /// A role's activation (`docs/design/roles.md`, section 3): one session
    /// on one subject, its prompt the brief `yardd` built. Not a row in
    /// `jobs`.
    Activation,
    /// The console's summary of a topic (`console-api.md`, "Summarise"): one
    /// short model session the owner waits for. It is outside the job cap
    /// (D-340-1): it takes no job slot and no build slot.
    Summarise,
}

/// What an activation's job needs beyond its brief.
#[derive(Clone, PartialEq, Eq)]
pub struct ActivationJob {
    /// The activation's id, set in the job's environment as
    /// `YARD_ACTIVATION`.
    pub id: i64,
    /// The `--model` argument, effort included: the role's model.
    pub model: String,
    /// How long the job may run before its supervisor cancels it.
    pub timeout_ms: u64,
    /// The role's token for this activation, set in the job's environment
    /// as `YARD_TOKEN`: valid while the activation runs (roles.md
    /// section 7).
    pub token: String,
}

// The token is a credential: it is never printed.
impl fmt::Debug for ActivationJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActivationJob")
            .field("id", &self.id)
            .field("model", &self.model)
            .field("timeout_ms", &self.timeout_ms)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl fmt::Display for JobKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f)
    }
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
    /// The family recorded on the ticket's latest build job: a fix job
    /// prefers it. `None` before the build and for other kinds.
    pub builder: Option<String>,
    /// The ticket's effective review tier when the job starts. It picks the
    /// model of a review, behaviour or verify job.
    pub tier: Tier,
    /// For a build or fix job started again to repair the local check that
    /// failed on its commit: what failed. `None` for every other job.
    pub repair: Option<CheckFailure>,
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
    /// The commit the job is for, when the step names one: the head a
    /// review or verify judges. The review worker fetches it into a
    /// checkout of its own (identities.md ticket 6). `None` otherwise.
    pub head: Option<crate::types::CommitSha>,
}

/// The quota readings as a pick reads them. A reading is keyed by its
/// provider, or by `<provider>#<quota_key>` for one limit inside it
/// ([`QuotaView::key`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaView {
    /// The providers a job refused on their limit, each with why:
    /// `<provider> depleted until <time>`. Every entry of the provider is
    /// out, whatever its `quota_key` and whatever the feed says since.
    pub held: std::collections::BTreeMap<String, String>,
    /// The readings that keep an entry out, each with why: the feed's
    /// `depleted`, or `left` under the provider's `min_left`.
    pub out: std::collections::BTreeMap<String, String>,
    /// The `critical` readings, each with why: they pass for a ticket in
    /// flight and not to launch one ([`QuotaView::launching`]).
    pub critical: std::collections::BTreeMap<String, String>,
    /// The readings known to have room (`healthy`, `warning` or
    /// `critical`): their entries are tried before those with no reading.
    pub known: std::collections::BTreeSet<String>,
    /// The entries (`<model>[:<effort>]`) this logical job has already
    /// started on in the pass, each of which failed on a limit: a quota
    /// retry never takes one again, so the retries are bounded by the
    /// list's length whatever the readings say (section 3).
    pub tried: std::collections::BTreeSet<String>,
    /// The entry the failed job before this one ran on, when that job never
    /// reached a model and this is its one retry: the retry starts on the
    /// same entry, whatever the readings say now (section 3).
    pub same: Option<String>,
}

impl QuotaView {
    /// What joins a provider and its `quota_key` in a reading's key.
    pub const KEY_SEP: char = '#';

    /// The key of the reading an entry reads: its provider's, or its
    /// `quota_key`'s inside the provider when it has one.
    pub fn key(provider: &str, quota_key: Option<&str>) -> String {
        match quota_key {
            Some(quota_key) => format!("{provider}{}{quota_key}", Self::KEY_SEP),
            None => provider.to_string(),
        }
    }

    /// Why quota keeps the entry on `provider` (and `quota_key`) out, or
    /// `None` when it may run.
    pub fn bar(&self, provider: &str, quota_key: Option<&str>) -> Option<&String> {
        self.held
            .get(provider)
            .or_else(|| self.out.get(&Self::key(provider, quota_key)))
    }

    /// Whether the entry's reading is known to have room.
    pub fn is_known(&self, provider: &str, quota_key: Option<&str>) -> bool {
        self.known.contains(&Self::key(provider, quota_key))
    }

    /// The view for launching a ticket, or for its first job: a `critical`
    /// reading keeps its entries out too (section 3: finish what is
    /// started before starting more).
    pub fn launching(mut self) -> QuotaView {
        for (key, why) in std::mem::take(&mut self.critical) {
            self.out.entry(key).or_insert(why);
        }
        self
    }

    /// Whether no reading keeps any entry out.
    pub fn is_clear(&self) -> bool {
        self.held.is_empty() && self.out.is_empty()
    }

    /// Why a quota retry passes over `entry`.
    pub fn tried_why(entry: &str) -> String {
        format!("{entry} hit its limit on this job")
    }

    /// Whether `why`, the reason an entry was passed over, is one quota
    /// gives: its provider is out, or this job already hit its limit on it.
    pub fn gives(&self, why: &str) -> bool {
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
}

/// A failed local check, as a repair job is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFailure {
    /// The failed tests the check named; empty for a compile, format or lint
    /// error.
    pub tests: Vec<String>,
    /// Where the check's full output is.
    pub log: String,
}

/// The entry a job runs on: the model at its effort, written
/// `<model>:<effort>`, its family and the provider it draws on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobModel {
    pub model: String,
    pub family: String,
    pub provider: String,
}

impl JobModel {
    /// An entry with no provider of its own: `model:<model>`.
    pub fn of(model: &str, family: &str) -> JobModel {
        JobModel {
            model: model.to_string(),
            family: family.to_string(),
            provider: format!("model:{model}"),
        }
    }
}

/// What a pick over a step's list found: the entry taken, `None` when no
/// entry may run, and each entry passed over before it with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub chosen: Option<JobModel>,
    pub skipped: Vec<(String, String)>,
    /// The `(model, provider)` of every entry of the list the pick walked,
    /// effort left out, so a later reader knows which list the job used.
    /// Empty from a runner that keeps no list.
    pub list: Vec<(String, String)>,
    /// The name of every entry of the whole list, past the one chosen too,
    /// that the ticket's `not-harness` marks pass over. A job an earlier
    /// pass left with its inputs written is kept only when its entry is not
    /// one of them.
    pub marked: Vec<String>,
    /// No entry was chosen, and every entry the host does not refuse the
    /// harness of is passed over by the ticket's `not-harness` marks (or the
    /// host refuses them all): the host can run no harness entry of the
    /// step (`host:<name>:harness`, parks.md section 1). Whether the host
    /// itself refused any is no part of it.
    pub harness_gap: bool,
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
    pub fn parse(token: &str) -> Option<Description> {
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
    pub fn missing(self) -> &'static [&'static str] {
        match self {
            Description::Ok => &[],
            Description::Problem => &["Problem"],
            Description::After => &["After this"],
            Description::Both => &["Problem", "After this"],
        }
    }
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
}

// A cost is read from JSON, which has no NaN.
impl Eq for Usage {}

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

/// The part of a job's result the conductor parses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobOutput {
    None,
    /// A review: one entry per finding, its text and cause. No findings
    /// means it approves.
    Review {
        findings: Vec<(String, Cause)>,
    },
    /// A verify: the findings that are still open; new findings on lines
    /// the fix diff changed; of the open ones, the `UNDECIDED` ones whose
    /// proposed doc line changes what a user sees, for surveyor; and the
    /// findings about behaviour this change did not introduce, which close
    /// and are filed as tickets of their own.
    Verify {
        open: Vec<FindingId>,
        new: Vec<String>,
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
    },
    /// A local check: the tests that failed, and of those the ones that fail
    /// on the base commit too. Both empty when the log names none. `exit` is
    /// how the check ended, as its supervisor recorded it (see
    /// [`CheckEnd::of`]); empty from a worker that predates it.
    Check {
        failed: Vec<String>,
        failed_on_base: Vec<String>,
        #[serde(default)]
        exit: String,
    },
    /// A diagnosis: the cause confirmed, or what was ruled out
    /// (`docs/design/review-rounds.md`, section 2a).
    Diagnosis(Diagnosis),
    /// A job whose kind answers with a block, that ended done but whose last
    /// message holds no block, or one that does not parse: `error` says
    /// which. Its work may be done and only its delivery failed, so the
    /// conductor runs it once more (rule `no_block`). A block that parses but
    /// names a finding the job was not sent, or names one twice, is not this:
    /// it is [`JobOutput::None`].
    NoBlock {
        error: String,
    },
    /// A build or fix job sent back to repair a failed local check that
    /// ended `STATUS: BLOCKED main_red: <what>`: the failure is main's, which
    /// is red. `what` is the job's text after the colon. The job failed.
    MainRed {
        what: String,
    },
    /// A job that ended with one of the two `STATUS: BLOCKED` forms the
    /// briefs give: the host or a tool stopped it, or a guard refused a
    /// command it needs (`docs/design/parks.md`, section 2). It parks.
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
    /// local check runs; `ci_job` names the CI job that runs where it does.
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

impl BlockedKind {
    /// The park reason it gives.
    pub fn reason(self) -> &'static str {
        match self {
            BlockedKind::Environment => "environment",
            BlockedKind::Denied => "denied",
        }
    }
}

/// A job's `STATUS: BLOCKED environment: ...` or `STATUS: BLOCKED denied:
/// ...` line, read. `text` is the line after the kind's word; a `denied`
/// line also gives the parts it holds of `command`, `cwd` and `refused`.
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

/// The marker before a `denied` line's directory.
const CWD_MARK: &str = " | cwd: ";
/// The marker before a `denied` line's refusal.
const REFUSED_MARK: &str = " | refused by: ";

impl Blocked {
    /// The `blocked` the last `STATUS:` line of `text` gives, when it is
    /// `STATUS: BLOCKED environment: ...` or `STATUS: BLOCKED denied: ...`.
    /// Any other last `STATUS:` line, `STATUS: BLOCKED <reason>` included,
    /// gives none: a failed job, as before. A `denied` line is split on the
    /// last ` | cwd: ` and the last ` | refused by: `, so a pipe inside the
    /// command survives; a part the line lacks is left out, and the line
    /// still parks `denied`.
    pub fn parse(text: &str) -> Option<Blocked> {
        let line = text
            .lines()
            .map(str::trim)
            .rfind(|line| line.starts_with("STATUS:"))?;
        let rest = line
            .strip_prefix("STATUS:")?
            .trim_start()
            .strip_prefix("BLOCKED")?;
        let rest = rest.trim_start();
        if let Some(text) = rest.strip_prefix("environment:") {
            return Some(Blocked {
                kind: BlockedKind::Environment,
                text: text.trim().to_string(),
                command: None,
                cwd: None,
                refused: None,
                reading: None,
            });
        }
        let text = rest.strip_prefix("denied:")?.trim();
        let cwd_at = text.rfind(CWD_MARK);
        let refused_at = text.rfind(REFUSED_MARK);
        // Each part runs from its marker to the other marker after it, or
        // to the end.
        let part = |at: Option<usize>, mark: &str, other: Option<usize>| {
            at.map(|at| {
                let end = other.filter(|other| *other > at).unwrap_or(text.len());
                text[at + mark.len()..end].trim().to_string()
            })
        };
        let first = [cwd_at, refused_at].into_iter().flatten().min();
        let command = text[..first.unwrap_or(text.len())].trim();
        Some(Blocked {
            kind: BlockedKind::Denied,
            text: text.to_string(),
            command: (!command.is_empty()).then(|| command.to_string()),
            cwd: part(cwd_at, CWD_MARK, refused_at).filter(|cwd| !cwd.is_empty()),
            refused: part(refused_at, REFUSED_MARK, cwd_at).filter(|r| !r.is_empty()),
            reading: None,
        })
    }
}

/// How a local check ended, read from its `exit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckEnd {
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
    pub fn of(exit: &str) -> CheckEnd {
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

pub trait JobRunner {
    /// The entry a job for `spec` starts on, picked from its step's list at
    /// the ticket's tier by the family rules, recorded on the job's row
    /// before it starts. `None` for a kind that runs no model, or a runner
    /// that cannot tell.
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        let _ = spec;
        None
    }

    /// Start a job under `key`, the caller's own name for this attempt. The
    /// caller records the key before it calls, so a handle lost in a crash
    /// can be had again from [`JobRunner::find`].
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError>;

    /// The job that was started under `key`, when there is one.
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError>;

    /// Stop the job started under `key` and return once it no longer runs.
    /// A job that already ended, or was never started, is left as it is.
    fn stop(&self, key: &str) -> Result<(), PortError>;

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

    /// Whether this runner's model jobs can run `yard job end`, as a job on
    /// a host with the CLI and a lane token can. The conductor requires a
    /// build to record its result through the tool only when they can.
    fn ends_through_tool(&self) -> bool {
        false
    }

    /// Whether the ended job `job` can be resumed: its session kept, so a
    /// new prompt reaches the same model with what it already did.
    fn can_resume(&self, job: &JobHandle) -> bool {
        let _ = job;
        false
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

#[cfg(test)]
mod tests {
    use super::{Blocked, BlockedKind};

    #[test]
    fn an_environment_line_gives_its_text() {
        let text = "Ran the build.\nSTATUS: BLOCKED environment: cargo test killed: signal 9\n";
        let blocked = Blocked::parse(text).unwrap();
        assert_eq!(blocked.kind, BlockedKind::Environment);
        assert_eq!(blocked.text, "cargo test killed: signal 9");
        assert_eq!(blocked.command, None);
    }

    #[test]
    fn a_denied_line_splits_on_the_last_markers_and_keeps_a_pipe_in_the_command() {
        let text = "STATUS: BLOCKED denied: ps aux | grep yard | cwd: /lanes/t-1 | refused by: Bash(ps:*) is not allowed";
        let blocked = Blocked::parse(text).unwrap();
        assert_eq!(blocked.kind, BlockedKind::Denied);
        assert_eq!(blocked.command.as_deref(), Some("ps aux | grep yard"));
        assert_eq!(blocked.cwd.as_deref(), Some("/lanes/t-1"));
        assert_eq!(
            blocked.refused.as_deref(),
            Some("Bash(ps:*) is not allowed")
        );
    }

    #[test]
    fn a_denied_line_missing_a_part_still_parks_denied_with_the_parts_it_gave() {
        let blocked =
            Blocked::parse("STATUS: BLOCKED denied: rm -rf target | refused by: no").unwrap();
        assert_eq!(blocked.kind, BlockedKind::Denied);
        assert_eq!(blocked.text, "rm -rf target | refused by: no");
        assert_eq!(blocked.command.as_deref(), Some("rm -rf target"));
        assert_eq!(blocked.cwd, None);
        assert_eq!(blocked.refused.as_deref(), Some("no"));
    }

    #[test]
    fn any_other_blocked_line_or_an_earlier_one_is_no_block() {
        assert_eq!(
            Blocked::parse("STATUS: BLOCKED the tests need a database"),
            None
        );
        assert_eq!(Blocked::parse("STATUS: DONE"), None);
        assert_eq!(
            Blocked::parse("STATUS: BLOCKED environment: disk full\nSTATUS: DONE"),
            None
        );
    }
}
