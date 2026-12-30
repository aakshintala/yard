use crate::StoreConfig;
use super::job_retries::{count, refused, retries, unpark};
use super::*;
use yard::ports::job_runner::SessionStop;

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

#[test]
fn a_review_that_loses_the_hub_with_empty_text_is_retried_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
    assert_eq!(world.jobs.hub_asked(), 1);
}

/// The next job of `kind` ends as the runner reads one that lost the hub:
/// failed, with empty text and the reason on its error output. That the live
/// runner reads its exit 0 so is `lost_hub_live.rs`'s.
fn lose_hub(world: &World, kind: JobKind) {
    let errors = "No answer before the connection was lost. Session s_0 gave no verdict; \
the session may still be running; last reconnect error: cannot connect to hub socket\n\
The run ended without a verdict.\n";
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, "");
    world.jobs.script_errors(kind, errors);
}

#[test]
fn the_retry_of_a_job_that_lost_the_hub_waits_for_the_hub_to_answer() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    world.jobs.use_hub_down(3);

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.jobs.hub_asked(), 4);
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_hub_down_past_two_minutes_parks_and_does_not_spend_the_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    world.jobs.use_hub_down(u32::MAX);
    let before = world.store.now();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::Environment);
    assert!(
        report.seen.starts_with("the hub on ") && report.seen.contains(" is down: "),
        "{}",
        report.seen
    );
    assert!(world.store.now().0 - before.0 >= 120_000);
    assert_eq!(count(&world, JobKind::Review), 1);
    assert!(retries(&world, ticket).is_empty());

    // The hub is back: the next loss still has its retry.
    world.jobs.use_hub_down(0);
    lose_hub(&world, JobKind::Review);
    unpark(&world, ticket);
    assert_eq!(world.run(ticket), done());
    assert_eq!(count(&world, JobKind::Review), 3);
    assert_eq!(retries(&world, ticket).len(), 1);
}

/// The two minutes are elapsed time: a hub that takes each connection and
/// stays silent uses them up in its asks too.
#[test]
fn asks_of_a_silent_hub_count_against_the_two_minutes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    // 5 seconds an ask and 5 between two: 12 asks, and a hub that would
    // answer the 13th is back too late.
    world.jobs.use_hub_down(12);
    world
        .jobs
        .use_hub_ask_takes(world.clock.clone(), Duration::from_secs(5));
    let before = world.store.now();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::Environment);
    assert_eq!(world.jobs.hub_asked(), 12);
    let waited = world.store.now().0 - before.0;
    assert!((120_000..125_000).contains(&waited), "{waited}");
    assert!(retries(&world, ticket).is_empty());
}

/// The last ask gives the hub only what is left of the two minutes.
#[test]
fn an_ask_of_the_hub_is_bounded_by_what_is_left_of_the_two_minutes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    world.jobs.use_hub_down(u32::MAX);
    world
        .jobs
        .use_hub_ask_takes(world.clock.clone(), Duration::from_secs(4));

    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    // An ask each 9 seconds: the 14th starts at 117.
    let bounds = world.jobs.hub_bounds();
    assert_eq!(bounds.len(), 14);
    assert!(bounds[..13].iter().all(|b| *b == Duration::from_secs(5)));
    assert_eq!(bounds[13], Duration::from_secs(3));
}

#[test]
fn a_hub_whose_answer_comes_after_the_two_minutes_parks_with_no_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    world
        .jobs
        .use_hub_ask_takes(world.clock.clone(), Duration::from_secs(121));

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::Environment);
    assert_eq!(world.jobs.hub_asked(), 1);
    assert_eq!(count(&world, JobKind::Review), 1);
    assert!(retries(&world, ticket).is_empty());
}

#[test]
fn a_job_that_loses_the_hub_twice_parks_naming_both_jobs() {
    for kind in [JobKind::Review, JobKind::Behaviour] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        for _ in 0..2 {
            lose_hub(&world, kind);
        }

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("{kind}: expected a park");
        };

        assert_eq!(report.reason, ParkReason::JobFailed, "{kind}");
        names_each_job(&world, ticket, kind, &report.seen);
        assert_eq!(count(&world, kind), 2, "{kind}");
        // Only the retry waits for the hub.
        assert_eq!(world.jobs.hub_asked(), 1, "{kind}");
    }
}

/// The park's `seen` names every job of `kind` the ticket ran.
fn names_each_job(world: &World, ticket: TicketId, kind: JobKind, seen: &str) {
    for job in world.store.jobs(ticket).unwrap() {
        if job.kind == kind {
            assert!(
                seen.contains(&format!("(job {})", job.id.0)),
                "{kind}: {seen}"
            );
        }
    }
}

/// A first job whose session may still run is named in the park too.
#[test]
fn a_second_failure_after_a_refused_stop_parks_naming_both_jobs() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        lose_hub(&world, JobKind::Review);
    }
    world.jobs.use_session_stop(SessionStop::default());

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(retries(&world, ticket)[0]["may_still_run"], "s_0");
    assert_eq!(count(&world, JobKind::Review), 2);
    names_each_job(&world, ticket, JobKind::Review, &report.seen);
}

