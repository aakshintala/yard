//! A resume the harness refuses and a lane session reset
//! (`docs/design/pipeline.md`, section 4): a refused resume is retried once
//! as a new session, whether refused at once, after it starts, on stderr or
//! by Fiber's hub, and `yard session reset` makes the next author job start
//! new (t-701, t-703).
//!
//! Edit it for: a test of a refused resume or of `yard session reset`.

use serde_json::json;
use yard::StoreConfig;
use yard::conductor::{Outcome, Wait};
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::github::{CheckState, PrWait};
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::store::testing::FactsFold;
use yard::store::{LanePlace, Store};
use yard::types::TicketId;

use super::world::*;
use crate::hermetic;

/// pipeline.md section 4: the runner starts a resume and the harness then
/// refuses it, its session deleted or expired. The job is retried once as a
/// new session, with the handoffs in its brief.
#[test]
fn a_resume_the_harness_refuses_after_it_starts_is_retried_as_a_new_session() {
    let world = World::new("lane-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_text(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::None,
            "No conversation found with session ID: s-1\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    });

    assert_eq!(world.jobs.resumed().len(), 1);
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    let started = world.jobs.started();
    let fix = started
        .iter()
        .rfind(|spec| spec.kind == JobKind::Fix)
        .unwrap();
    assert!(fix.lane.resume.is_none());
    assert!(fix.brief.contains("APPROACH-7f1"), "{}", fix.brief);
}

/// t-701: Claude prints its refusal to resume on `stderr`, with an empty
/// final text. The job is still retried once as a new session.
#[test]
fn a_resume_refused_on_stderr_with_empty_text_is_retried_as_a_new_session() {
    let world = World::new("lane-refused-stderr");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "");
        world.jobs.script_errors(
            JobKind::Fix,
            "No conversation found with session ID: s-1\nthe harness reported an error\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    });

    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    // The dead session is given up: the lane now holds the retry's, and the
    // old id is resumed no more.
    assert_eq!(world.jobs.resumed().len(), 1);
    let retry = world.store.jobs(ticket).unwrap();
    let retry = retry.iter().rfind(|job| job.kind == JobKind::Fix).unwrap();
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, retry.handle);
}

/// `args` of `yard`, run against `store` as the command line runs them.
fn yard_command(dir: &std::path::Path, store: &Store, args: &[&str]) -> yard::cli::Output {
    try_yard_command(dir, store, args).unwrap()
}

fn try_yard_command(
    dir: &std::path::Path,
    store: &Store,
    args: &[&str],
) -> Result<yard::cli::Output, yard::cli::CliError> {
    let example = include_str!("../../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
    let path = dir.join("yard.toml");
    std::fs::write(&path, example).unwrap();
    let config = yard::config::Config::load(&path).unwrap();
    let cli =
        yard::cli::Cli::try_parse_from(["yard", "--config", "unused.toml"].iter().chain(args))
            .unwrap();
    yard::cli::execute_store(&cli.command, store, &config, &mut "".as_bytes())
}

/// t-701: stderr that holds the refusal beside a byte that is not UTF-8 is
/// still the refusal: the job is retried once as a new session.
#[test]
fn a_refusal_beside_a_stray_byte_on_stderr_is_still_a_refusal() {
    let world = World::new("lane-refused-bytes");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    let errors = world.dir.join("fix-stderr.log");
    std::fs::write(
        &errors,
        b"\xff\xfe No conversation found with session ID: s-1\n",
    )
    .unwrap();
    build_then_fix_after(&world, ticket, || {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "");
        world
            .jobs
            .script_errors_at(JobKind::Fix, errors.to_str().unwrap());
        world.jobs.on_start(JobKind::Fix, |_| {});
    });

    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
}

