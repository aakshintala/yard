use super::*;
use crate::job_retries::{count, refused, retries};

#[test]
fn a_review_that_ends_failed_with_no_verdict_is_retried_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "turn outcome failed: the turn did not complete\nThe run ended without a verdict\n";
    world
        .jobs
        .script_text(JobKind::Review, JobState::Failed, JobOutput::None, text);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_review_that_ends_failed_with_no_verdict_twice_parks_naming_both_jobs() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "turn outcome failed: the turn did not complete\nThe run ended without a verdict.\n";
    for _ in 0..2 {
        world
            .jobs
            .script_text(JobKind::Review, JobState::Failed, JobOutput::None, text);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    let reviews: Vec<i64> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .map(|job| job.id.0)
        .collect();
    let [first, second] = reviews[..] else {
        panic!("expected two review jobs: {reviews:?}");
    };
    assert_eq!(
        report.seen,
        format!(
            "the review job failed with no verdict (job {first}), retried once (no_verdict), \
             and the retry (job {second}) failed too"
        )
    );
    let retries = retries(&world, ticket);
    assert_eq!(retries.len(), 1);
    assert_eq!(retries[0]["rule"], "no_verdict");
    assert_eq!(retries[0]["job"], first);
}

#[test]
fn a_build_that_ends_failed_with_no_verdict_parks_with_no_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "turn outcome failed: the turn did not complete\nThe run ended without a verdict.\n";
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, text);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(count(&world, JobKind::Build), 1);
    assert!(retries(&world, ticket).is_empty());
}

/// Both failed jobs are named whatever came first, and a startup retry
/// before them does not hide the shared one.
#[test]
fn a_no_verdict_after_a_startup_retry_still_parks_naming_both_jobs() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "turn outcome failed: the turn did not complete\nThe run ended without a verdict.\n";
    refused(&world, JobKind::Review);
    for _ in 0..2 {
        world
            .jobs
            .script_text(JobKind::Review, JobState::Failed, JobOutput::None, text);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    let ids: Vec<i64> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .map(|job| job.id.0)
        .collect();
    let [_, b, c] = ids[..] else {
        panic!("expected three review jobs: {ids:?}");
    };
    assert!(
        report.seen.contains(&format!("(job {b})")) && report.seen.contains(&format!("(job {c})")),
        "{}",
        report.seen
    );
    assert!(report.seen.contains("no_verdict"), "{}", report.seen);
}

/// The retry is shared with a cut.
#[test]
fn a_review_cut_then_no_verdict_parks_naming_both_jobs() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "turn outcome failed: the turn did not complete\nThe run ended without a verdict.\n";
    world.jobs.script_cut(JobKind::Review);
    world
        .jobs
        .script_text(JobKind::Review, JobState::Failed, JobOutput::None, text);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    let ids: Vec<i64> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .map(|job| job.id.0)
        .collect();
    let [a, b] = ids[..] else {
        panic!("expected two review jobs: {ids:?}");
    };
    assert!(
        report.seen.contains(&format!("(job {a})")) && report.seen.contains(&format!("(job {b})")),
        "{}",
        report.seen
    );
    assert_eq!(count(&world, JobKind::Review), 2);
}

/// Each reviewer kind is retried once, on the commit its first job ran on,
/// and a second no-verdict failure parks naming both jobs.
#[test]
fn each_reviewer_kind_is_retried_once_on_the_same_commit_and_parks_naming_both_jobs() {
    let text = "turn outcome failed: the turn did not complete\nThe run ended without a verdict.\n";
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        if kind == JobKind::Verify {
            let review = JobOutput::Review {
                blocks_main: Vec::new(),
                notes: Vec::new(),
                findings: vec![(
                    "The parser splits on every comma.".to_string(),
                    Cause::Implementation,
                )],
            };
            world
                .jobs
                .script(JobKind::Review, JobState::Succeeded, review);
        }
        for _ in 0..2 {
            world
                .jobs
                .script_text(kind, JobState::Failed, JobOutput::None, text);
        }

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("{kind}: expected a park");
        };

        assert_eq!(report.reason, ParkReason::JobFailed, "{kind}");
        let ids: Vec<i64> = world
            .store
            .jobs(ticket)
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == kind)
            .map(|job| job.id.0)
            .collect();
        let [first, second] = ids[..] else {
            panic!("{kind}: expected two jobs: {ids:?}");
        };
        assert!(
            report.seen.contains(&format!("(job {first})"))
                && report.seen.contains(&format!("(job {second})")),
            "{kind}: {}",
            report.seen
        );
        let retries = retries(&world, ticket);
        assert_eq!(retries.len(), 1, "{kind}: {retries:?}");
        assert_eq!(retries[0]["rule"], "no_verdict", "{kind}");
        assert_eq!(retries[0]["job"], first, "{kind}");
        // The retry ran on the commit the failed job ran on.
        let commits: Vec<_> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == kind)
            .map(|spec| spec.head)
            .collect();
        assert_eq!(commits.len(), 2, "{kind}");
        assert_eq!(commits[0], commits[1], "{kind}");
        assert!(commits[0].is_some(), "{kind}");
    }
}
