//! The System cards' fields on `GET /api/system` (t-131): `launching.since`,
//! `merging`, `stuck` and `waiting`, read through a socket.

use super::tickets::{LEASE, append, json_of, sha};
use super::*;
use crate::conductor::Event;
use crate::ports::git::Worktree;
use crate::ports::job_runner::JobKind;
use crate::store::ReviewKind;
use crate::types::{JobId, PrNumber, ReviewId};

fn ticket(world: &World, title: &str, blocked_by: &[TicketId]) -> TicketId {
    crate::store::testing::ticket(&world.store, title, blocked_by).id
}

/// Claimed, built, checked and pushed with a PR, CI not yet green: the next
/// step is the CI wait, and no review has run.
fn pushed(world: &World, id: TicketId) {
    world.store.claim(id, &holder("lane-host"), LEASE).unwrap();
    let worktree = Worktree {
        path: "wt".into(),
        branch: "lane".to_string(),
    };
    append(
        world,
        id,
        &[
            Event::Claimed {
                holder: holder("lane-host"),
                worktree,
            },
            Event::QuestionsAsked {
                job: JobId(1),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
            },
            Event::Built {
                job: JobId(2),
                commit: sha("a"),
            },
            Event::Checked {
                job: JobId(3),
                commit: sha("a"),
                receipt: None,
            },
            Event::Pushed { commit: sha("a") },
            Event::PrOpened { pr: PrNumber(7) },
        ],
    );
}

/// `pushed`, then CI green on `a` and both reviews approving `a`: the next
/// step is the merge.
fn reviewed(world: &World, id: TicketId) {
    pushed(world, id);
    let review = |n, kind| Event::Reviewed {
        node: None,
        job: JobId(n),
        review: ReviewId(n),
        commit: sha("a"),
        findings: Vec::new(),
        kind,
        causes: Vec::new(),
    };
    append(
        world,
        id,
        &[
            Event::CiPassed { commit: sha("a") },
            review(4, ReviewKind::Code),
            review(5, ReviewKind::Behaviour),
        ],
    );
}

/// A ticket parked on `ci_failed`, its park handed to `to`.
fn parked(world: &World, title: &str, to: &str) -> TicketId {
    let id = ticket(world, title, &[]);
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world.store.append_event(id, "parked", &payload).unwrap();
    world
        .store
        .move_park(id, to, "flywheel", "yours", || Ok(()))
        .unwrap();
    id
}

