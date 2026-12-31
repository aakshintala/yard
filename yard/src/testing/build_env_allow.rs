//! Compatibility source path for the shared build-environment rule.
#[path = "../../store/src/testing/build_env_allow.rs"]
mod shared;
pub(crate) use shared::*;
