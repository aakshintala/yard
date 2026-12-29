//! Shared identities and passive records below storage and adapters.
//!
//! This group imports only itself and external libraries. Execution, configured
//! assembly, event payloads and secret handling stay with their existing owners.

pub mod authority;
pub mod clock;
pub mod constants;
pub mod git;
pub mod github;
pub mod ids;
pub mod job_key;
pub mod limits;

pub mod port;
pub mod runner;
#[cfg(test)]
mod tests;