#[test]
fn api_system_serves_merging_stuck_and_each_kind_of_waiting() {
    let world = world("system-cards", Duration::from_secs(5));
    let step = |ms: i64| world.clock.advance(Duration::from_millis(ms as u64));

    // At the merge step, and waiting on CI after main was merged in with
    // every review approving.
    let merging = ticket(&world, "Merging", &[]);
    reviewed(&world, merging);
    let waiting = ticket(&world, "Waiting on CI", &[]);
    reviewed(&world, waiting);
    append(
        &world,
        waiting,
        &[
            Event::MainMerged { commit: sha("b") },
            Event::Checked {
                job: JobId(6),
                commit: sha("b"),
                receipt: None,
            },
            Event::Pushed { commit: sha("b") },
        ],
    );
    // At the first CI wait, with no review yet: neither.
    let fresh = ticket(&world, "Fresh", &[]);
    pushed(&world, fresh);

    // Waiting: a blocked ticket filed first, then a role's park, then the
    // owner's, then one parked for a role and also blocked.
    let blocker = ticket(&world, "Blocker", &[]);
    let other = ticket(&world, "Other blocker", &[]);
    step(1_000);
    let blocked = ticket(&world, "Blocked", &[other, blocker]);
    step(1_000);
    let on_role = parked(&world, "On a role", "surveyor");
    let role_since = world.store.now().0;
    step(1_000);
    let on_owner = parked(&world, "On the owner", "owner");
    let owner_since = world.store.now().0;
    step(1_000);
    let both = ticket(&world, "Parked and blocked", &[blocker]);
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world.store.append_event(both, "parked", &payload).unwrap();
    world
        .store
        .move_park(both, "flywheel", "surveyor", "yours", || Ok(()))
        .unwrap();
    let both_since = world.store.now().0;

    // Jobs: one started 61 minutes before the read, one 59, one ended.
    let run = world.store.start_run(fresh, "lane-host").unwrap();
    let old = world.store.new_job(run, fresh, JobKind::Build).unwrap();
    step(2 * 60_000);
    world.store.new_job(run, fresh, JobKind::Build).unwrap();
    let ended = world.store.new_job(run, fresh, JobKind::Build).unwrap();
    world
        .store
        .finish_job(
            ended.id,
            crate::ports::job_runner::JobState::Succeeded,
            "log",
            None,
        )
        .unwrap();
    step(59 * 60_000);
    assert_eq!(world.store.now().0 - old.started_at.0, 61 * 60_000);

    let value = json_of(&world, "/api/system");
    assert_eq!(value["merging"], json!({"now": 1, "waiting": 1}));
    assert_eq!(value["stuck"], 1);
    let blocked_since = world.store.ticket(blocked).unwrap().created_at.0;
    assert_eq!(
        value["waiting"],
        json!([
            {"ticket": on_owner.to_string(), "title": "On the owner", "kind": "owner",
             "on": "owner", "since": owner_since},
            {"ticket": on_role.to_string(), "title": "On a role", "kind": "role",
             "on": "surveyor", "since": role_since},
            {"ticket": both.to_string(), "title": "Parked and blocked", "kind": "role",
             "on": "flywheel", "since": both_since},
            {"ticket": blocked.to_string(), "title": "Blocked", "kind": "blocker",
             "on": format!("{blocker}, {other}"), "since": blocked_since},
        ])
    );

    // A closed blocker no longer counts.
    world.store.close_ticket(blocker).unwrap();
    world.store.close_ticket(other).unwrap();
    let value = json_of(&world, "/api/system");
    let kinds: Vec<&str> = value["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["owner", "role", "role"]);
}

/// What the socket answers `argv` from yardd's own uid.
fn yard(world: &World, argv: &[&str]) -> crate::service::server::Response {
    use clap::Parser;
    let server = crate::service::server::Server {
        config: world.config.clone(),
        clock: world.clock.clone(),
        lanes: world.lanes.clone(),
        shared: world.shared.clone(),
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
    };
    let args = ["yard", "--config", "unused.toml"].iter().chain(argv);
    let cli = crate::cli::Cli::try_parse_from(args).unwrap();
    let request = crate::cli::request(&cli.command).unwrap();
    server.answer_from(&request, crate::service::actor::own_uid())
}

#[test]
fn launching_since_is_set_by_yard_pause_kept_by_a_second_and_cleared_by_a_resume() {
    let world = world("system-since", Duration::from_secs(5));
    assert_eq!(
        json_of(&world, "/api/system")["launching"]["since"],
        Value::Null
    );
    let paused_at = world.store.now().0;
    let answer = yard(&world, &["pause", "--by", "flywheel"]);
    assert!(
        matches!(answer, crate::service::server::Response::Ok(_)),
        "{answer:?}"
    );
    world.clock.advance(Duration::from_secs(60));
    let answer = yard(
        &world,
        &["pause", "--by", "flywheel", "--reason", "maintenance"],
    );
    assert!(
        matches!(answer, crate::service::server::Response::Ok(_)),
        "{answer:?}"
    );
    let launching = json_of(&world, "/api/system")["launching"].clone();
    assert_eq!(launching["on"], false);
    assert_eq!(launching["paused_by"], "flywheel");
    assert_eq!(launching["since"], paused_at, "{launching}");
    let answer = yard(&world, &["resume", "--why", "done"]);
    assert!(
        matches!(answer, crate::service::server::Response::Ok(_)),
        "{answer:?}"
    );
    assert_eq!(
        json_of(&world, "/api/system")["launching"]["since"],
        Value::Null
    );
}