/// t-701: a resume refused after the kind's one `session_refused` retry on
/// this head is spent gets no second retry, and the dead session is still
/// given up: the lane holds no job for the next one to resume.
#[test]
fn a_refused_resume_with_its_retry_spent_still_drops_the_lane_session() {
    let world = World::new("lane-refused-twice");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let finding = json!({"findings": [
        {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", finding.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    let refused = |world: &World| {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "");
        world.jobs.script_errors(
            JobKind::Fix,
            "No conversation found with session ID: s-1\nthe harness reported an error\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    };
    // The resume is refused; its retry, a new session, fails for another
    // reason and parks the ticket.
    refused(&world);
    world
        .jobs
        .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "boom\n");
    world.jobs.script_errors(JobKind::Fix, "");
    world.jobs.on_start(JobKind::Fix, |_| {});
    let run = || {
        let mut report = world.run(ticket);
        for _ in 0..6 {
            let Outcome::Wait {
                on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
                ..
            } = &report.outcome
            else {
                break;
            };
            let green = FakeCodeHost::snapshot(pushed, CheckState::Passed);
            world.code_host.set_pr(PR, green).unwrap();
            report = world.run(ticket);
        }
        report
    };
    let parked = run();
    assert!(matches!(parked.outcome, Outcome::Park(_)), "{parked:?}");
    // Unparked, the next fix resumes the retry's session at the same head;
    // that resume is refused too, and the retry is spent.
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    refused(&world);
    let report = run();

    let picked = sessions_picked(&world, ticket, JobKind::Fix);
    assert_eq!(world.jobs.resumed().len(), 2, "{report:?} {picked:?}");
    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, None, "{lane:?}");
}

/// t-701: `yard session reset` on a lane's author session makes the lane's
/// next `continue` job start new, with why `reset`.
#[test]
fn a_reset_lane_session_starts_the_next_author_job_new() {
    reset_lane_then_fix("lane-reset", |_, session| format!("S-{session}"));
}

/// t-703: `yard session reset t-<n>` names the ticket's lane session.
#[test]
fn a_reset_by_ticket_id_starts_the_next_author_job_new() {
    reset_lane_then_fix("lane-reset-ticket", |ticket, _| ticket.to_string());
}

/// D-703-1: a ticket with no lane session yet has none to reset: the reset
/// fails with one line and records nothing.
#[test]
fn a_reset_of_a_ticket_with_no_session_is_refused() {
    let world = World::new("lane-reset-none");
    let ticket = world.ticket();
    let id = ticket.to_string();
    let args = ["session", "reset", &id, "--by", "flywheel", "--why", "x"];
    let error = try_yard_command(&world.dir, &world.store, &args).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("{ticket} has no session to reset; its first job starts a new one")
    );
    assert_eq!(world.store.lane_session(ticket).unwrap(), None);
}

/// D-703-1: a closed ticket is refused with its own line, and its lane
/// session keeps no reset.
#[test]
fn a_reset_of_a_closed_ticket_is_refused() {
    let world = World::new("lane-reset-closed");
    let ticket = world.ticket();
    let place = LanePlace {
        model: Some("example/a-1"),
        host: "box",
        worktree: "/w/closed",
    };
    world
        .store
        .lane_session_prompted(ticket, "t-build-1", &place, 1, true)
        .unwrap();
    world.store.close_ticket(ticket).unwrap();
    let before = world.store.lane_session(ticket).unwrap().unwrap();
    let id = ticket.to_string();
    let args = ["session", "reset", &id, "--by", "flywheel", "--why", "x"];
    let error = try_yard_command(&world.dir, &world.store, &args).unwrap_err();
    assert_eq!(error.to_string(), format!("{ticket} is closed"));
    assert_eq!(world.store.lane_session(ticket).unwrap(), Some(before));
}

/// Build, a review during which a role resets the lane's session as `target`
/// names it (from the ticket and the session id), then the fix.
fn reset_lane_then_fix(name: &str, target: fn(TicketId, i64) -> String) {
    let world = World::new(name);
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    // A role runs `yard session reset` on the lane's session while the code
    // review runs, after the build and before the fix.
    let open = world.opener();
    let dir = world.dir.clone();
    world.jobs.on_start(JobKind::Review, move |key| {
        let store = open();
        let lane = store.lane_session(ticket).unwrap().unwrap();
        let reset = yard_command(
            &dir,
            &store,
            &[
                "session",
                "reset",
                &target(ticket, lane.id),
                "--by",
                "flywheel",
                "--why",
                "keeps a wrong idea",
            ],
        );
        assert!(
            reset.text.contains("starts its next activation"),
            "{}",
            reset.text
        );
        let finding = json!({"findings": [
            {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
        ]});
        store
            .end_job_with_form(ticket, Some(key), key, "findings", &finding.to_string())
            .unwrap();
    });
    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("reset".to_string()))]
    );
}

/// pipeline.md section 4: Fiber's hub refuses a resume of a session it does
/// not hold with its own text; it is retried as a new session too.
#[test]
fn a_fiber_hub_refusal_is_retried_as_a_new_session() {
    let world = World::new("lane-fiber-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_text(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::None,
            "hub rejected subscribe: not_found: no such session\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    assert_eq!(world.named(ticket, "job.retried").len(), 1);
}

/// pipeline.md section 4: a resume the runner refuses when it is asked
/// starts a new session in its place, and the record says so: the job's
/// latest pick is `new`, `refused`, not the `resumed` it planned.
#[test]
fn a_resume_refused_at_once_is_recorded_as_a_new_session() {
    let world = World::new("lane-refused-now");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || world.jobs.refuse_resumes());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    let fix = world.jobs.started();
    let fix = fix.iter().rfind(|spec| spec.kind == JobKind::Fix).unwrap();
    assert!(fix.lane.resume.is_none());
}

