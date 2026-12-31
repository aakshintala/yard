//! The traits the conductor and the store reach the outside world through.
//!
//! Each port is a directory. Its `mod.rs` holds the trait and re-exports
//! shared passive records from `values`: edit the defining values module for
//! a record change, update the trait, fake and adapter in the same PR, and
//! preserve the old paths. `live.rs` holds the real adapter, `fake.rs` the
//! fake for tests, and `remote.rs` the adapter over a worker's connection:
//! each is edited by the ticket that builds that adapter.

pub mod clock;
pub mod git;
pub mod github;
pub mod job_runner;
pub mod network;
pub mod redact;
pub mod rental;

pub use crate::values::port::{HeldBy, PortError};
