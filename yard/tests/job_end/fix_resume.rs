//! The lane's author session (`docs/design/pipeline.md`, section 4): a fix
//! after a build resumes the build's session, the question pass and the
//! build share one, and a fix starts new with a handoff when the model, the
//! session's age and size, the harness or the worktree say so; a failed
//! check resumes the author (section 5).
//!
//! Edit it for: a test of when an author job resumes the lane's session.

use std::time::Duration;

use serde_json::json;
use yard::conductor::{Event, Outcome, ParkReason};
use yard::ports::job_runner::{JobKind, JobOutput, JobState, Usage};
use yard::store::TicketKind;
use yard::types::TicketId;

use super::world::*;

#[test]
fn edited_during_questions_runs_questions_again_before_build() {
    use yard::StoreConfig;
    let world = World::new("questions-edited");
    let ticket = world.ticket_of(TicketKind::Task);
    let open = world.opener();
    world.jobs.on_start(JobKind::Questions, move |key| {
        let store = open();
        let at = store.ticket(ticket).unwrap().revision;
        store
            .edit_ticket(
                ticket,
                &yard::store::TicketEdit {
                    at: Some(at),
                    title: None,
                    body: Some("The edited ticket"),
                    by: "owner",
                    running: true,
                },
            )
            .unwrap();
        store
            .end_job_with_form(
                ticket,
                Some(key),
                key,
                "done",
                &json!({"questions": [], "estimate": 100}).to_string(),
            )
            .unwrap();
    });
    world.no_questions(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Done."));
    world.reviews_approve(ticket);
    let _ = world.run(ticket);
    assert_eq!(world.store.ticket(ticket).unwrap().revision, 2);
    assert_eq!(
        world.started(JobKind::Build),
        1,
        "the build ran on the edited ticket"
    );
    assert_eq!(
        world.started(JobKind::Questions),
        2,
        "the edited text must be questioned before build"
    );
    let specs = world.jobs.started();
    let second = specs
        .iter()
        .filter(|spec| spec.kind == JobKind::Questions)
        .nth(1)
        .unwrap();
    assert_eq!(second.revision, 2);
    assert!(
        second.brief.contains("The edited ticket"),
        "{}",
        second.brief
    );
}

/// An obsolete question must not park the ticket or leave a misleading note.
#[test]
fn edited_questions_cannot_park_or_report_a_missing_description() {
    use yard::StoreConfig;
    let world = World::new("questions-edited-asked");
    let ticket = world.ticket_of(TicketKind::Task);
    let open = world.opener();
    world.jobs.on_start(JobKind::Questions, move |key| {
        let store = open();
        let at = store.ticket(ticket).unwrap().revision;
        store
            .edit_ticket(
                ticket,
                &yard::store::TicketEdit {
                    at: Some(at),
                    title: Some("A revised title"),
                    body: None,
                    by: "owner",
                    running: false,
                },
            )
            .unwrap();
        store.end_job_with_form(ticket, Some(key), key, "done", &json!({
            "questions": ["An obsolete question?"], "description": "problem", "estimate": 100
        }).to_string()).unwrap();
    });
    let open = world.opener();
    world.jobs.on_start(JobKind::Questions, move |key| {
        let store = open();
        let at = store.ticket(ticket).unwrap().revision;
        store
            .edit_ticket(
                ticket,
                &yard::store::TicketEdit {
                    at: Some(at),
                    title: None,
                    body: Some("A second revision of the body"),
                    by: "owner",
                    running: false,
                },
            )
            .unwrap();
        store
            .end_job_with_form(
                ticket,
                Some(key),
                key,
                "done",
                &json!({
                    "questions": [], "estimate": 100
                })
                .to_string(),
            )
            .unwrap();
    });
    let open = world.opener();
    world.jobs.on_start(JobKind::Questions, move |key| {
        let store = open();
        store.label(ticket, "updated", false).unwrap();
        store
            .end_job_with_form(
                ticket,
                Some(key),
                key,
                "done",
                &json!({
                    "questions": [], "estimate": 100
                })
                .to_string(),
            )
            .unwrap();
    });
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Done."));
    world.reviews_approve(ticket);
    let report = world.run(ticket);
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Questions), 3);
    let done = world.named(ticket, "questions.done");
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0]["questions"], json!([]));
    assert!(world.named(ticket, "parked").is_empty());
}

