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
pub mod activations;
pub mod base_branch;
pub mod brief;
pub mod briefs;
pub mod cli;
pub mod conductor;
pub mod config;
pub mod cpu_time;
pub mod dispatcher;
pub mod export;
pub mod gauges;
pub mod import;
pub mod improve;
pub mod memory;
pub mod ports;
pub mod push;
pub mod sends;
pub mod service;
pub mod session_age;
pub mod session_log;
pub mod settings;
pub mod standup;
pub mod status_note;
pub mod store;
pub mod subjects;
pub mod summaries;
pub mod sync;
pub mod templates;
#[cfg(test)]
pub(crate) mod testing;
pub mod ticket_body;
pub mod types;
pub mod update_helper;
pub mod worker;
