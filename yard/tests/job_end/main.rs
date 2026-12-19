//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2); the
//! fix, diagnosis, question pass and check repair ending through it too, a
//! `question` that parks for the role its kind names, and `blocked` raising
//! today's parks (P3). `verify_resume` holds the verify that resumes its
//! reviewer (t-1086).
//!
//! One test binary: `world.rs` holds the `World` fixture and the helpers
//! every area shares; `build_end.rs` a build's end and its result form,
//! `retries.rs` the cut-short and no-result retries, and `rest.rs` the tests
//! not yet split by area (t-1131).
//!
//! Edit it for: a module of `yard job end` tests.

mod build_end;
#[path = "../../src/testing/hermetic.rs"]
mod hermetic;
mod rest;
mod retries;
mod world;