/// The session the lost job left behind is stopped before its retry runs.
#[test]
fn the_retry_of_a_job_that_lost_the_hub_stops_the_lost_job_first() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(world.jobs.stopped().len(), 1, "{:?}", world.jobs.stopped());
}

#[test]
fn the_retry_stops_the_session_the_lost_job_named() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.jobs.stopped_sessions(), ["s_0"]);
    assert!(retries(&world, ticket)[0]["may_still_run"].is_null());
}

#[test]
fn a_lost_job_with_no_session_id_stops_nothing_and_is_retried() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let errors = "No answer before the connection was lost. Session unknown gave no verdict\n";
    world
        .jobs
        .script_text(JobKind::Review, JobState::Failed, JobOutput::None, "");
    world.jobs.script_errors(JobKind::Review, errors);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert!(
        world.jobs.stopped().is_empty(),
        "{:?}",
        world.jobs.stopped()
    );
    assert!(retries(&world, ticket)[0]["may_still_run"].is_null());
}

#[test]
fn a_refused_stop_still_retries_and_says_the_session_may_still_run() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    world.jobs.use_session_stop(SessionStop::default());

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket)[0]["may_still_run"], "s_0");
    // The session may still be running; a verdict it gives now is refused.
    let jobs = world.store.jobs(ticket).unwrap();
    let lost = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    let refusal = world
        .store
        .end_job_with_form(
            ticket,
            Some(&lost.key),
            &lost.key,
            "done",
            r#"{"findings": []}"#,
        )
        .unwrap_err();
    assert!(refusal.to_string().contains("has ended"), "{refusal}");
}

#[test]
fn the_old_sessions_tokens_count_on_the_lost_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    world.jobs.use_session_stop(SessionStop {
        stopped: true,
        input_tokens: Some(700),
        output_tokens: Some(30),
        ..SessionStop::default()
    });

    assert_eq!(world.run(ticket), done());

    let jobs = world.store.jobs(ticket).unwrap();
    let lost = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    assert_eq!(lost.tokens, Some(730));
    assert_eq!(lost.usage.input_tokens, Some(700));
    assert_eq!(lost.usage.output_tokens, Some(30));
}

/// A world whose store is on a file, so an old session can end through a
/// second connection as `yard job end` does, and that file.
fn world_on_file(name: &str) -> (World, std::path::PathBuf) {
    let dir = passes_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let mut world = World::new();
    world.store = Store::open(&path, clock.clone()).unwrap();
    world.clock = clock;
    (world, path)
}

/// The ticket's first review gives a verdict with a blocking finding through
/// `store`: why it is refused.
fn late_verdict(store: &Store, ticket: TicketId) -> String {
    let jobs = store.jobs(ticket).unwrap();
    let lost = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    let form = serde_json::json!({
        "findings": [{"text": "Late.", "cause": "implementation", "severity": "blocks"}],
    })
    .to_string();
    store
        .end_job_with_form(ticket, Some(&lost.key), &lost.key, "findings", &form)
        .unwrap_err()
        .to_string()
}

/// A verdict the old session gives while it is being stopped is refused, and
/// so is one it gives once its job is recorded.
#[test]
fn a_late_verdict_from_the_old_session_is_ignored() {
    let (world, path) = world_on_file("late-verdict");
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    let clock = world.clock.clone();
    world.jobs.on_stop(move || {
        let store = Store::open(&path, clock.clone()).unwrap();
        let refusal = late_verdict(&store, ticket);
        assert!(refusal.contains("lost Fiber's hub"), "{refusal}");
    });

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.jobs.stopped_sessions(), ["s_0"]);
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(count(&world, JobKind::Fix), 0);
    let jobs = world.store.jobs(ticket).unwrap();
    let lost = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    assert_eq!(lost.state, Some(JobState::Failed));
    let refusal = late_verdict(&world.store, ticket);
    assert!(refusal.contains("has ended"), "{refusal}");
}

/// A pass that dies in the stop, after the old session gave a verdict and
/// before the job's end is recorded: the next pass takes the job up, does not
/// read that verdict, and retries.
#[test]
fn a_verdict_given_during_the_stop_is_ignored_after_a_restart() {
    let (world, path) = world_on_file("late-verdict-restart");
    let ticket = world.ticket(TicketKind::Task, &[]);
    lose_hub(&world, JobKind::Review);
    let clock = world.clock.clone();
    let died = std::cell::Cell::new(false);
    world.jobs.on_stop(move || {
        if died.replace(true) {
            return;
        }
        let store = Store::open(&path, clock.clone()).unwrap();
        let refusal = late_verdict(&store, ticket);
        assert!(refusal.contains("lost Fiber's hub"), "{refusal}");
        // lane-a's claim is gone, so it writes nothing more.
        clock.advance(LEASE);
        store.claim(ticket, "lane-b", LEASE).unwrap();
    });

    assert!(claim_lost(world.conductor("lane-a").run(ticket)));
    let jobs = world.store.jobs(ticket).unwrap();
    let lost = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    assert_eq!(lost.state, None);
    assert!(retries(&world, ticket).is_empty());

    let report = world.conductor("lane-b").run(ticket).unwrap();

    assert_eq!(report, done());
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(count(&world, JobKind::Fix), 0);
    assert_eq!(retries(&world, ticket).len(), 1);
}
