//! Shared ticket event values. No persistence or execution dependencies.

use crate::types::{FindingId, TicketId, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    /// The Standards and Spec review.
    #[default]
    Code,
    Behaviour,
    /// The findings a scoped verify added: new defects the fix diff itself
    /// introduced.
    Verify,
    /// The review of how a merge of main that git does not reproduce was
    /// resolved (`merge.resolved`).
    Merge,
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
    pub(crate) const REVIEW: [Cause; 3] = [Cause::Implementation, Cause::SpecGap, Cause::TestGap];
    /// The causes a verify may change a finding's cause to in its `causes`.
    /// It gives `older` by listing the finding in `preexisting`, and
    /// `regression` to each finding it adds.
    pub(crate) const VERIFY: [Cause; 4] = [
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EventRow {
    /// The event's place in the record. Later events have higher numbers.
    pub seq: i64,
    pub ticket: TicketId,
    pub name: String,
    pub payload: Value,
    pub at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketKind {
    Task,
    /// The conductor diagnoses a bug before it builds.
    Bug,
    /// A scripted change across many files.
    Sweep,
}

/// The name admin's values are stored under.
pub(crate) const ADMIN: &str = "admin";

/// The events the conductor appends after each job's wip save (parks.md
/// section 3): `{commit, after_job}` or, for [`WIP_FAILED`], `{error,
/// after_job}`. After every job but a review, behaviour review or verify (whose
/// strays `worktree.reset` names instead; the stop and `blocked` parks
/// included) the conductor pushes the worktree to `refs/yard/wip/<branch>`: the
/// head when the worktree is clean, else one commit on the head holding its
/// tracked and untracked files (ignored ones left out), made through a temp
/// index so the worktree, its index and the branch do not move. Not `job`, so
/// no step takes it for a job's done record. Like `park.moved`, an annotation:
/// it neither breaks nor joins a no-progress run. With `kept` true, the
/// remote refused the push for a workflow edit and the commit is on yardd's
/// host only, under [`crate::ports::git::kept_ref`].
pub const WIP_SAVED: &str = "wip.saved";
/// The save after `after_job` failed with `error`: the job's result stands and
/// the ticket goes on. Only a lost claim on the append ends the pass.
/// `kept_error` says why yardd could not keep a refused save either.
pub const WIP_FAILED: &str = "wip.failed";

/// Appended by `yardd` when it deleted a build directory of an idle worktree,
/// keeping the worktree and branch, one record per directory (repos.md sections
/// 3 and 5): `bytes`; `why` (`closed`, `park` or `low disk`; a record from
/// before t-659 may say `parked a day`); `path` (the `park_clean` directory
/// deleted, relative to the worktree; null when the clear deleted none; absent
/// before t-659); `left` (how many listed paths the clear left whole; absent
/// when none). Like `park.moved`, an annotation: it neither breaks nor joins a
/// no-progress run.
pub const BUILD_CLEARED: &str = "build.cleared";

/// Appended by admission: `{host}` when an urgent ticket back from a
/// build-slot wait took a lane on `host` over the cap, `{host: null}` when it
/// next takes a lane without going over. The latest one says whose lane is
/// the one over a host's cap, across a restart (order.md section 4).
pub(crate) const LANE_OVER_CAP: &str = "lane.over_cap";

/// Whether `name` is a wip save's event.
pub fn is_wip(name: &str) -> bool {
    name == WIP_SAVED || name == WIP_FAILED
}

/// A job's receipt was written: `{job, repo, head}`.
pub const REVIEW_RECEIPT: &str = "review.receipt";
/// A `started` from the review worker wrote no receipt: `{id, key, why}`.
pub const REVIEW_RECEIPT_REFUSED: &str = "review.receipt_refused";
/// A pass that read its events before `trust-on` reached the status post or
/// the merge after it and did neither: `{ticket, about}`.
pub const REVIEW_PASS_FENCED: &str = "review.pass_fenced";
/// The newest `yard/review` on a head was posted under a lower counter than
/// the store's, so the reviews and verifies recorded on it before this
/// record do not count and are asked for again: `{commit, epoch}`.
pub const REVIEW_ASKED_AGAIN: &str = "review.asked_again";

/// Whether `name` is one of the notes receipts and the fence write.
pub fn is_review_note(name: &str) -> bool {
    [
        REVIEW_RECEIPT,
        REVIEW_RECEIPT_REFUSED,
        REVIEW_PASS_FENCED,
        REVIEW_ASKED_AGAIN,
    ]
    .contains(&name)
}

/// Appended by `yard ticket mark`: `{by, host}`, `host` null when cleared. It
/// set or cleared the ticket's `host:` mark, written on the ticket in the same
/// transaction (`docs/design/identities.md`, section 3). Not a conductor event;
/// like `ticket.fixes_main`, it annotates the record and is never its last
/// record.
pub const TICKET_MARKED: &str = "ticket.marked";
