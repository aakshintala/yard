//! Prefix equivalence prevents a resumed ticket from skipping work or a guard.
use super::*;
use corpus::{corpus, park};

mod corpus;
use crate::values::ids::TicketId;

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
    use crate::values::ids::Timestamp;
    use crate::values::ticket::EventRow;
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
