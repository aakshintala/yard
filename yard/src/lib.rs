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

pub mod accounts;
pub mod activations;
pub mod brief;
pub mod cli;
pub mod conductor;
pub mod config;
pub mod dispatcher;
pub mod export;
pub mod gauges;
pub mod import;
pub mod improve;
pub mod ports;
pub mod push;
pub mod sends;
pub mod service;
pub mod session_log;
pub mod standup;
pub mod store;
pub mod summaries;
pub mod sync;
#[cfg(test)]
pub(crate) mod testing;
pub mod types;
pub mod worker;
