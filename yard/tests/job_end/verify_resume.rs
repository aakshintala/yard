//! A verify after a fix resumes the reviewer that raised the findings, within
//! the limits of `docs/design/pipeline.md` section 4, "Reviewers" (t-1086):
//! a small fix in the findings' files resumes it, a fix over 200 lines or one
//! touching another file is verified fresh.

use yard::ports::job_runner::{JobHandle, JobKind, JobSpec};
use yard::types::TicketId;

use crate::rest::{build_then_fix, sessions_picked};
use crate::world::*;

/// A world whose reviews and verifies run on one model, so the session-age
/// rule allows the resume, with the fix's diff since the reviewed head
/// `fix`.
fn verify_world(name: &str, fix: &[(&str, u32, u32)]) -> (World, TicketId) {
    let world = World::new(name);
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        world.jobs.use_model(kind, "example/r-1", "r");
    }
    world.git.set_lines_between(fix);
    build_then_fix(&world, ticket);
    (world, ticket)
}

/// The verify's resume, if it had one: the job it went on from and its spec.
fn verify_resume(world: &World) -> Option<(JobHandle, JobSpec)> {
    let resumed = world.jobs.resumed();
    let specs = world.jobs.resumed_specs();
    resumed
        .into_iter()
        .zip(specs)
        .find(|(_, spec)| spec.kind == JobKind::Verify)
        .map(|((from, _), spec)| (from, spec))
}

#[test]
fn a_fifty_line_fix_in_the_findings_files_resumes_the_reviewer() {
    let (world, ticket) = verify_world("verify-resume", &[("src/widget.rs", 30, 20)]);

    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Verify),
        [("resumed".to_string(), None)]
    );
    let review = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Review)
        .unwrap();
    let (from, spec) = verify_resume(&world).expect("the verify resumed");
    assert_eq!(Some(from.0.as_str()), review.handle.as_deref());
    assert_eq!(spec.lane.resume.as_deref(), review.handle.as_deref());
    let news = spec.lane.news.as_deref().unwrap();
    assert!(
        news.contains("review this diff itself for new problems"),
        "{news}"
    );
    assert!(news.contains("## Fix diff"), "{news}");
    // A verify is not the lane's author session.
    let fix = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Fix)
        .unwrap();
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, fix.handle);
}

#[test]
fn a_fix_of_two_hundred_and_fifty_lines_is_verified_fresh() {
    let (world, ticket) = verify_world("verify-big", &[("src/widget.rs", 200, 50)]);

    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Verify),
        [("fresh".to_string(), Some("fix_size".to_string()))]
    );
    assert!(verify_resume(&world).is_none());
}

#[test]
fn a_fix_touching_a_file_no_finding_names_is_verified_fresh() {
    let (world, ticket) = verify_world(
        "verify-other",
        &[("src/widget.rs", 10, 2), ("src/other.rs", 3, 0)],
    );

    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Verify),
        [("fresh".to_string(), Some("fix_files".to_string()))]
    );
    assert!(verify_resume(&world).is_none());
}
