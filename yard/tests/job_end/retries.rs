//! The retries of a job cut short or ending with no result
//! (`docs/design/pipeline.md`): one more turn after no result, one retry
//! after a cut, the two sharing one retry, and the retry of a `continue`
//! node resuming the lane's session when it can.
//!
//! Edit it for: a test of when a cut-short or no-result job is retried.

use yard::conductor::{Event, Outcome, ParkReason};
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::types::TicketId;

use super::world::*;

#[test]
fn a_denied_ending_parks_without_retry_but_a_recorded_form_wins() {
    let command = "'/usr/local/bin/yard' job end question --job 't-3-build-1-1' --form - <<'EOF'";
    let reason = "the reviewer refused the submission";
    let denied = || JobOutput::DeniedEnding {
        command: command.into(),
        reason: reason.into(),
        reading: None,
    };
    let world = World::new("denied-ending");
    let ticket = world.ticket();
    world
        .jobs
        .script(JobKind::Build, JobState::Succeeded, denied());
    let report = world.run(ticket);
    let Outcome::Park(park) = report.outcome else {
        panic!("expected park: {report:?}")
    };
    assert_eq!(park.reason, ParkReason::Denied);
    assert!(park.seen.contains(command), "{}", park.seen);
    assert!(park.seen.contains(reason), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 1);
    assert!(retries(&world, ticket).is_empty());

    let world = World::new("denied-then-recorded");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world
        .jobs
        .script(JobKind::Build, JobState::Succeeded, denied());
    world.ends_with(
        JobKind::Build,
        ticket,
        "done",
        done_form("- The fourth item."),
    );
    let report = world.run(ticket);
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 1);
}

#[test]
fn no_result_retry_does_not_unconditionally_require_retesting() {
    let world = World::new("noresult-retesting");
    let ticket = world.ticket();
    for _ in 0..2 {
        world.jobs.script_text(
            JobKind::Build,
            JobState::Succeeded,
            JobOutput::None,
            "Tests passed.\n",
        );
    }
    world.run(ticket);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    let retry = &builds[1].brief;
    assert!(
        !retry.contains(
            "Carry on from there. Run the tests in the foreground and wait for them to exit"
        ),
        "retry unconditionally asks for another test run: {retry}"
    );
}

#[test]
fn a_build_that_ends_with_no_result_gets_one_more_turn_then_fails() {
    let world = World::new("noresult");
    let ticket = world.ticket();
    for _ in 0..2 {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, ended, none, "I stopped.\n");
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert!(!builds[0].brief.contains("recorded no result"));
    // The second turn is a fresh job given the brief, what the first left
    // and the way to end.
    let second = &builds[1].brief;
    let initial = builds[0].brief.split("\n\n## Earlier work").next().unwrap();
    assert!(second.starts_with(initial), "{second}");
    assert!(second.contains("### questions (job"), "{second}");
    assert!(
        second.contains("The last turn recorded no result"),
        "{second}"
    );
    assert!(second.contains(" M src/lib.rs"), "{second}");
    assert!(second.contains("yard job end done"), "{second}");
    // sy#2471: the ask waits for the tests before the job ends.
    assert!(
        second.contains("run the tests in the foreground and wait for them to exit"),
        "{second}"
    );
    assert!(
        second.contains("Only after they have exited, end with `yard job end done`"),
        "{second}"
    );
    // The tests the first turn already passed are not run again.
    assert!(
        second.contains(
            "If the tests already passed on the work as it stands, do not run them again"
        ),
        "{second}"
    );
    assert!(
        second.contains("takes the job's key from `YARD_JOB`"),
        "{second}"
    );
}

/// D-642-1: a job that ends through `yard job end` and exits clean with no
/// form recorded is `no_result`, never done, whatever its text says: a
/// `STATUS: DONE` line is not its result.
#[test]
fn a_clean_exit_with_no_form_is_no_result_even_with_status_done_in_its_text() {
    let world = World::new("statusdone");
    let ticket = world.ticket();
    for _ in 0..2 {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, ended, none, "All done.\nSTATUS: DONE\n");
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    let rules: Vec<_> = retries(&world, ticket)
        .into_iter()
        .map(|(_, rule)| rule)
        .collect();
    assert_eq!(rules, ["no_result"]);
    assert!(world.named(ticket, "build.done").is_empty());
}

