//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2); the
//! fix, diagnosis, question pass and check repair ending through it too, a
//! `question` that parks for the role its kind names, and `blocked` raising
//! today's parks (P3). `verify_resume` holds the verify that resumes its
//! reviewer (t-1086).
//!
//! One test binary: `world.rs` holds the `World` fixture and the helpers
//! every area shares, `rest.rs` the tests (t-1131 splits it by area).
//!
//! Edit it for: a module of `yard job end` tests.

#[path = "../../src/testing/hermetic.rs"]
mod hermetic;
mod rest;
mod verify_resume;
mod world;
