//! Pure ticket event interpretation, shared by the store and conductor.
//!
//! Holds: compatibility paths for full-history facts and the rows a store keeps
//! them as, supersede rules and history walking, whose definitions live together
//! in values. Pipeline schema/loading and round rules live in values; former
//! paths re-export them. Event, step and passive supporting records
//! live in values; the former paths here re-export them. Pure park hint matching
//! lives there too; configured merge measurement stays outside the values leaf.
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

#[allow(unused_imports)]
pub use event::{
    CI_CANCELLED_FOR_FIX, CI_CANCELLED_RERUN, CI_REQUEUED, Event, is_fix_first_note, names_decision,
};
#[allow(unused_imports)] // Compatibility paths for callers moving to values.
pub use position::{Facts, Shape, place};