#[test]
fn a_build_that_ends_with_no_result_then_records_done_goes_on() {
    let world = World::new("secondturn");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    for _ in 0..2 {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, ended, none, "I stopped.\n");
    }
    // The first build records nothing; the second records `done`.
    world.jobs.on_start(JobKind::Build, |_| {});
    world.ends_with(
        JobKind::Build,
        ticket,
        "done",
        done_form("- The fourth item."),
    );

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 2);
}

/// The `job.retried` events on `ticket`: the job each names and its rule.
fn retries(world: &World, ticket: TicketId) -> Vec<(i64, String)> {
    world
        .store
        .events(ticket)
        .unwrap()
        .iter()
        .filter_map(|row| match Event::from_row(row).ok()? {
            Event::JobRetried { job, rule, .. } => Some((job.0, rule)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_build_cut_short_is_retried_once_then_a_second_cut_parks() {
    let world = World::new("cut");
    let ticket = world.ticket();
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_cut(JobKind::Build);

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("cut short"), "{}", park.seen);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    // The retry keeps the original input and question handoff, with what
    // the first left uncommitted between them.
    let initial = builds[0].brief.split("\n\n## Earlier work").next().unwrap();
    assert!(builds[1].brief.starts_with(initial), "{}", builds[1].brief);
    assert!(
        builds[1].brief.contains("### questions (job"),
        "{}",
        builds[1].brief
    );
    assert!(
        builds[1].brief.contains(" M src/lib.rs"),
        "{}",
        builds[1].brief
    );
    // One retry, logged with the first job's id.
    let first = world
        .store
        .jobs(ticket)
        .unwrap()
        .iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap()
        .id
        .0;
    assert_eq!(retries(&world, ticket), vec![(first, "cut".to_string())]);
}

#[test]
fn a_build_cut_short_then_done_goes_on() {
    let world = World::new("cutdone");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Done.\n",
    );
    world.jobs.on_start(JobKind::Build, |_| {});
    world.ends_with(
        JobKind::Build,
        ticket,
        "done",
        done_form("- The fourth item."),
    );

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 2);
}

#[test]
fn a_cut_after_a_no_result_retry_parks_the_retry_is_shared() {
    let world = World::new("cutshared");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "I stopped.\n",
    );
    world.jobs.script_cut(JobKind::Build);

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(world.started(JobKind::Build), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
    // The park names the sequence as it ran: no result first, then a cut.
    assert!(
        park.seen.contains("ended its turn with no result recorded")
            && park.seen.contains("(no_result)")
            && park.seen.contains("was cut short with no end recorded"),
        "{}",
        park.seen
    );
    assert!(!park.seen.contains("(cut)"), "{}", park.seen);
}

#[test]
fn a_no_result_after_a_cut_retry_parks_naming_the_cut_first() {
    let world = World::new("cutthennoresult");
    let ticket = world.ticket();
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "I stopped.\n",
    );

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert!(
        park.seen.contains("was cut short") && park.seen.contains("(cut)"),
        "{}",
        park.seen
    );
    assert!(park.seen.ends_with("failed too"), "{}", park.seen);
}

/// D-546-1 covers every supported model build: one on a runner whose jobs
/// do not end through `yard job end` is retried with the note about what the
/// first left uncommitted too, and the note tells it no way to end.
#[test]
fn a_build_cut_short_on_a_runner_without_the_tool_gets_the_uncommitted_note() {
    let world = World::new("cut-direct");
    let ticket = world.ticket();
    world.jobs.through_tool_for(&[JobKind::Questions]);
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_cut(JobKind::Build);

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    let initial = builds[0].brief.split("\n\n## Earlier work").next().unwrap();
    assert!(builds[1].brief.starts_with(initial));
    assert!(builds[1].brief.contains("### questions (job"));
    assert!(
        builds[1].brief.contains(" M src/lib.rs"),
        "{}",
        builds[1].brief
    );
    let note = builds[1].brief[initial.len()..]
        .split("\n\n## Earlier work")
        .next()
        .unwrap();
    assert!(!note.contains("yard job end"), "{note}");
}

