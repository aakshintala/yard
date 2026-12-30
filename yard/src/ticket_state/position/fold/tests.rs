//! Prefix equivalence prevents a resumed ticket from skipping work or a guard.
use super::*;
use crate::ports::git::Worktree;
use crate::ticket_state::event::OverlapDone;
use crate::types::{IssueNumber, JobId, PrNumber, ReviewId, TicketId};

fn worktree() -> Worktree {
    Worktree {
        path: "worktrees/t-1".into(),
        branch: "yard/t-1".into(),
    }
}
fn park() -> crate::ticket_state::step::ParkReport {
    crate::ticket_state::step::ParkReport {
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
            snapshot: Some(crate::ticket_state::event::MainRedSnapshot {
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
            run: crate::types::RunId(1),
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

// Deliberately exhaustive: adding an event requires extending this corpus.
fn covered(event: &Event) {
    match event {
        Event::Claimed { .. } => (),
        Event::QuestionsAsked { .. } => (),
        Event::QuestionsAnswered { .. } => (),
        Event::QuestionAnswered { .. } => (),
        Event::Diagnosed { .. } => (),
        Event::DiagnoseAgain { .. } => (),
        Event::CaptureFiled { .. } => (),
        Event::TicketReopened { .. } => (),
        Event::IssueReopened { .. } => (),
        Event::Built { .. } => (),
        Event::Planned { .. } => (),
        Event::PlanVerified { .. } => (),
        Event::Checked { .. } => (),
        Event::CheckFileSizeOnly { .. } => (),
        Event::CeilingsRaised { .. } => (),
        Event::CheckFailed { .. } => (),
        Event::CheckCompared { .. } => (),
        Event::CheckFixed { .. } => (),
        Event::CommandPassed { .. } => (),
        Event::CommandFailed { .. } => (),
        Event::TicketPlaced { .. } => (),
        Event::CheckLost { .. } => (),
        Event::CheckMergeRepairGranted { .. } => (),
        Event::CheckRepaired { .. } => (),
        Event::CheckDirect { .. } => (),
        Event::CheckToFix { .. } => (),
        Event::CheckRerunPassed { .. } => (),
        Event::CheckUnchanged { .. } => (),
        Event::CheckMainRed { .. } => (),
        Event::BuildMainRefreshed { .. } => (),
        Event::WorktreeMoved { .. } => (),
        Event::WorktreeRerooted { .. } => (),
        Event::Pushed { .. } => (),
        Event::PushRebuilt { .. } => (),
        Event::HeadAdopted { .. } => (),
        Event::PrOpened { .. } => (),
        Event::PrMarkedReady { .. } => (),
        Event::PrReadyRetry { .. } => (),
        Event::CiPassed { .. } => (),
        Event::RerunRequested { .. } => (),
        Event::CiFailed { .. } => (),
        Event::FlakeSuspected { .. } => (),
        Event::FlakeRerunUnavailable { .. } => (),
        Event::FlakeRerunAsked { .. } => (),
        Event::FixCiBlocked { .. } => (),
        Event::CiFixSent { .. } => (),
        Event::CiFailedSeen { .. } => (),
        Event::CiHistoryRead { .. } => (),
        Event::MainMerged { .. } => (),
        Event::WorkflowCheckCarried { .. } => (),
        Event::MergeRepairStarted { .. } => (),
        Event::MergeOverlapWait { .. } => (),
        Event::MergeOverlapDone { .. } => (),
        Event::MergeRepaired { .. } => (),
        Event::MergeResolved { .. } => (),
        Event::MigrationRenumbered { .. } => (),
        Event::MainMergedBeforeRerun { .. } => (),
        Event::FlakeSeen { .. } => (),
        Event::FlakeFiled { .. } => (),
        Event::HostFiled { .. } => (),
        Event::FindingFiled { .. } => (),
        Event::FindingDeferred { .. } => (),
        Event::VerifyFindingsKept { .. } => (),
        Event::SightingFiled { .. } => (),
        Event::Reviewed { .. } => (),
        Event::Fixed { .. } => (),
        Event::FindingEvidence { .. } => (),
        Event::FixEvidence { .. } => (),
        Event::PipelineSmell { .. } => (),
        Event::Verified { .. } => (),
        Event::FindingsSettled { .. } => (),
        Event::FindingsCauseSet { .. } => (),
        Event::Merged { .. } => (),
        Event::MergeSent { .. } => (),
        Event::MergeAnswered { .. } => (),
        Event::MergeHeadMoving { .. } => (),
        Event::MergeHeadMoved { .. } => (),
        Event::MergeRefused { .. } => (),
        Event::MergeCheckFailed { .. } => (),
        Event::CloseRequested { .. } => (),
        Event::TicketSplit { .. } => (),
        Event::TicketWhole { .. } => (),
        Event::PrClosed { .. } => (),
        Event::ResolutionNoted { .. } => (),
        Event::IssueClosed { .. } => (),
        Event::WorktreeRemoved { .. } => (),
        Event::CheckWorktreeMade { .. } => (),
        Event::HostCheckLost { .. } => (),
        Event::HostCheckCompleted { .. } => (),
        Event::HostCheckFailed { .. } => (),
        Event::CheckWorktreeRemoved { .. } => (),
        Event::SaveUnused { .. } => (),
        Event::BranchDeleted { .. } => (),
        Event::AfterMerge { .. } => (),
        Event::TierRaised { .. } => (),
        Event::SecondReviewDue { .. } => (),
        Event::SecondReviewApproved { .. } => (),
        Event::SecondReviewCarried { .. } => (),
        Event::JobRetried { .. } => (),
        Event::JobStarted { .. } => (),
        Event::CheckStarted { .. } => (),
        Event::MemberParked { .. } => (),
        Event::CheckSuperseded { .. } => (),
        Event::JobModelPicked { .. } => (),
        Event::JobStopped { .. } => (),
        Event::JobEnded { .. } => (),
        Event::CloseSaved { .. } => (),
        Event::CloseSavedDeleted { .. } => (),
        Event::RoundsAcknowledged { .. } => (),
        Event::Unparked { .. } => (),
        Event::Other { .. } => (),
        Event::Parked(_) | Event::Unknown => (),
    }
}

#[test]
fn every_event_advances_like_the_reference_after_every_prefix() {
    let events = corpus();
    for event in &events {
        covered(event);
    }
    // Both orderings, and each event in isolation, exercise resets as well as
    // accumulation. Existing round/guard tests also compare every prefix.
    Facts::fold(&events);
    let reversed: Vec<_> = events.iter().rev().cloned().collect();
    Facts::fold(&reversed);
    for event in events {
        Facts::fold(&[event]);
    }
}

#[test]
fn a_retained_state_keeps_park_context_and_the_external_review_epoch() {
    let events = [
        Event::Parked(park()),
        Event::Unknown,
        Event::QuestionAnswered {
            by: "role".into(),
            then: None,
        },
        Event::TicketReopened { by: "role".into() },
    ];
    let mut state = EventState::default();
    state.facts.review_epoch = 42;
    for (index, event) in events.iter().enumerate() {
        state.advance(event);
        assert_eq!(state.facts.review_epoch, 42);
        let mut visible = state.facts.clone();
        visible.review_epoch = 0;
        assert_eq!(visible, Facts::reference_fold(&events[..=index]));
    }
}
#[test]
fn legacy_rows_and_backwards_clocks_keep_prefix_state_and_bad_event_errors() {
    use crate::ticket_state::values::EventRow;
    use crate::types::Timestamp;
    let mut events = Vec::new();
    for (index, event) in corpus().into_iter().enumerate() {
        if matches!(event, Event::Unknown) {
            continue;
        }
        // to_row omits absent optional fields, as historical writers did.
        let (name, payload) = event.to_row().unwrap();
        let row = EventRow {
            seq: index as i64 + 1,
            ticket: TicketId(1),
            name,
            payload,
            at: Timestamp(1000 - index as i64),
        };
        events.push(Event::from_row(&row).unwrap());
    }
    Facts::fold(&events);
    let row = EventRow {
        seq: 1,
        ticket: TicketId(1),
        name: "build.done".into(),
        payload: serde_json::json!({"commit": "head"}),
        at: Timestamp(0),
    };
    assert_eq!(
        Event::from_row(&row).unwrap_err().to_string(),
        "missing field `job`"
    );
}
