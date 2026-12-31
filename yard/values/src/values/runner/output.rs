//! Runner result wire values and pure interpretation.

use super::{Cause, FindingId};
use serde::{Deserialize, Serialize};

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

/// What came of stopping the session a lost job left behind
/// (`JobRunner::stop_session`).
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
    pub peak_mem_mb: Option<u32>,
    /// The same for a check's rerun and its base run, which are builds of
    /// their own in the check's slot.
    #[serde(default)]
    pub rerun_peak_mem_mb: Option<u32>,
    #[serde(default)]
    pub base_peak_mem_mb: Option<u32>,
    /// A check's own run, and its base run, in ms.
    #[serde(default)]
    pub run_ms: Option<u32>,
    #[serde(default)]
    pub base_ms: Option<u32>,
    /// A split check's test half (ci-throughput.md section 7, measure 7):
    /// the most memory its test job's process group held, MB, and the bytes
    /// of the test slot's checkout when the check's result was read, MB.
    #[serde(default)]
    pub test_peak_mem_mb: Option<u32>,
    #[serde(default)]
    pub test_disk_mb: Option<u32>,
}

// A cost is read from JSON, which has no NaN.
impl Eq for Usage {}

impl Usage {
    /// Where the cost came from, as the job's row keeps it in
    /// `cost_source`: `none` when there is no cost, so a job with no cost
    /// says so, `estimated` when the runner estimated it, `reported`
    /// otherwise.
    pub fn cost_source(&self) -> &'static str {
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
/// `confirmed`, `not_found` or `unreproduced`, and each field the verdict has none of is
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
    /// The cause was found by reading the code and no attempt made it fail:
    /// what is wrong and where, why that line gives the reported behaviour,
    /// and each attempt to reproduce it. `tried` is never empty.
    Unreproduced {
        cause: String,
        file: String,
        line: u64,
        explains: String,
        tried: Vec<String>,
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
            exit: crate::values::constants::LOST.to_string(),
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
