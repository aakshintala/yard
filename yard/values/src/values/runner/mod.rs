//! Passive runner identities, shared JobKind classifications, model picks and result
//! records. Execution and slot acquisition stay in the port and service.

use super::ids::FindingId;
use serde::{Deserialize, Serialize};
use std::fmt;

mod model;
mod output;
pub use model::*;
pub use output::*;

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

/// The kinds that take a build slot: a check, which is a build (repos.md
/// section 3). A slot is a build, not a session: a build or fix job takes
/// one for each build it runs through `yard slot run`, not for its session,
/// and a diagnose, review or verify job takes none.
pub fn takes_a_slot(kind: JobKind) -> bool {
    matches!(kind, JobKind::Check)
}

/// The kinds that run a model session for a ticket, and so take a job slot
/// (worker.md section 6a). A check runs no model; a role's activation is
/// not a ticket's job and runs under its own limits, as do the helper jobs
/// it starts, which count against its role's day; the console's summary
/// is outside the cap too (D-340-1): the owner waits for it, it is short,
/// and its own daily cap bounds what it spends.
pub fn takes_a_job(kind: JobKind) -> bool {
    !matches!(kind, JobKind::Check | JobKind::Activation | JobKind::Helper)
}

/// Whether a `kind` job is a reviewer's: a review, a behaviour review or a
/// verify, which ends with its findings in its form.
pub fn is_reviewer(kind: JobKind) -> bool {
    matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify)
}

impl JobKind {
    /// Whether this job ends with reviewer findings.
    pub fn is_reviewer(self) -> bool {
        is_reviewer(self)
    }
    /// Whether this job itself takes a build slot.
    pub fn takes_a_slot(self) -> bool {
        takes_a_slot(self)
    }
    /// Whether this job counts against ticket model-session slots.
    pub fn takes_a_job(self) -> bool {
        takes_a_job(self)
    }
}

impl fmt::Display for JobKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f)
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
    pub main: super::ids::CommitSha,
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

/// Why a finding exists. Stored in `findings.cause`; NULL there, from a
/// finding recorded before the column, reads as [`Cause::Implementation`].
/// A review may give only [`Cause::REVIEW`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The change is wrong.
    #[default]
    Implementation,
    /// A fix round broke it.
    Regression,
    /// A scoped verify saw it on a line the ticket's branch adds or changes
    /// against its merge-base, outside the fix round's diff: a review miss,
    /// kept on the ticket for its next fix round (t-1034).
    Branch,
    /// The ticket or a design document does not settle it.
    SpecGap,
    /// The code is right; a test is missing or would pass on broken code.
    TestGap,
    /// The host or a tool failed, not the change.
    Environment,
    /// The defect predates the change.
    Older,
    /// The reviewer is wrong; a role settled it.
    Disputed,
}

impl Cause {
    /// The causes a review may give a finding.
    pub const REVIEW: [Cause; 3] = [Cause::Implementation, Cause::SpecGap, Cause::TestGap];
    /// The causes a verify may change a finding's cause to in its `causes`.
    /// It gives `older` by listing the finding in `preexisting`, and
    /// `regression` to each finding it adds.
    pub const VERIFY: [Cause; 4] = [
        Cause::Implementation,
        Cause::SpecGap,
        Cause::TestGap,
        Cause::Environment,
    ];
}

/// The causes a verify set, by finding id: what `verify.done` carries.
pub type Causes = std::collections::BTreeMap<FindingId, Cause>;

impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.serialize(f)
    }
}