/// t-1085: the retry of a cut job on a `continue` node resumes the lane's
/// session when the harness can resume it, and is sent only what is new, the
/// note about uncommitted work with it.
#[test]
fn a_fix_cut_short_is_retried_by_resuming_the_lane_session() {
    let world = World::new("lane-cut");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_cut(JobKind::Fix);
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    let rules: Vec<_> = retries(&world, ticket)
        .into_iter()
        .map(|(_, rule)| rule)
        .collect();
    assert_eq!(rules, ["cut"]);
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None), ("resumed".to_string(), None)]
    );
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    assert!(
        fixes.iter().all(|fix| fix.lane.resume.is_some()),
        "{fixes:?}"
    );
    let news = fixes[1].lane.news.as_deref().unwrap_or_default();
    assert!(news.contains("The last turn recorded no result"), "{news}");
    assert!(news.contains(" M src/lib.rs"), "{news}");
}

/// D-546-1, t-1085: a cut that left no session the harness can resume is
/// retried as a fresh job in a new session with the full brief, why `cut`.
#[test]
fn a_fix_cut_short_with_no_session_to_resume_starts_new() {
    let world = World::new("lane-cut-new");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.cuts_unresumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_cut(JobKind::Fix);
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("cut".to_string()))
        ]
    );
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    assert!(fixes[0].lane.resume.is_some());
    assert!(fixes[1].lane.resume.is_none() && fixes[1].lane.news.is_none());
    assert!(
        fixes[1]
            .brief
            .starts_with(fixes[0].brief.split("\n\n## Earlier work").next().unwrap())
    );
}

/// t-1085: a cut retry whose resume the runner refuses at launch (a remote
/// worker without the session) starts new, and the record says why `cut`.
#[test]
fn a_fix_cut_short_whose_resume_is_refused_at_launch_is_recorded_as_cut() {
    let world = World::new("lane-cut-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.refuse_resumes();
        world.jobs.script_cut(JobKind::Fix);
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    let picked = sessions_picked(&world, ticket, JobKind::Fix);
    assert_eq!(
        picked.last(),
        Some(&("new".to_string(), Some("cut".to_string()))),
        "{picked:?}"
    );
}

/// t-1080: the retry of a job that recorded no result: on a `continue` node
/// it resumes the lane's session, as any other author job does, and is sent
/// only what is new.
#[test]
fn a_fix_with_no_result_is_retried_by_resuming_the_lane_session() {
    let world = World::new("lane-noresult");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Fix, ended, none, "I stopped.\n");
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    let rules: Vec<_> = retries(&world, ticket)
        .into_iter()
        .map(|(_, rule)| rule)
        .collect();
    assert_eq!(rules, ["no_result"]);
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None), ("resumed".to_string(), None)]
    );
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    assert!(
        fixes.iter().all(|fix| fix.lane.resume.is_some()),
        "{fixes:?}"
    );
    let news = fixes[1].lane.news.as_deref().unwrap_or_default();
    // What is new carries the note the fresh retry's brief would.
    assert!(news.contains("The last turn recorded no result"), "{news}");
    assert!(news.contains(" M src/lib.rs"), "{news}");
    assert!(news.contains("yard job end done"), "{news}");
}

#[test]
fn a_failed_build_that_was_not_cut_is_not_retried() {
    let world = World::new("notcut");
    let ticket = world.ticket();
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, "boom\n");

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(world.started(JobKind::Build), 1);
    assert!(retries(&world, ticket).is_empty());
}

#[test]
fn a_build_that_ends_with_status_done_and_no_result_gets_one_more_turn() {
    let world = World::new("statusdone");
    let ticket = world.ticket();
    // The runner calls the job succeeded: its text ends `STATUS: DONE`.
    for _ in 0..2 {
        world.jobs.script_text(
            JobKind::Build,
            JobState::Succeeded,
            JobOutput::None,
            "Built it.\n\nSTATUS: DONE\n",
        );
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 2);
    assert_eq!(world.started(JobKind::Check), 0);
}

#[test]
fn a_build_whose_harness_failed_follows_the_failure_rules_not_the_extra_turn() {
    let world = World::new("harness");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Failed,
        JobOutput::None,
        "the backend errored\n",
    );

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(!park.seen.contains("no result recorded"), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 1);
}
