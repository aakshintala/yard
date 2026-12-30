//! Shared identities and passive records below storage and adapters.
//!
//! This group imports only itself and external libraries. Execution, configured
//! assembly and token fetching stay with their existing owners. Event payloads,
//! steps, pipeline schema/loading/validation, round rules and their passive
//! supporting records live here; configured pipeline selection, hint and
//! merge-measurement behaviour stays above this leaf.

pub mod authority;
pub mod clock;
pub mod constants;
pub mod git;
pub mod github;
pub mod ids;
pub mod job_key;
pub mod limits;
pub mod redact;
pub mod secret_removal;
pub mod tokens;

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
