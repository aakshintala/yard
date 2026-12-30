//! Shared values and pure ticket-history interpretation below storage and adapters.
//!
//! This group imports only itself and external libraries. Execution, configured
//! assembly and token fetching stay with their existing owners. Event payloads,
//! steps, pipeline schema/loading/validation, round rules and their passive
//! supporting records live here, together with event decoding, Facts/fold,
//! placement, pipeline walking, membership, review supersession, canonical
//! failure identity and workflow assessment. Inputs are
//! values, never a Store, Config or callback into execution. Configured pipeline
//! selection, hint and merge-measurement behaviour stays above this leaf.

pub mod admission;
pub mod admission_history;
pub mod authority;
pub mod check_report;
pub mod clock;
pub mod constants;
pub mod decision;
pub mod environment_hint;
pub mod failure_identity;
pub mod git;
pub mod github;
pub mod host_names;
pub mod ids;
pub mod job_key;
pub mod limits;
pub mod markdown;
pub mod position_labels;
pub mod quota;
pub mod redact;
pub mod scans;
pub mod secret_removal;
pub mod text;
pub mod ticket_body;
pub mod tokens;
pub mod workflow_edit;

pub mod event;
pub mod evidence;
pub mod merge_measure;
pub mod pipeline;
pub mod pipeline_load;
pub mod port;
pub mod rounds;
pub mod runner;
pub mod step;
#[cfg(test)]
mod tests;
pub mod ticket;

pub mod members;
mod pipeline_history;
pub mod position;
pub mod supersede;

pub use event::{
    CI_CANCELLED_FOR_FIX, CI_CANCELLED_RERUN, CI_REQUEUED, Event, is_fix_first_note, names_decision,
};
pub use position::{Facts, Shape, place};

pub mod routing;
