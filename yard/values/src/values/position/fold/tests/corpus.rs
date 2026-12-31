//! One event of every kind, for tests of this crate and of the application,
//! which includes this file: so every path here starts at `crate::values`.

use crate::values::event::{Event, OverlapDone};
use crate::values::git::Worktree;
use crate::values::ids::{
    CommitSha, FindingId, IssueNumber, JobId, PrNumber, ReviewId, TicketId, Tier,
};
use crate::values::runner::JobKind;
use crate::values::step::{ParkReason, Step};
use crate::values::ticket::{Cause, ReviewKind};

fn worktree() -> Worktree {
    Worktree {
        path: "worktrees/t-1".into(),
        branch: "yard/t-1".into(),
    }
}
pub(super) fn park() -> crate::values::step::ParkReport {
    crate::values::step::ParkReport {
        step: Step::Build,
        reason: ParkReason::Question,
        seen: "question".into(),
        logs: Vec::new(),
    }
}

pub(crate) fn corpus() -> Vec<Event> {
    vec![
        Event::Claimed {
            holder: "sample".into(),
            worktree: worktree(),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Default::default(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::QuestionsAnswered {
            by: "sample".into(),
        },
        Event::QuestionAnswered {
            by: "sample".into(),
            then: None,
        },
        Event::Diagnosed {
            job: JobId(1),
            report: "sample".into(),
            verdict: None,
            host_refused: None,
            node: None,
        },
        Event::DiagnoseAgain {
            by: "sample".into(),
        },
        Event::CaptureFiled {
            capture: TicketId(1),
            by: "sample".into(),
        },
        Event::TicketReopened {
            by: "sample".into(),
        },
        Event::IssueReopened {
            issue: IssueNumber(1),
        },
        Event::Built {
            job: JobId(1),
            commit: CommitSha("head".into()),
            node: None,
        },
        Event::Planned {
            job: JobId(1),
            plan: "sample".into(),
            node: None,
        },
        Event::PlanVerified {
            job: JobId(1),
            findings: Default::default(),
            node: None,
        },
        Event::Checked {
            job: JobId(1),
            commit: CommitSha("head".into()),
            receipt: None,
        },
        Event::CheckFileSizeOnly {
            job: JobId(1),
            commit: CommitSha("head".into()),
        },
        Event::CeilingsRaised {
            job: JobId(1),
            from: CommitSha("head".into()),
            commit: CommitSha("head".into()),
        },
        Event::CheckFailed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            tests: Default::default(),
            running: None,
            log: "sample".into(),
            named: false,
        },
        Event::CheckCompared {
            job: JobId(1),
            commit: CommitSha("head".into()),
            failures: Default::default(),
            exit: "sample".into(),
            failed_on_base: Default::default(),
            base_timed_out: false,
            mains: false,
        },
        Event::CheckFixed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            report: None,
            node: None,
        },
        Event::CommandPassed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            node: "sample".into(),
            receipt: None,
        },
        Event::CommandFailed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            node: "sample".into(),
            files: Default::default(),
            log: "sample".into(),
        },
        Event::TicketPlaced {
            node: "sample".into(),
            by: "sample".into(),
            decision: "sample".into(),
            after_job: None,
        },
        Event::CheckLost {
            job: JobId(1),
            commit: CommitSha("head".into()),
            token_lost: false,
        },
        Event::CheckMergeRepairGranted {
            commit: CommitSha("head".into()),
        },
        Event::CheckRepaired {
            job: JobId(1),
            commit: CommitSha("head".into()),
            node: None,
        },
        Event::CheckDirect { job: JobId(1) },
        Event::CheckToFix { job: JobId(1) },
        Event::CheckRerunPassed {
            job: JobId(1),
            commit: CommitSha("head".into()),
        },
        Event::CheckUnchanged {
            job: JobId(1),
            commit: CommitSha("head".into()),
        },
        Event::CheckMainRed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            what: "sample".into(),
            tests: Default::default(),
            checks: Default::default(),
            snapshot: Some(crate::values::event::MainRedSnapshot {
                head: Some(CommitSha("main-head".into())),
                green: false,
                runs: Vec::new(),
            }),
        },
        Event::BuildMainRefreshed {
            commit: CommitSha("head".into()),
        },
        Event::WorktreeMoved {
            commit: CommitSha("head".into()),
        },
        Event::WorktreeRerooted {
            from: "worktrees/t-1".into(),
            worktree: worktree(),
            commit: CommitSha("head".into()),
        },
        Event::Pushed {
            commit: CommitSha("head".into()),
        },
        Event::PushRebuilt {
            replaced: CommitSha("head".into()),
            remote: CommitSha("head".into()),
            commit: CommitSha("head".into()),
        },
        Event::HeadAdopted {
            from: CommitSha("head".into()),
            commit: CommitSha("head".into()),
            by: "sample".into(),
            note: "sample".into(),
            rewritten: false,
            abandoned: None,
        },
        Event::PrOpened { pr: PrNumber(1) },
        Event::PrMarkedReady { pr: PrNumber(1) },
        Event::PrReadyRetry {
            pr: PrNumber(1),
            message: "sample".into(),
        },
        Event::CiPassed {
            commit: CommitSha("head".into()),
            checks: Vec::new(),
        },
        Event::RerunRequested {
            commit: CommitSha("head".into()),
            tests: Default::default(),
            checks: Default::default(),
            runs: Default::default(),
        },
        Event::CiFailed {
            commit: CommitSha("head".into()),
            checks: Default::default(),
            rerun_failed: false,
            new: Default::default(),
            jobs: Default::default(),
            build_failed: Default::default(),
            tests: Default::default(),
        },
        Event::FlakeSuspected {
            job: JobId(1),
            commit: CommitSha("head".into()),
            what: "sample".into(),
        },
        Event::FlakeRerunUnavailable {
            commit: CommitSha("head".into()),
        },
        Event::FlakeRerunAsked {
            commit: CommitSha("head".into()),
            declined: false,
            requested: Default::default(),
        },
        Event::FixCiBlocked {
            job: JobId(1),
            kind: "sample".into(),
        },
        Event::CiFixSent {
            commit: CommitSha("head".into()),
            checks: Default::default(),
            tests: Default::default(),
            no_log: Default::default(),
            refused: None,
        },
        Event::CiFailedSeen {
            commit: CommitSha("head".into()),
            tests: Default::default(),
        },
        Event::CiHistoryRead {
            commit: CommitSha("head".into()),
            count: 1,
            run: crate::values::ids::RunId(1),
        },
        Event::MainMerged {
            commit: CommitSha("head".into()),
            carried: false,
        },
        Event::WorkflowCheckCarried {
            before: CommitSha("head".into()),
            commit: CommitSha("head".into()),
        },
        Event::MergeRepairStarted {
            main: CommitSha("head".into()),
            files: Default::default(),
            after_job: None,
            failed: Default::default(),
            check_failed: Default::default(),
        },
        Event::MergeOverlapWait {
            behind: TicketId(1),
            files: Default::default(),
        },
        Event::MergeOverlapDone {
            reason: OverlapDone::Merged,
        },
        Event::MergeRepaired {
            job: JobId(1),
            commit: CommitSha("head".into()),
            main: CommitSha("head".into()),
            files: Default::default(),
        },
        Event::MergeResolved {
            commit: CommitSha("head".into()),
            conflicted: Default::default(),
            differs: Default::default(),
            added: 1,
            dropped: 1,
            full: None,
            skipped: None,
            merge_commit: None,
            follow_ups: Default::default(),
        },
        Event::MigrationRenumbered {
            commit: CommitSha("head".into()),
            from: "sample".into(),
            to: "sample".into(),
            files: Default::default(),
        },
        Event::MainMergedBeforeRerun {
            commit: CommitSha("head".into()),
            failed: Default::default(),
            check_failed: Default::default(),
            carried: false,
        },
        Event::FlakeSeen {
            test: "sample".into(),
            commit: CommitSha("head".into()),
            host: "sample".into(),
            source: "sample".into(),
            job: None,
        },
        Event::FlakeFiled {
            test: "sample".into(),
            ticket: TicketId(1),
        },
        Event::HostFiled {
            test: "sample".into(),
            ticket: TicketId(1),
        },
        Event::FindingFiled {
            finding: FindingId(1),
            ticket: TicketId(1),
        },
        Event::FindingDeferred {
            finding: FindingId(1),
            ticket: TicketId(1),
        },
        Event::VerifyFindingsKept {
            job: JobId(1),
            commit: CommitSha("head".into()),
            findings: Default::default(),
            node: None,
        },
        Event::SightingFiled {
            text: "sample".into(),
            ticket: TicketId(1),
        },
        Event::Reviewed {
            job: JobId(1),
            review: ReviewId(1),
            commit: CommitSha("head".into()),
            findings: Default::default(),
            kind: ReviewKind::Code,
            causes: Default::default(),
            node: None,
        },
        Event::Fixed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            round: 1,
            report: None,
            findings: Default::default(),
            unclaimed: Default::default(),
            evidence_notes: Default::default(),
            claims: Default::default(),
            node: None,
        },
        Event::FindingEvidence {
            job: JobId(1),
            finding: FindingId(1),
            text: "sample".into(),
        },
        Event::FixEvidence {
            job: JobId(1),
            text: "sample".into(),
        },
        Event::PipelineSmell {
            job: JobId(1),
            finding: FindingId(1),
            smell: "sample".into(),
            line: "sample".into(),
            why: "sample".into(),
        },
        Event::Verified {
            job: JobId(1),
            commit: CommitSha("head".into()),
            open: Default::default(),
            surveyor: Default::default(),
            causes: Default::default(),
            reading: None,
            unquoted: Default::default(),
            failed: Default::default(),
            refused: Default::default(),
            unsent: Default::default(),
            node: None,
            warning: None,
        },
        Event::FindingsSettled {
            findings: Default::default(),
            by: "sample".into(),
            cause: None,
            ruling: None,
        },
        Event::FindingsCauseSet {
            findings: Default::default(),
            cause: Cause::SpecGap,
            by: "sample".into(),
            ruling: "sample".into(),
        },
        Event::Merged {
            pr: PrNumber(1),
            commit: CommitSha("head".into()),
        },
        Event::MergeSent {
            pr: PrNumber(1),
            head: CommitSha("head".into()),
        },
        Event::MergeAnswered {
            pr: PrNumber(1),
            head: CommitSha("head".into()),
        },
        Event::MergeHeadMoving {
            pr: PrNumber(1),
            head: CommitSha("head".into()),
        },
        Event::MergeHeadMoved {
            pr: PrNumber(1),
            from: CommitSha("head".into()),
            commit: CommitSha("head".into()),
        },
        Event::MergeRefused {
            commit: CommitSha("head".into()),
            message: "sample".into(),
            count: 1,
        },
        Event::MergeCheckFailed {
            commit: CommitSha("head".into()),
            base: None,
            output: "sample".into(),
        },
        Event::CloseRequested {
            reason: "sample".into(),
            by: "sample".into(),
        },
        Event::TicketSplit {
            parent: TicketId(1),
            slices: Default::default(),
            estimate: 1,
        },
        Event::TicketWhole {
            by: "sample".into(),
            ruling: "sample".into(),
        },
        Event::PrClosed { pr: PrNumber(1) },
        Event::ResolutionNoted {
            issue: IssueNumber(1),
        },
        Event::IssueClosed {
            issue: IssueNumber(1),
        },
        Event::WorktreeRemoved {
            path: "worktrees/t-1".into(),
        },
        Event::CheckWorktreeMade {
            host: "sample".into(),
        },
        Event::HostCheckLost {
            step: Step::Build,
            commit: CommitSha("head".into()),
            host: "sample".into(),
            job: None,
        },
        Event::HostCheckCompleted {
            step: Step::Build,
            host: "sample".into(),
        },
        Event::HostCheckFailed {
            job: JobId(1),
            commit: CommitSha("head".into()),
            check: "sample".into(),
            host: "sample".into(),
        },
        Event::CheckWorktreeRemoved {
            host: "sample".into(),
        },
        Event::SaveUnused {
            commit: CommitSha("head".into()),
        },
        Event::BranchDeleted {
            branch: "sample".into(),
        },
        Event::AfterMerge {
            unblocked: Default::default(),
        },
        Event::TierRaised {
            to: Tier::Normal,
            paths: Default::default(),
        },
        Event::SecondReviewDue {
            head: CommitSha("head".into()),
            paths: Default::default(),
            check: Default::default(),
            role: "sample".into(),
        },
        Event::SecondReviewApproved {
            role: "sample".into(),
            head: CommitSha("head".into()),
        },
        Event::SecondReviewCarried {
            role: "sample".into(),
            from: CommitSha("head".into()),
            to: CommitSha("head".into()),
        },
        Event::JobRetried {
            job: JobId(1),
            kind: JobKind::Build,
            rule: "sample".into(),
            commit: None,
            may_still_run: None,
            model: None,
            text: None,
            next: None,
        },
        Event::JobStarted {
            job: JobId(1),
            revision: 1,
        },
        Event::CheckStarted {
            job: JobId(1),
            slot: 1,
        },
        Event::MemberParked {
            member: "sample".into(),
            head: CommitSha("head".into()),
            park: park(),
        },
        Event::CheckSuperseded { job: JobId(1) },
        Event::JobModelPicked {
            job: JobId(1),
            model: "sample".into(),
            provider: "sample".into(),
            skipped: Default::default(),
            revision: None,
            list: Default::default(),
            paces: Default::default(),
            session: None,
            why: None,
            chosen_by: None,
            author_family: false,
        },
        Event::JobStopped {
            job: JobId(1),
            by: "sample".into(),
            why: None,
            head: None,
            uncommitted: Default::default(),
        },
        Event::JobEnded {
            job: JobId(1),
            outcome: "sample".into(),
            handoff: 1,
        },
        Event::CloseSaved {
            reference: "sample".into(),
            commit: CommitSha("head".into()),
        },
        Event::CloseSavedDeleted {
            reference: "sample".into(),
        },
        Event::RoundsAcknowledged {
            by: "sample".into(),
        },
        Event::Unparked {
            by: "sample".into(),
            ruling: None,
            findings: Default::default(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        },
        Event::Other {
            name: "sample".into(),
            payload: serde_json::json!({}),
        },
        Event::Parked(park()),
        Event::Unknown,
    ]
}