/// The harness session each job of `ticket` reported, with its kind.
fn job_sessions(world: &World, ticket: TicketId) -> Vec<(JobKind, String)> {
    world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter_map(|job| Some((job.kind, job.usage.session_id?)))
        .collect()
}

/// pipeline.md section 4: the fix after a build resumes the builder's
/// session, so the lane has one author session with two jobs, and is sent
/// what is new and not the ticket again. A reviewer's job never has a
/// session another job had.
#[test]
fn a_fix_after_a_build_is_one_session_with_two_jobs() {
    let mut world = World::new("lane-one");
    world.fix_window = Some(123_456);
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1:high", "a");
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        world.jobs.use_model(kind, "example/r-1", "r");
    }
    // A fix outside the finding's file: the verify does not resume the
    // reviewer (`verify_resume` holds the case that does).
    world.git.set_lines_between(&[("src/other.rs", 1, 0)]);

    build_then_fix(&world, ticket);

    let builds: Vec<_> = world.store.jobs(ticket).unwrap();
    let build = builds
        .iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    let fix = builds.iter().find(|job| job.kind == JobKind::Fix).unwrap();
    let resumed = world.jobs.resumed();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(Some(resumed[0].0.0.as_str()), build.handle.as_deref());
    assert_eq!(
        build.usage.session_id, fix.usage.session_id,
        "the fix runs in the build's session"
    );
    assert!(build.usage.session_id.is_some());
    // The question pass ran on no model, so the build cannot resume its
    // session (t-1083) and starts the lane's anew.
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [("new".to_string(), Some("model".to_string()))]
    );
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None)]
    );
    // The resume is sent what is new, not the ticket again, and its brief is
    // put back after a compaction.
    let spec = &world.jobs.resumed_specs()[0];
    let news = spec.lane.news.as_deref().unwrap();
    assert!(!news.contains("A full widget drops items."), "{news}");
    assert!(
        news.contains("## Amendments since your last prompt"),
        "{news}"
    );
    let restore = spec.lane.restore.as_deref().unwrap();
    assert!(restore.contains("A full widget drops items."), "{restore}");
    assert!(
        restore.contains("the fourth item is still dropped"),
        "{restore}"
    );
    assert_eq!(spec.lane.compact_window_tokens, Some(123_456));
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, fix.handle);
    // Its last turn is the fix's, a resume inside the cache TTL.
    assert!(lane.last_ended_at.is_some());

    // Reviews are always fresh, and this verify is too.
    let sessions = job_sessions(&world, ticket);
    for (kind, session) in &sessions {
        if matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify) {
            let shared = sessions
                .iter()
                .filter(|(_, other)| other == session)
                .count();
            assert_eq!(shared, 1, "{kind}'s session {session} is another job's too");
            let why = (*kind == JobKind::Verify).then(|| "fix_files".to_string());
            assert_eq!(
                sessions_picked(&world, ticket, *kind),
                [("fresh".to_string(), why)]
            );
        }
    }
    assert!(
        resumed
            .iter()
            .all(|(from, _)| Some(from.0.as_str()) == build.handle.as_deref())
    );
}

/// The handle of each job of `kind` on `ticket`, oldest first.
fn handles(world: &World, ticket: TicketId, kind: JobKind) -> Vec<String> {
    world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == kind)
        .filter_map(|job| job.handle)
        .collect()
}

