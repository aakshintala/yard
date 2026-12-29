//! The conductor: runs one ticket along the common path from claim to merge.
//!
//! There is no state file. Every pass reads the ticket's events and its PR and
//! works out where the ticket is ([`position`]), runs that step, appends what
//! happened and starts again.

mod adopt;
mod describe;
mod drive;
pub(crate) use crate::ticket_state::event;
pub mod event_read;
pub(crate) use crate::ticket_state::evidence;
mod fix_quotes;
mod hand_verdict;
pub(crate) use crate::ticket_state::measure;
mod path_filter;
pub use crate::ticket_state::pipeline;
pub mod pipeline_load;
pub(crate) use crate::ticket_state::position;
pub mod review_gate;
pub(crate) use crate::ticket_state::rounds;
pub mod settings;
pub mod split;
pub(crate) use crate::ticket_state::step;
pub(crate) use crate::ticket_state::supersede;
mod verdict;
mod workflow_edit;

#[cfg(test)]
pub(crate) mod settings_tests;

pub use adopt::adopt;
pub(crate) use drive::wait_since;
pub use drive::{
    Conductor, ConductorError, EXISTING_WORK_BRIEF, FIX_CI_BRIEF, HostFacts, MainSince, OtherHosts,
    Report, SLOT_KEPT_BRIEF, check_ci_ended_add, check_main_green_add, checks_queued,
    end_unwaited_ci, ends_by_form, ends_only_through_tool, is_reviewer, log_failures, main_since,
    run_outcome,
};
pub(crate) use drive::{ParkedJob, amendment_items, decision_amendment, overlap_open, parked_job};
pub use event::{
    CI_CANCELLED_FOR_FIX, CI_REQUEUED, Event, OverlapDone, TICKET_EVICTED, default_review_node,
    is_fix_first_note, names_decision,
};
pub use hand_verdict::{HandVerdict, hand_verdicts};
pub use measure::{Full, Measured, measure};
pub use pipeline::Pipeline;
pub use position::{Derived, Facts, MergeRepair, Position, Shape, place, position};
pub use rounds::{ALERT_AT, Limit, Rounds, STOP_AT};
pub use step::{Outcome, ParkReason, ParkReport, Step, Wait};
pub use supersede::LastReview;
pub use verdict::{
    identity as test_identity, is_stale_quarantine, is_target as is_main_fix_target, names_no_test,
};
pub use workflow_edit::{WorkflowChange, WorkflowEdits, refused_for_workflows, workflow_edits};
