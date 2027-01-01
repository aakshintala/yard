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
pub(crate) mod output;
pub(crate) mod peak_mem;
pub(crate) mod pin;
pub(crate) mod placed;
pub(crate) mod reach;
pub(crate) mod reading;
pub mod remote;
pub(crate) mod role;
pub(crate) mod scans;
pub(crate) mod slot_waits;
pub mod slots;
pub(crate) mod split;
pub mod supervise;
pub(crate) mod test_report;

use crate::worker::protocol::{TargetCheck, ToolReport};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use split::{ARCHIVE, CheckPhase, CheckSplit, SOURCE};

pub use crate::values::runner::*;

use super::PortError;
use crate::store::{Finding, TicketKind};
use crate::types::{TicketId, Tier};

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

/// A failed check-machine run used as the first run of a local check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRerun {
    pub log: String,
    pub report: String,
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
    /// For a `fix_ci` job: the whole logs its brief cuts from. The runner
    /// writes them beside the job and names the file in place of
    /// [`UNSENT_CHECK_LOG`].
    pub ci_log: Option<String>,
    /// The context size the harness compacts the session at.
    pub compact_window_tokens: Option<u64>,
    /// For a review or verify job: whether a push already carried its head
    /// to the branch. A head not yet pushed is only on its wip ref, and the
    /// review worker refuses it when the ref is missing or at another
    /// commit; a published head may be fetched by its sha.
    pub(crate) head_published: bool,
    /// The newest saved head was kept on yardd rather than pushed.
    pub(crate) head_kept: bool,
    /// For a fix job: whether it was sent a finding that an earlier fix was
    /// sent and a later verify left open (t-1816). Its brief then opens the
    /// findings with `fix-again.md`.
    pub fix_again: bool,
    /// The skills this job's node names, as its brief gives them.
    pub(crate) skills: SkillText,
}

/// A job's skills (`docs/design/skills.md`), in order of name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillText {
    /// Name, how it is given, and the text of its `SKILL.md` for an
    /// `Always` one or its description for a `Useful` one.
    pub(crate) skills: Vec<(String, crate::values::pipeline::SkillUse, String)>,
    /// Whether the session this job resumes was given them already.
    pub(crate) held: bool,
}

/// Adds to a spec what is read only for a job that starts
/// ([`JobRunner::start_filled`]).
pub type Fill<'a> = dyn Fn(&mut JobSpec) -> Result<(), PortError> + 'a;

/// What the runner of a role placed on another machine says of a tool there,
/// in the role's own account.
#[derive(Debug, Clone)]
pub struct TargetTool {
    pub host: String,
    pub account: String,
    /// The digest of the policy installed for the role there.
    pub policy_digest: String,
    pub report: ToolReport,
}

pub trait JobRunner {
    /// Scrub a handoff using the running supervisor's original secret inventory.
    /// Failure must not fall back to a different inventory.
    fn scrub_handoff(&self, _key: &str, _form: &str) -> Result<String, PortError> {
        Err(PortError::Failed {
            port: "job_runner",
            message: "the job's supervisor cannot scrub its handoff".into(),
        })
    }
    /// Read the next batch of already-redacted events for an ended job. The
    /// boolean means the log is whole; None means this runner cannot read it.
    fn ended_session_events(
        &self,
        _key: &str,
        _from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        Ok(None)
    }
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

    /// Open the channel the job keyed `key` reaches `yardd` by, or make sure
    /// it is open: asked before a launch and again for a running job, since a
    /// lost link closes it. Default, for a job on this machine: it needs none.
    fn open_relay(&self, key: &str) -> Result<(), PortError> {
        let _ = key;
        Ok(())
    }

    /// `harness`'s `program` as found where the job keyed `key` would run,
    /// when that is another machine; `None` when it runs on this one, which
    /// is the default.
    fn target_tool(
        &self,
        key: &str,
        harness: &str,
        program: &str,
    ) -> Result<Option<TargetTool>, PortError> {
        let _ = (key, harness, program);
        Ok(None)
    }

    /// What became of the attempt `run` to check `version` of `harness`'s
    /// `program` where the job keyed `key` would run on another machine. An
    /// attempt no runner there has seen is started, unless a check of the
    /// tool already runs. Default, for a job on this machine: an error.
    fn target_check(
        &self,
        key: &str,
        harness: &str,
        program: &str,
        version: &str,
        run: &str,
    ) -> Result<TargetCheck, PortError> {
        let _ = (harness, program, version, run);
        Err(PortError::Failed {
            port: "job_runner",
            message: format!("{key} runs on no other machine"),
        })
    }

    /// Start a job under `key`, the caller's own name for this attempt. The
    /// caller records the key before it calls, so a handle lost in a crash
    /// can be had again from [`JobRunner::find`].
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError>;

    /// Start at the existing local rerun of a named remote failure. Runners
    /// without this support safely fall back to the ordinary whole check.
    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &CheckRerun,
    ) -> Result<JobHandle, PortError> {
        let _ = first;
        self.start(key, spec)
    }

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

    /// Retry one durable delivery without posting it twice on a remote route.
    /// The positive store send ID is scoped to the immutable job key and must
    /// always name the same text. Local adapters retain ordinary send semantics.
    fn send_durable(
        &self,
        job: &JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        let _ = delivery;
        self.send(job, text)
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