/// t-1083: the question pass is a `continue` node. It starts the lane's
/// author session, and a build on the same model resumes it instead of
/// reading the ticket, docs and code again.
#[test]
fn questions_then_a_build_on_the_same_model_are_one_session() {
    let world = World::new("lane-questions");
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Questions, "example/a-1", "a");
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Questions),
        [("new".to_string(), None)]
    );
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [("resumed".to_string(), None)]
    );
    let questions = handles(&world, ticket, JobKind::Questions);
    let resumed = world.jobs.resumed();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0].0.0, questions[0]);
    let jobs = world.store.jobs(ticket).unwrap();
    let session = |kind| {
        jobs.iter()
            .find(|job| job.kind == kind)
            .and_then(|job| job.usage.session_id.clone())
    };
    assert!(session(JobKind::Questions).is_some());
    assert_eq!(session(JobKind::Questions), session(JobKind::Build));
    // The build is sent its own brief without the ticket again.
    let spec = &world.jobs.resumed_specs()[0];
    assert_eq!(spec.kind, JobKind::Build);
    let news = spec.lane.news.as_deref().unwrap();
    assert!(!news.contains("A full widget drops items."), "{news}");
}

/// t-1083: an answered question pass runs again by resuming its own
/// session, which holds what it read, and the build resumes it after.
#[test]
fn an_answered_question_pass_resumes_the_questions_session() {
    let world = World::new("lane-questions-answer");
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Questions, "example/a-1", "a");
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    let ticket = world.ticket_of(TicketKind::Task);
    let form = json!({"questions": ["Refuse or drop a fifth item?"], "estimate": 100});
    world.ends_with(JobKind::Questions, ticket, "done", form.to_string());
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.reason, ParkReason::Questions, "{}", park.seen);

    // What `yard answer` writes.
    let answered = Event::QuestionAnswered {
        by: "surveyor".to_string(),
        then: None,
    };
    let (name, payload) = answered.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Questions),
        [("new".to_string(), None), ("resumed".to_string(), None)]
    );
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [("resumed".to_string(), None)]
    );
    let questions = handles(&world, ticket, JobKind::Questions);
    let resumed: Vec<String> = world
        .jobs
        .resumed()
        .into_iter()
        .map(|(from, _)| from.0)
        .collect();
    assert_eq!(resumed, [questions[0].clone(), questions[1].clone()]);
    let specs = world.jobs.resumed_specs();
    assert_eq!(specs[0].kind, JobKind::Questions);
    assert!(specs[0].lane.resume.is_some());
}

/// pipeline.md section 4: a fix whose pick lands on another model cannot
/// resume the build's session. It starts a new one, which becomes the
/// lane's, and its brief carries the build's handoff, whole.
#[test]
fn a_fix_on_another_model_starts_new_and_is_sent_the_builds_handoff() {
    let world = World::new("lane-model");
    let ticket = world.ticket_of(TicketKind::Task);
    world.ends_with(
        JobKind::Questions,
        ticket,
        "done",
        json!({"questions": [], "estimate": 100, "state": "Update docs/design/widget.md"})
            .to_string(),
    );
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/b-1", "b");

    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("model".to_string()))]
    );
    let started = world.jobs.started();
    let fix = started
        .iter()
        .find(|spec| spec.kind == JobKind::Fix)
        .unwrap();
    assert!(
        fix.brief.contains("## Earlier work on this ticket"),
        "{}",
        fix.brief
    );
    assert!(fix.brief.contains("another model"), "{}", fix.brief);
    assert!(fix.brief.contains("APPROACH-7f1"), "{}", fix.brief);
    assert!(fix.brief.contains("- The build's."), "{}", fix.brief);
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert!(
        build.brief.contains("## Earlier work on this ticket"),
        "{}",
        build.brief
    );
    assert!(build.brief.contains("### questions"), "{}", build.brief);
    assert!(
        build.brief.contains("Update docs/design/widget.md"),
        "{}",
        build.brief
    );
    assert!(!build.brief.contains("### build (job"), "{}", build.brief);
    let sessions = job_sessions(&world, ticket);
    let of = |kind| {
        sessions
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, s)| s.clone())
    };
    assert_ne!(of(JobKind::Build), of(JobKind::Fix));
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.model.as_deref(), Some("example/b-1"));
}

