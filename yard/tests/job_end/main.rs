//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2); the
//! fix, diagnosis, question pass and check repair ending through it too, a
//! `question` that parks for the role its kind names, and `blocked` raising
//! today's parks (P3); and the lane sessions the author and reviewer jobs
//! resume (section 4).
//!
//! One test binary, one module per area: `world.rs` holds the `World`
//! fixture and the helpers every area shares; `build_end.rs` a build's end
//! and its result form, `retries.rs` the cut-short and no-result retries,
//! `reviewers.rs` how a reviewer ends, `fix_end.rs` a fix's and a check
//! repair's form, `diagnosis.rs` a diagnosis, a question and `blocked`,
//! `fix_resume.rs` when an author job resumes the lane's session,
//! `session_refusals.rs` a refused resume and a session reset, and
//! `verify_resume.rs` the verify that resumes its reviewer (t-1086, t-1131).
//!
//! Edit it for: a module of `yard job end` tests.

mod build_end;
mod diagnosis;
mod fix_end;
mod fix_resume;
#[path = "../../src/testing/hermetic.rs"]
mod hermetic;
mod retries;
mod reviewers;
mod session_refusals;
#[path = "../support/team.rs"]
mod team;
mod verify_resume;
mod world;
