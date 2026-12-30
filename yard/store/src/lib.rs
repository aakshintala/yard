//! Storage and local observations, independent of application configuration.
//! SQL, atomic checks and migrations belong in store; configured assembly stays in yard.

#![cfg_attr(
    not(any(test, feature = "test-support")),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::todo,
        clippy::unimplemented
    )
)]
#![warn(clippy::large_stack_frames)]

pub use yard_values as values;
pub mod local_effects;
pub mod store;