/// pipeline.md section 4, "The session-age rule": a lane session records its
/// last turn and transcript size, and a fix picked past the harness's cache
/// TTL with a transcript over `[jobs] resume_max_tokens` starts new, `why`
/// `size`, sent the build's form whole and the PR's unsettled findings.
#[test]
fn a_fix_past_the_cache_ttl_over_the_token_limit_starts_new_with_a_handoff() {
    let world = World::new("lane-size");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    world.jobs.use_usage(Usage {
        last_context: Some(200_000),
        ..Usage::default()
    });
    // The review runs after the build's turn ended: six minutes pass, past
    // the 5 a model no harness here serves is given, inside the claim's 10.
    let clock = world.clock.clone();
    world.jobs.on_start(JobKind::Review, move |_| {
        clock.advance(Duration::from_secs(6 * 60));
    });
    // The build's final text carries what its form does not.
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "TEXT-OUTSIDE-THE-FORM-5e3",
    );

    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("size".to_string()))]
    );
    let started = world.jobs.started();
    let fix = started
        .iter()
        .find(|spec| spec.kind == JobKind::Fix)
        .unwrap();
    assert!(fix.brief.contains("resume_max_tokens"), "{}", fix.brief);
    assert!(fix.brief.contains("APPROACH-7f1"), "{}", fix.brief);
    assert!(
        fix.brief.contains("TEXT-OUTSIDE-THE-FORM-5e3"),
        "{}",
        fix.brief
    );
    assert!(
        fix.brief.contains("### The PR's unsettled findings"),
        "{}",
        fix.brief
    );
    assert!(
        fix.brief.contains("the fourth item is still dropped"),
        "{}",
        fix.brief
    );
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert!(lane.last_ended_at.is_some());
    let size = lane.transcript.unwrap();
    assert_eq!((size.tokens, size.estimated), (200_000, false));
}

/// pipeline.md section 4: the harness that serves the model is not the one
/// the session ran in: its id is not the new harness's, so a new session
/// starts, recorded `harness`.
#[test]
fn a_session_of_another_harness_is_not_resumed() {
    let world = World::new("lane-harness");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.change_harness();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix(&world, ticket);
    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("harness".to_string()))]
    );
}

/// pipeline.md section 4: a worktree at a new path is one of the causes of
/// a new session: a harness finds a session by the directory it ran in.
#[test]
fn a_session_whose_worktree_moved_is_not_resumed() {
    let world = World::new("lane-moved");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    // The build's session ran in another directory than the fix runs in.
    let open = world.opener();
    world.jobs.on_start(JobKind::Review, move |_| {
        let store = open();
        let lane = store.lane_session(ticket).unwrap().unwrap();
        let place = yard::store::LanePlace {
            model: lane.model.as_deref(),
            host: "test-host",
            worktree: "/somewhere/else",
        };
        store
            .lane_session_prompted(ticket, lane.job.as_deref().unwrap(), &place, 1, true)
            .unwrap();
    });

    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("worktree".to_string()))]
    );
}

/// pipeline.md section 5: a failed check goes back to the session that
/// wrote the code, resumed with the failure.
#[test]
fn a_failed_check_resumes_the_authors_session() {
    let world = World::new("lane-repair");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The repair's."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let resumed = world.jobs.resumed_specs();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0].kind, JobKind::Build);
    assert!(resumed[0].repair.is_some());
    assert!(resumed[0].lane.news.is_some());
    // The build starts anew from the question pass's session, which ran on
    // no model (t-1083); the repair resumes the build's.
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [
            ("new".to_string(), Some("model".to_string())),
            ("resumed".to_string(), None)
        ]
    );
}

/// roles.md section 10 and pipeline.md section 4: `[jobs] role_resume_max_tokens`
/// (40,000) is a role's limit only. A lane past the cache's lifetime with a
/// transcript between that and `[jobs] resume_max_tokens` (100,000) still
/// resumes, where a role's session of that size would start fresh.
#[test]
fn a_fix_past_the_cache_ttl_between_the_role_and_the_lane_limits_resumes() {
    let world = World::new("lane-between");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    world.jobs.use_usage(Usage {
        last_context: Some(60_000),
        ..Usage::default()
    });
    let clock = world.clock.clone();
    world.jobs.on_start(JobKind::Review, move |_| {
        clock.advance(Duration::from_secs(6 * 60));
    });

    build_then_fix(&world, ticket);

    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None)]
    );
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    let size = lane.transcript.unwrap();
    assert_eq!((size.tokens, size.estimated), (60_000, false));
}
