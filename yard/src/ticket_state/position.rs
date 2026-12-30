//! Compatibility path for pure ticket placement and folded history in values.

pub use crate::values::position::*;
#[cfg(test)]
use crate::values::{
    event::Event,
    github::{CheckState, PrRead, PrSnapshot, PrState, RunAttempt},
    ids::{CommitSha, FindingId},
    limits::Limits,
    pipeline::{Brief, NodeType},
    rounds::Rounds,
    step::{ParkReason, ParkReport, Step, Wait},
    ticket::TicketKind,
};

#[cfg(test)]
#[path = "../../values/src/values/position/fold/tests/corpus.rs"]
mod corpus;
#[cfg(test)]
pub(crate) use corpus::corpus;
#[cfg(test)]
mod tests;