/// t-1165: Fiber refuses the `model` switch a resumed verify is sent before
/// its prompt, naming the session's reviewer model, on stderr with an empty
/// text. The verify is retried once fresh with rule `session_refused`, and
/// the retry is no new round: the ticket stays in the fix's round.
#[test]
fn a_verify_whose_resumed_model_switch_is_refused_is_retried_fresh_in_the_same_round() {
    let world = World::new("verify-model-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        world.jobs.use_model(kind, "example/r-1", "r");
    }
    world.git.set_lines_between(&[("src/widget.rs", 30, 20)]);
    world
        .jobs
        .script_text(JobKind::Verify, JobState::Failed, JobOutput::None, "");
    world.jobs.script_errors(
        JobKind::Verify,
        "hub rejected model: invalid_arguments: `codex/gpt-6-luna` is this session's \
         reviewer model; set `reviewer.model` to another model first.\n",
    );
    world.jobs.on_start(JobKind::Verify, |_| {});
    build_then_fix(&world, ticket);
    let round = |world: &World| {
        let events: Vec<_> = world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .map(|row| yard::conductor::Event::from_row(row).unwrap())
            .collect();
        yard::conductor::Facts::fold(&events).fixes
    };
    assert_eq!(round(&world), 1);
    for _ in 0..12 {
        if world.started(JobKind::Verify) > 1 {
            break;
        }
        world.run(ticket);
    }

    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Verify),
        [
            ("resumed".to_string(), None),
            ("fresh".to_string(), Some("refused".to_string()))
        ]
    );
    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    let verify = world.jobs.started();
    let verify = verify
        .iter()
        .rfind(|spec| spec.kind == JobKind::Verify)
        .unwrap();
    assert!(verify.lane.resume.is_none());
    assert_eq!(round(&world), 1);
    assert_eq!(world.started(JobKind::Fix), 1);
}

/// A runner of jobs whose dirs are under `root/state`, for what it reads of
/// one that ended.
fn live_runner(root: &std::path::Path) -> yard::ports::job_runner::live::LiveJobRunner {
    use std::time::Duration;
    use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner};

    hermetic::no_rustc_wrapper(root);
    LiveJobRunner::new(LiveConfig {
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        sender_uid: None,
        test_threads: 1,
        yard: env!("CARGO_BIN_EXE_yard").into(),
        path: hermetic::path_with(&["git", "sh"]),
        state: root.join("state"),
        briefs: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .into(),
        models: Default::default(),
        check: "true".to_string(),
        check_split: None,
        check_tests: None,
        format: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        job_timeout: None,
        session_keep_days: 60,
        harness: Harnesses {
            table: Default::default(),
            idle_secs: 3600,
            tool_idle_secs: 3600,
            refuse: Vec::new(),
            session_log: Default::default(),
        },
        cache_max_gb: None,
        measure_build: false,
    })
}

/// How the next author job's session is picked after an ended job ran one
/// real `yard` command on each of `relays` in turn, the runner's reading of
/// that job given to the conductor.
fn picked_after_yard_commands(name: &str, relays: &[&str]) -> Vec<(String, Option<String>)> {
    use std::io::{BufRead, BufReader, Write};
    use yard::ports::job_runner::{JobHandle, JobRunner};

    let world = World::new(name);
    let ticket = world.ticket();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    let root = world.dir.join("live");
    let key = "t-1-build-1-1";
    let job = root.join("state").join(key);
    std::fs::create_dir_all(&job).unwrap();
    std::fs::write(job.join("kind"), "build").unwrap();
    std::fs::write(job.join("session"), "s-1\n").unwrap();
    let live = live_runner(&root);
    let handle = JobHandle(key.to_string());
    assert!(live.can_resume(&handle));

    // A short dir: a socket path has a 103-byte limit.
    let sockets = hermetic::temp_path(name);
    std::fs::create_dir_all(&sockets).unwrap();
    for (index, relay) in relays.iter().enumerate() {
        let socket = sockets.join(index.to_string());
        // "refuses" answers with a refusal; "gone" has no socket at all.
        let serving = (*relay == "refuses").then(|| {
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                stream.write_all(b"{\"error\":\"no\"}\n").unwrap();
            })
        });
        let status = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .args(["ticket", "ready"])
            .env("YARD_URL", format!("unix://{}", socket.display()))
            .env("YARD_SLOT_WAITS", job.join("slot-waits"))
            .output()
            .unwrap()
            .status;
        assert!(!status.success());
        if let Some(serving) = serving {
            serving.join().unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&sockets);

    build_then_fix_after(&world, ticket, || {
        if live.can_resume(&handle) {
            world.jobs.resumable();
        }
    });
    sessions_picked(&world, ticket, JobKind::Fix)
}

/// t-3084: a job whose last `yard` command got no answer leaves a session the
/// next job does not resume.
#[test]
fn a_job_that_could_not_reach_yardd_is_followed_by_a_new_session() {
    assert_eq!(
        picked_after_yard_commands("unreached", &["gone"]),
        [("new".to_string(), Some("refused".to_string()))]
    );
}

/// t-3084: an outage the job's commands came through keeps its session.
#[test]
fn a_job_that_reached_yardd_again_has_its_session_resumed() {
    assert_eq!(
        picked_after_yard_commands("reached", &["gone", "refuses"]),
        [("resumed".to_string(), None)]
    );
}
