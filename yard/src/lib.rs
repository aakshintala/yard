//! Yard: tickets, the conductor that runs one ticket from claim to merge, and
//! the ports it reaches the outside world through. `docs/contracts.md` is the
//! module map and the rules.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::todo,
        clippy::unimplemented
    )
)]
// Debug builds on a Linux test thread overflow on large frames (t-470); the
// threshold is `stack-size-threshold` in clippy.toml.
#![warn(clippy::large_stack_frames)]

pub mod accounts;
pub(crate) mod activations;
pub(crate) mod base_branch;
pub(crate) mod brief;
pub(crate) mod briefs;
pub mod cli;
pub mod conductor;
pub mod config;
pub(crate) mod cpu_time;
pub mod dispatcher;
pub(crate) mod export;
pub mod gauges;
pub(crate) mod import;
pub(crate) mod improve;
pub use yard_store::local_effects;
pub mod memory;
pub(crate) mod owner_availability;
pub mod pages;
pub mod ports;
pub(crate) mod push;
pub(crate) mod sends;
pub mod service;
pub(crate) mod session_age;
pub(crate) mod session_log;
pub mod settings;
pub(crate) mod skills;
pub(crate) mod standup;
pub(crate) mod status_note;
pub use config::store_inputs::StoreForms;
pub use settings::opening::StoreConfig;
pub use yard_store::store;
#[cfg(test)]
mod store_integration;
pub mod subjects;
pub(crate) mod sync;
pub mod templates;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod ticket_body;
mod ticket_state;
pub mod types;
pub(crate) mod update_helper;
pub mod values;
pub mod worker;
