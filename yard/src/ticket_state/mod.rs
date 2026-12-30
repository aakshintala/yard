//! Pure ticket event interpretation, shared by the store and conductor.
//!
//! Holds: facts and the rows a store keeps them as, supersede rules, pipeline/round selection and
//! their independent expectations. Event, step and passive supporting records
//! live in values; the former paths here re-export them. Configured park hints
//! and merge measurement stay here, outside the passive values leaf.
//! No storage, service, dispatcher or conductor execution dependencies.
//! Edit it for: interpreting the existing event record, not persisting state.

pub mod event;
pub mod evidence;
pub mod measure;
// Only the vector adapter is used outside tests: the store keeps its member
// rows through `position::kept`.
#[allow(dead_code)]
pub mod members;
pub mod pipeline;
pub mod position;
pub mod rounds;
pub mod step;
pub mod supersede;
pub mod values;

pub use event::{
    CI_CANCELLED_FOR_FIX, CI_CANCELLED_RERUN, CI_REQUEUED, Event, is_fix_first_note, names_decision,
};
pub use position::{Facts, Shape, place};
