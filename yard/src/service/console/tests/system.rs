//! The System cards' fields on `GET /api/system` (t-131): `launching.since`,
//! `merging`, `stuck` and `waiting`, read through a socket.

use super::passkey::{enrolled_in, json_body, request};
use super::tickets::{LEASE, append, json_of, sha};
use super::*;
use crate::StoreConfig;
use crate::conductor::{Event, ParkReason, ParkReport, Step};
use crate::ports::git::Worktree;
use crate::ports::job_runner::JobKind;
use crate::store::{Reason, ReviewKind, Waiting};
use crate::types::{JobId, PrNumber, ReviewId};

#[test]
fn api_system_reads_rented_machine_state_and_spending_without_a_service_call() {
    use crate::store::machines::{MachineCost, MachineWatch, RentedMachine};
    let world = world("system-rental", Duration::from_secs(5));
    let mut config = (*world.live.get()).clone();
    config.rentals.insert(
        "boat".into(),
        crate::config::rentals::Rental {
            kind: "boat".into(),
            key_path: Some("unused-key".into()),
            key_credential: None,
        },
    );
    world.live.replace(config.clone(), toml::Table::new());
    let mut machine = RentedMachine {
        id: 0,
        host: "lane-host".into(),
        service: "boat".into(),
        service_id: Some("fake".into()),
        label: "fake".into(),
        wanted: "asleep".into(),
        why: "idle".into(),
        setup_step: None,
        leaving_step: None,
        question: "yes".into(),
        size: "default".into(),
        hourly_price: 1.0,
        storage_price: 2.0,
        plan: "fake".into(),
        monthly_limit: 40.0,
        gone: false,
    };
    machine.id = world.store.create_rented_machine(&machine).unwrap();
    world
        .store
        .put_machine_watch(
            machine.id,
            &MachineWatch {
                stopped_at: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
    let rental = || {
        let value: Value = serde_json::from_str(body(&owner_get(&world, "/api/system"))).unwrap();
        value["hosts"][0]["rental"].clone()
    };
    assert_eq!(
        rental(),
        json!({"state": "asleep", "spent_usd": 2.0, "limit_usd": 40.0, "disk_kept_until": "1970-01-15"})
    );
    for spent in [39.0, 40.0] {
        world
            .store
            .put_machine_cost(
                machine.id,
                &MachineCost {
                    month: "1970-01".into(),
                    service_cost: Some(spent),
                    told: false,
                },
            )
            .unwrap();
        assert_eq!(rental()["spent_usd"], json!(spent));
    }
    machine.wanted = "up".into();
    world.store.update_rented_machine(&machine).unwrap();
    assert_eq!(rental()["state"], "up");
    config.hosts.get_mut("lane-host").unwrap().rented = Some(
        toml::from_str("rental = 'boat'\nsize = 'default'\nmonthly_limit_usd = 40.0").unwrap(),
    );
    world.live.replace(config, toml::Table::new());
    assert_eq!(rental()["state"], "waking");
    world
        .store
        .put_machine_watch(
            machine.id,
            &MachineWatch {
                down_since: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(rental()["state"], "down");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _far = listener.accept().unwrap().0;
    assert!(world.shared.workers.insert(Arc::new(
        crate::ports::job_runner::remote::Connection::new("lane-host", near)
    )));
    assert_eq!(rental()["state"], "up");
    machine.hourly_price = 0.0;
    machine.monthly_limit = 0.0;
    world.store.update_machine_yes(&machine).unwrap();
    assert_eq!(rental()["spent_usd"], Value::Null);
}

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
                node: None,
            },
            Event::Built {
                job: JobId(2),
                commit: sha("a"),
                node: None,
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
        .move_park(id, to, "flywheel", Some("yours"), || Ok(()))
        .unwrap();
    id
}

/// t-2911: the started, unmerged tickets of every repo, by phase.
#[test]
fn api_system_counts_the_started_tickets_of_every_repo_by_phase() {
    let world = world("system-phases", Duration::from_secs(5));
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let filed = |repo: &str| {
        let mut new = crate::store::testing::new_ticket(repo, &[]);
        new.repo = repo.to_string();
        world.store.new_ticket(&new).unwrap().id
    };
    let (one, two) = ("example/widgets", "example/gadgets");
    // Claimed, with nothing done since but the events given.
    let started = |repo: &str, events: &[Event]| {
        let id = filed(repo);
        world.store.claim(id, &holder("lane-host"), LEASE).unwrap();
        let claimed = Event::Claimed {
            holder: holder("lane-host"),
            worktree: Worktree {
                path: "wt".into(),
                branch: "lane".to_string(),
            },
        };
        append(&world, id, &[claimed]);
        append(&world, id, events);
        id
    };
    let built = [
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("a"),
            node: None,
        },
    ];
    let wait = |id, reason| {
        world.store.wait_set(id, &Waiting::new(reason)).unwrap();
    };

    let empty = |phase: &str| {
        json!({"phase": phase, "tickets": 0, "waiting": 0, "median_ms": null,
               "longest_ms": null})
    };
    let phases = ["lane", "writing", "review", "checks", "github", "merge"];
    // A ticket nothing has claimed is not started.
    filed(one);
    let value = json_of(&world, "/api/system");
    assert_eq!(value["phases"], json!(phases.map(empty)));
    assert_eq!(value["stopped"], 0);

    // For a lane: the longest, a shorter one, and one asking its questions.
    wait(started(one, &[]), Reason::LaneCap);
    world.clock.advance(Duration::from_secs(60));
    wait(started(two, &built), Reason::Outranked);
    started(two, &[]);
    // Checks, in the build slot queue.
    wait(started(one, &built), Reason::BuildSlot);
    let github = filed(two);
    pushed(&world, github);
    wait(github, Reason::Ci);
    let review = filed(one);
    pushed(&world, review);
    append(&world, review, &[Event::CiPassed { commit: sha("a") }]);
    let merge = filed(two);
    reviewed(&world, merge);
    wait(merge, Reason::MergeLock);
    // Merged, with after-merge work still to do: in no phase, and a park of
    // that work is not counted as stopped.
    let merged = Event::Merged {
        pr: PrNumber(7),
        commit: sha("b"),
    };
    for (repo, stop) in [(one, false), (two, true)] {
        let id = filed(repo);
        reviewed(&world, id);
        append(&world, id, std::slice::from_ref(&merged));
        if stop {
            let payload =
                json!({"step": "after_merge", "reason": "ci_failed", "seen": "red", "logs": []});
            world.store.append_event(id, "parked", &payload).unwrap();
        }
    }
    // Stopped: in no phase.
    for repo in [one, two] {
        let id = started(repo, &[]);
        let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
        world.store.append_event(id, "parked", &payload).unwrap();
    }
    world.clock.advance(Duration::from_secs(30));

    let value = json_of(&world, "/api/system");
    let row = |phase: &str, tickets: u32, waiting: u32, median: i64, longest: i64| {
        json!({"phase": phase, "tickets": tickets, "waiting": waiting, "median_ms": median,
               "longest_ms": longest})
    };
    assert_eq!(
        value["phases"],
        json!([
            row("lane", 2, 2, 90_000, 90_000),
            json!({"phase": "writing", "tickets": 1, "waiting": 0, "median_ms": null,
                   "longest_ms": null}),
            json!({"phase": "review", "tickets": 1, "waiting": 0, "median_ms": null,
                   "longest_ms": null}),
            row("checks", 1, 1, 30_000, 30_000),
            row("github", 1, 1, 30_000, 30_000),
            row("merge", 1, 1, 30_000, 30_000),
        ])
    );
    assert_eq!(value["stopped"], 2);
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
            Event::MainMerged {
                commit: sha("b"),
                carried: false,
            },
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
        .move_park(both, "flywheel", "surveyor", Some("yours"), || Ok(()))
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
             "on": "owner", "since": owner_since, "why": null,
             "park": {"reason": "CI failed", "cause": "The checks failed and the fix did not hold"}},
            {"ticket": on_role.to_string(), "title": "On a role", "kind": "role",
             "on": "surveyor", "since": role_since, "why": null,
             "park": {"reason": "CI failed", "cause": "The checks failed and the fix did not hold"}},
            {"ticket": both.to_string(), "title": "Parked and blocked", "kind": "role",
             "on": "flywheel", "since": both_since, "why": null,
             "park": {"reason": "CI failed", "cause": "The checks failed and the fix did not hold"}},
            {"ticket": blocked.to_string(), "title": "Blocked", "kind": "blocker",
             "on": format!("{blocker}, {other}"), "since": blocked_since, "why": null,
             "park": null},
            // The blockers are ready, with no lane, and not looked at yet.
            {"ticket": blocker.to_string(), "title": "Blocker", "kind": "ready",
             "on": null, "since": world.store.ticket(blocker).unwrap().created_at.0,
             "why": null, "park": null},
            {"ticket": other.to_string(), "title": "Other blocker", "kind": "ready",
             "on": null, "since": world.store.ticket(other).unwrap().created_at.0,
             "why": null, "park": null},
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
    assert_eq!(
        kinds,
        ["owner", "role", "role", "ready"],
        "the blocked one is ready now"
    );
}

/// A ticket stopped the way the conductor stops it: its `parked` row is a
/// `ParkReport`, which has no summary, and the owner is the taker.
fn stopped(world: &World, title: &str, reason: ParkReason, seen: &str) -> TicketId {
    let id = ticket(world, title, &[]);
    stop_at(world, id, reason, seen)
}

/// `stopped`, after a job that ended `blocked` with `summary` (see `handoff`).
fn stopped_by_job(
    world: &World,
    title: &str,
    reason: ParkReason,
    seen: &str,
    summary: &str,
) -> TicketId {
    let id = ticket(world, title, &[]);
    handoff(world, id, summary);
    stop_at(world, id, reason, seen)
}

fn stop_at(world: &World, id: TicketId, reason: ParkReason, seen: &str) -> TicketId {
    let report = ParkReport {
        step: Step::Build,
        reason,
        seen: seen.to_string(),
        logs: Vec::new(),
    };
    append(world, id, &[Event::Parked(report)]);
    world
        .store
        .move_park(id, "owner", "flywheel", Some("yours"), || Ok(()))
        .unwrap();
    id
}

/// The job that stopped `ticket`: it ended `blocked` with `summary`, as `yard job
/// end` records it, before the conductor parked the ticket.
fn handoff(world: &World, ticket: TicketId, summary: &str) {
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let form = json!({"blocked": {"kind": "environment", "details": "cargo was killed."},
        "summary": summary});
    world
        .store
        .end_job_with_form(
            ticket,
            Some(&job.key),
            &job.key,
            "blocked",
            &form.to_string(),
        )
        .unwrap();
}

/// D-304-5: a parked row's `park` gives the reason in words and the cause the
/// park alert names, for stops the conductor really writes: the summary of the
/// stopping job's stored handoff, else the per-reason cause its `seen` gives,
/// else the reason's headline.
#[test]
fn api_system_waiting_park_carries_the_reason_and_the_cause() {
    let world = world("system-park-cause", Duration::from_secs(5));
    let said = stopped_by_job(
        &world,
        "Said why",
        ParkReason::Environment,
        "no space left",
        "the box was overloaded",
    );
    // An earlier job's summary is not the cause of a later job's stop: the later job
    // started and wrote no form.
    let silent = ticket(&world, "Said nothing", &[]);
    handoff(&world, silent, "an old cause");
    world
        .store
        .append_event(silent, "job.started", &json!({"job": 99, "revision": 1}))
        .unwrap();
    stop_at(&world, silent, ParkReason::Environment, "x");
    let missing = stopped(
        &world,
        "No check",
        ParkReason::CiMissing,
        "no check started on c1c1c1c in 30 minutes",
    );
    let edit = stopped(
        &world,
        "Edits a workflow",
        ParkReason::WorkflowEdit,
        "The push of abc edits .github/workflows/ci.yml. Get it with `yard park bundle <ticket> --out <file>`, push abc to the branch with `yard gh-token --workflows`, then `yard unpark`.",
    );
    let failed = stopped(&world, "CI red", ParkReason::CiFailed, "red");

    let value = json_of(&world, "/api/system");
    let park = |id: TicketId| {
        value["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["ticket"] == id.to_string())
            .unwrap_or_else(|| panic!("{id} in {value}"))["park"]["cause"]
            .clone()
    };
    assert_eq!(park(said), "the box was overloaded");
    assert_eq!(park(silent), "The machine or a tool failed, not the change");
    assert_eq!(park(missing), "no check started on c1c1c1c");
    assert_eq!(park(edit), "it edits .github/workflows/ci.yml");
    assert_eq!(park(failed), "The checks failed and the fix did not hold");
    assert_eq!(
        value["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["ticket"] == said.to_string())
            .unwrap()["park"]["reason"],
        "The machine or a tool failed"
    );
}

/// A ticket holding a lane has `stuck` set when one of its jobs, not ended, started
/// over an hour ago, and not before.
#[test]
fn api_system_running_marks_each_stuck_ticket() {
    let world = world("system-running-stuck", Duration::from_secs(5));
    let old = ticket(&world, "Old job", &[]);
    pushed(&world, old);
    let new = ticket(&world, "New job", &[]);
    pushed(&world, new);
    let run = world.store.start_run(old, "lane-host").unwrap();
    world.store.new_job(run, old, JobKind::Build).unwrap();
    world.clock.advance(Duration::from_secs(61 * 60));
    let run = world.store.start_run(new, "lane-host").unwrap();
    world.store.new_job(run, new, JobKind::Build).unwrap();

    let value = json_of(&world, "/api/system");
    let stuck = |id: TicketId| {
        value["running"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ticket"] == id.to_string())
            .unwrap_or_else(|| panic!("{id} in {}", value["running"]))["stuck"]
            .clone()
    };
    assert_eq!(stuck(old), true);
    assert_eq!(stuck(new), false);
    assert_eq!(value["stuck"], 1);
}

/// What the socket answers `argv` from yardd's own uid.
fn yard(world: &World, argv: &[&str]) -> crate::service::server::Response {
    let server = crate::service::server::Server {
        config: world.config.clone().into(),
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

/// `yard pause --repo` holds one configured repo apart from the global
/// pause (settings.md, "A pause for one repo"): stored, listed by `yard
/// status` and `/api/system`, posted naming the repo, and each resume lifts
/// only its own pause.
#[test]
fn a_repo_pause_is_stored_shown_and_lifted_apart_from_the_global_one() {
    use crate::service::server::Response;
    let world = world("system-repo-pause", Duration::from_secs(5));
    let repo = "example/widgets";
    let ok = |answer: Response| match answer {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{error}"),
    };
    // Only a configured repo, and the error names them.
    match yard(
        &world,
        &["pause", "--repo", "example/nope", "--reason", "x"],
    ) {
        Response::Error(error) => assert!(error.contains(repo), "{error}"),
        other => panic!("{other:?}"),
    }
    let since = world.store.now().0;
    ok(yard(
        &world,
        &["pause", "--repo", repo, "--reason", "backing out"],
    ));
    world.clock.advance(Duration::from_secs(60));
    // Again: the reason and who are replaced; the time kept.
    let status = ok(yard(
        &world,
        &[
            "pause",
            "--repo",
            repo,
            "--reason",
            "still out",
            "--by",
            "flywheel",
        ],
    ));
    let held = json!([{"repo": repo, "by": "flywheel", "since": since, "reason": "still out"}]);
    assert_eq!(status.value["paused_repos"], held);
    assert_eq!(status.value["paused"], false, "the global pause is apart");
    assert!(
        status.text.contains(&format!(
            "launching for {repo}: paused by flywheel 1m ago: still out"
        )),
        "{}",
        status.text
    );
    let system = json_of(&world, "/api/system");
    assert_eq!(system["paused_repos"], held);
    assert_eq!(system["launching"]["on"], true);
    assert_eq!(
        world.store.repo_pauses().unwrap()[repo].reason.as_deref(),
        Some("still out"),
        "stored, so a restart keeps it"
    );

    // The global pause and the repo's are lifted apart.
    ok(yard(&world, &["pause"]));
    let status = ok(yard(&world, &["resume"]));
    assert_eq!(status.value["paused"], false);
    assert_eq!(status.value["paused_repos"], held, "a bare resume keeps it");
    ok(yard(&world, &["pause"]));
    let status = ok(yard(
        &world,
        &["resume", "--repo", repo, "--why", "back in"],
    ));
    assert_eq!(status.value["paused"], true, "the global pause still holds");
    assert_eq!(status.value["paused_repos"], json!([]));
    assert!(world.store.repo_pauses().unwrap().is_empty());
    // A resume of a repo not paused changes nothing and posts nothing.
    ok(yard(&world, &["resume", "--repo", repo]));

    let posts = world
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "all",
            after: 0,
            kind: Some(crate::store::PostKind::Post),
            open_questions: false,
        })
        .unwrap();
    let bodies: Vec<&str> = posts.iter().map(|post| post.body.as_str()).collect();
    assert_eq!(
        bodies,
        [
            "Paused launching for example/widgets: backing out",
            "Paused launching for example/widgets: still out",
            "Paused launching",
            "Resumed launching",
            "Paused launching",
            "Resumed launching for example/widgets: back in",
        ]
    );
}

/// `running[]` holds each ticket taking a lane, parked ones left out, with
/// its group by the rule: its piece of work, else its title's words before
/// its number, else its repo. `version` is served; `merged_today` and
/// `quota_warn_pct` are not (Amendment 23).
#[test]
fn api_system_says_what_runs_by_group() {
    let world = world("system-running", Duration::from_secs(5));
    let fixture: Value =
        serde_json::from_str(include_str!("../../../../console/fixtures/system.json")).unwrap();
    let value = json_of(&world, "/api/system");
    assert_eq!(value["running"], json!([]));
    assert_eq!(value["roles_running"], json!([]));
    assert_eq!(value.get("merged_today"), None);
    assert_eq!(value.get("quota_warn_pct"), None);
    assert_eq!(value["version"], crate::worker::protocol::VERSION);

    // A numbered title, with a job running.
    let numbered = ticket(&world, "Console 45: System: what is running", &[]);
    pushed(&world, numbered);
    let run = world.store.start_run(numbered, "lane-host").unwrap();
    world.store.new_job(run, numbered, JobKind::Build).unwrap();
    world.clock.advance(Duration::from_secs(60));
    let job = world.store.new_job(run, numbered, JobKind::Build).unwrap();
    // A numbered title held with no record yet.
    let in_work = ticket(&world, "Console 46: the page", &[]);
    world
        .store
        .claim(in_work, &holder("lane-host"), LEASE)
        .unwrap();
    // A plain title: its repo.
    let plain = ticket(&world, "Fix the flaky upload test", &[]);
    pushed(&world, plain);
    // Parked: held, and not running.
    let stopped = ticket(&world, "Stopped 1: parked", &[]);
    pushed(&world, stopped);
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world
        .store
        .append_event(stopped, "parked", &payload)
        .unwrap();

    // Two merges today.
    world
        .store
        .append_event(plain, "merge.done", &json!({}))
        .unwrap();
    world.clock.advance(Duration::from_secs(60));
    world
        .store
        .append_event(numbered, "merge.done", &json!({}))
        .unwrap();

    let value = json_of(&world, "/api/system");
    let mut running = value["running"].as_array().unwrap().clone();
    running.sort_by_key(|row| row["ticket"].as_str().unwrap().to_string());
    let since_of = |id: TicketId| world.store.ticket(id).unwrap().created_at.0;
    let plain_since = world.store.events(plain).unwrap().last().unwrap().at.0;
    let mut want = vec![
        json!({"ticket": numbered.to_string(), "title": "Console 45: System: what is running",
               "group": "Console", "step": "merging", "host": "lane-host",
               "since": job.started_at.0}),
        json!({"ticket": in_work.to_string(), "title": "Console 46: the page",
               "group": "Console", "step": "claiming", "host": "lane-host",
               "since": since_of(in_work)}),
        json!({"ticket": plain.to_string(), "title": "Fix the flaky upload test",
               "group": "widgets", "step": "merging", "host": "lane-host",
               "since": plain_since}),
    ];
    want.sort_by_key(|row| row["ticket"].as_str().unwrap().to_string());
    // The step is the position's words: only the group and the times are
    // asserted for it here, since a merge event moves the position.
    for (got, want) in running.iter().zip(&want) {
        for key in ["ticket", "title", "group", "host", "since"] {
            assert_eq!(got[key], want[key], "{key} of {got}");
        }
        assert!(
            got["step"].as_str().is_some_and(|step| !step.is_empty()),
            "{got}"
        );
    }
    assert_eq!(
        running.len(),
        3,
        "the parked ticket is left out: {running:?}"
    );
    same_fields(&value["running"], &fixture["running"], "system.running");
}

/// Ticket commands no longer accept channel assignment.
#[test]
fn ticket_file_and_edit_reject_work() {
    assert!(
        crate::cli::Cli::try_parse_from([
            "yard",
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "New",
            "--summary",
            "S",
            "--work",
            "notes"
        ])
        .is_err()
    );
    assert!(
        crate::cli::Cli::try_parse_from(["yard", "ticket", "edit", "t-1", "--work", "notes"])
            .is_err()
    );
}

#[test]
fn api_system_is_draining_only_at_a_deploys_drain_step() {
    use crate::store::DeployStep;
    let world = world("system-draining", Duration::from_secs(5));
    let draining = || json_of(&world, "/api/system")["draining"].clone();
    let ticket = ticket(&world, "Work", &[]);
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    // A review may run on a review worker that `hosts` leaves out, and the
    // drain waits for it. A check runs on through the deploy.
    for kind in [JobKind::Check, JobKind::Review] {
        let job = world.store.new_job(run, ticket, kind).unwrap();
        world.store.set_job_handle(job.id, &job.key).unwrap();
    }
    world.store.new_job(run, ticket, JobKind::Build).unwrap();
    assert_eq!(draining(), Value::Null, "with no deploy");
    let deploy = world.store.begin_deploy("abc123", &[]).unwrap().unwrap();
    for (step, expected) in [
        (DeployStep::Fetch, Value::Null),
        (DeployStep::Drain, json!({"jobs": 1})),
        (DeployStep::Yardd, Value::Null),
        (DeployStep::Workers, Value::Null),
        (DeployStep::Caps, Value::Null),
    ] {
        assert!(world.store.deploy_step(deploy.id, step).unwrap());
        assert_eq!(draining(), expected, "{step:?}");
    }
}

/// The System fixtures hold the states the page draws: quiet, paused, every
/// trouble with a host not connected and a silent role, a host with tickets
/// waiting for a lane, and a subscription that runs out before its reset; each has the
/// served read's fields, and none `merged_today` or `quota_warn_pct`.
#[test]
fn the_system_fixtures_hold_each_state() {
    let world = world("system-fixtures", Duration::from_secs(5));
    let served = json_of(&world, "/api/system");
    let read = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
    let busy = read(include_str!("../../../../console/fixtures/system.json"));
    let quiet = read(include_str!(
        "../../../../console/fixtures/system-quiet.json"
    ));
    let paused = read(include_str!(
        "../../../../console/fixtures/system-paused.json"
    ));
    let trouble = read(include_str!(
        "../../../../console/fixtures/system-trouble.json"
    ));
    let quota = read(include_str!(
        "../../../../console/fixtures/system-quota.json"
    ));
    for (name, fixture) in [
        ("system", &busy),
        ("system-quiet", &quiet),
        ("system-paused", &paused),
        ("system-trouble", &trouble),
        ("system-quota", &quota),
    ] {
        same_fields(&served, fixture, name);
    }
    let warn = |d: &Value| {
        d["quota"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| !q["runs_out_at"].is_null())
    };
    let hosts = |d: &Value| d["hosts"].as_array().unwrap().clone();
    for (name, fixture) in [
        ("system", &busy),
        ("system-quiet", &quiet),
        ("system-paused", &paused),
        ("system-trouble", &trouble),
        ("system-quota", &quota),
    ] {
        for gone in ["merged_today", "quota_warn_pct"] {
            assert_eq!(fixture.get(gone), None, "{name} holds {gone}");
        }
    }
    // Quiet and paused: every host connected, no role silent.
    for d in [&quiet, &paused] {
        assert!(hosts(d).iter().all(|h| h["connected"] == true));
        assert_eq!(d["silent"], json!([]));
    }
    // A host not connected, with when it went and the last it sent, and a
    // silent role.
    let gone: Vec<Value> = hosts(&trouble)
        .into_iter()
        .filter(|h| h["connected"] == false)
        .collect();
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert!(gone[0]["since"].is_i64() && gone[0]["worker"]["version"].is_string());
    assert_eq!(trouble["silent"][0]["role"], "surveyor");
    // A host with tickets waiting for a lane, and those tickets' why.
    assert!(
        hosts(&busy)
            .iter()
            .any(|h| h["waiting"]["lanes"].as_u64().unwrap() > 0)
    );
    let ready: Vec<&Value> = busy["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["kind"] == "ready")
        .collect();
    assert!(ready.iter().any(|w| w["why"]["reason"] == "lane_cap"));
    assert!(
        ready.iter().any(|w| w["why"].is_null()),
        "one not looked at yet"
    );
    let wrong = |d: &Value| {
        d["stuck"] != 0
            || d["conditions"] != json!([])
            || d["trouble"] != json!([])
            || d["mains"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["state"] == "red")
            || d["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["past"] != json!([]) || h["worker_token"]["state"] == "expired")
            || d["backup"]["nightly_ok"] == false
    };
    // Each worker token state is in a fixture: none to say, not issued,
    // expiring soon and expired.
    let states: std::collections::BTreeSet<String> = [&busy, &quiet, &paused, &trouble, &quota]
        .iter()
        .flat_map(|d| d["hosts"].as_array().unwrap().iter())
        .map(|h| {
            h["worker_token"]["state"]
                .as_str()
                .unwrap_or("none")
                .to_string()
        })
        .collect();
    assert_eq!(
        states.into_iter().collect::<Vec<_>>(),
        ["expired", "expires_soon", "none", "not_issued"]
    );
    // Quiet: on, nothing wrong, nothing short, and work running.
    assert_eq!(quiet["launching"]["on"], true);
    assert!(!wrong(&quiet) && !warn(&quiet));
    assert!(!quiet["running"].as_array().unwrap().is_empty());
    // Paused, with who and why.
    assert_eq!(paused["launching"]["on"], false);
    assert!(
        paused["launching"]["paused_by"].is_string() && paused["launching"]["reason"].is_string()
    );
    // Every trouble: a red main, a stuck job, a host not connected, a host
    // past its disk and memory guards, a failed backup, and each kind of
    // `trouble[]`.
    assert!(
        trouble["mains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["state"] == "red")
    );
    assert!(trouble["stuck"].as_i64().unwrap() > 0);
    let conditions: Vec<&str> = trouble["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(conditions.iter().any(|c| c.starts_with("main:")));
    assert!(
        conditions
            .iter()
            .any(|c| c.starts_with("host:") && c.matches(':').count() == 1)
    );
    let past: Vec<&Value> = trouble["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|h| h["past"].as_array().unwrap())
        .collect();
    assert!(past.contains(&&json!("disk")) && past.contains(&&json!("memory")));
    assert_eq!(trouble["backup"]["nightly_ok"], false);
    let kinds: Vec<&Value> = trouble["trouble"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["kind"])
        .collect();
    assert!(kinds.contains(&&json!("unstarted")) && kinds.contains(&&json!("untriaged")));
    // A subscription that runs out before its reset, nothing else wrong.
    assert!(warn(&quota) && !wrong(&quota));
}

/// A reload of `console.origin` takes effect with no restart: the host the
/// new origin names is answered, and the old one is refused.
#[test]
fn a_reloaded_origin_changes_the_hosts_the_console_answers() {
    let world = world_with(
        "reloaded-origin",
        Duration::from_secs(5),
        Some("http://old.test"),
    );
    let at = |host: &str| {
        send(
            world.addr,
            format!("GET /api/system HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
        )
    };
    assert!(
        !at("old.test").starts_with("HTTP/1.1 421"),
        "old host refused"
    );
    assert!(at("new.test").starts_with("HTTP/1.1 421"));
    let mut config = (*world.live.get()).clone();
    config.console.as_mut().unwrap().origin = Some("http://new.test".to_string());
    world.live.replace(config, toml::Table::new());
    assert!(
        !at("new.test").starts_with("HTTP/1.1 421"),
        "new host refused"
    );
    assert!(at("old.test").starts_with("HTTP/1.1 421"));
}

/// Amendment 23's read (D-489-1): this run's start and the deploy of its
/// version, the database's size, a silent role by `[console] silent_minutes`,
/// `[console] start_command`, and on each host its connection, job slots,
/// the tickets waiting on it and its worker; each waiting ticket's `why`.
#[test]
fn api_system_gives_the_run_the_hosts_their_waits_and_a_silent_role() {
    use crate::ports::job_runner::remote::Connection;
    use crate::store::{Reason, Waiting};
    let world = world_with(
        "system-read",
        Duration::from_secs(5),
        Some("https://box.example.ts.net"),
    );
    let minute = Duration::from_secs(60);
    // A second host, with a worker.
    let mut config = world.config.clone();
    let mut mac = config.hosts["lane-host"].clone();
    mac.worker_token = Some(std::path::PathBuf::from("mac.token"));
    config.hosts.insert("mac".to_string(), mac);
    let console = |config: &crate::config::Config| Console {
        config: config.clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    let read = |config: &crate::config::Config| console(config).system().unwrap();

    // Before any run, no run to read; and no command is set.
    let value = read(&config);
    assert_eq!(value["up_since"], Value::Null);
    assert_eq!(value["deployed"], Value::Null);
    assert_eq!(value["start_command"], Value::Null);
    assert!(value.get("start_command").is_some());

    // Three runs: an older version, then this one twice.
    world.store.start_yardd_run_of("0.9.0").unwrap();
    world.clock.advance(minute);
    world.store.start_yardd_run_of("1.0.0").unwrap();
    let deployed = world.store.now().0;
    world.clock.advance(minute);
    world.store.start_yardd_run_of("1.0.0").unwrap();
    let up = world.store.now().0;
    world.store.yardd_ticked().unwrap();

    // Ready tickets: two refused a lane on lane-host, one a build slot, one a
    // job slot, one a lane with no host named, and one not looked at yet.
    let wait = |title: &str, waiting: Option<Waiting>| {
        let id = ticket(&world, title, &[]);
        if let Some(waiting) = waiting {
            world.store.wait_set(id, &waiting).unwrap();
        }
        id
    };
    let lane = || {
        Waiting::new(Reason::LaneCap)
            .on("lane-host")
            .cause("unplaced")
    };
    let first = wait("First", Some(lane()));
    let since = world.store.now().0;
    wait("Second", Some(lane()));
    wait(
        "Build",
        Some(
            Waiting::new(Reason::BuildSlot)
                .on("lane-host")
                .cause("full"),
        ),
    );
    wait(
        "Job",
        Some(Waiting::new(Reason::JobCap).on("lane-host").cause("placed")),
    );
    let nowhere = wait(
        "Nowhere",
        Some(Waiting::new(Reason::LaneCap).cause("unplaced")),
    );
    world.clock.advance(minute);
    let fresh = wait("Fresh", None);

    // The owner asks surveyor something, and 61 minutes pass.
    let asked = world
        .store
        .new_post(&crate::store::NewPost {
            sender: "owner".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: crate::store::PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "look at the lanes".to_string(),
        })
        .unwrap();
    world.clock.advance(minute * 61);

    let value = read(&config);
    assert_eq!(value["up_since"], up);
    assert_eq!(value["deployed"], json!({"at": deployed}));
    assert!(value["db_bytes"].as_i64().unwrap() > 0);
    for gone in ["merged_today", "quota_warn_pct"] {
        assert_eq!(value.get(gone), None, "{gone}");
    }
    // Not silent yet at the default, 120 minutes.
    assert_eq!(value["silent"], json!([]));

    let host = |value: &Value, name: &str| -> Value {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == name)
            .unwrap()
            .clone()
    };
    let lane_host = host(&value, "lane-host");
    assert_eq!(lane_host["connected"], true);
    assert_eq!(lane_host["since"], up, "inside yardd: up since this run");
    assert_eq!(lane_host["jobs"], 2, "the lane cap, with no jobs set");
    assert_eq!(lane_host["jobs_busy"], 0);
    assert_eq!(
        lane_host["waiting"],
        json!({"lanes": 2, "builds": 1, "jobs": 1})
    );
    assert_eq!(
        lane_host["worker"],
        json!({
            "version": crate::worker::protocol::VERSION,
            "build": crate::worker::protocol::BUILD,
            "refused": null,
            "threads": 4,
        })
    );
    // A worker that never connected: not connected, no time, nothing sent.
    let mac = host(&value, "mac");
    assert_eq!(mac["connected"], false);
    assert_eq!(mac["since"], Value::Null);
    assert_eq!(mac["worker"], Value::Null);
    assert_eq!(mac["waiting"], json!({"lanes": 0, "builds": 0, "jobs": 0}));

    // Each ready ticket is waiting, with its open row as why.
    let waiting = value["waiting"].as_array().unwrap();
    let entry = |id: TicketId| {
        waiting
            .iter()
            .find(|w| w["ticket"] == id.to_string())
            .unwrap_or_else(|| panic!("{id} in {waiting:?}"))
            .clone()
    };
    assert_eq!(waiting.len(), 6, "{waiting:?}");
    assert_eq!(entry(first)["kind"], "ready");
    assert_eq!(entry(first)["on"], "lane-host");
    assert_eq!(
        entry(first)["why"],
        json!({"reason": "lane_cap", "host": "lane-host", "cause": "unplaced",
               "detail": null, "since": since})
    );
    assert_eq!(entry(nowhere)["on"], Value::Null);
    assert_eq!(entry(nowhere)["why"]["host"], Value::Null);
    assert_eq!(entry(fresh)["why"], Value::Null, "not looked at yet");

    // With silent_minutes at 60 and a start command set, both are read.
    let mut set = config.clone();
    let kept = set.console.as_mut().unwrap();
    kept.silent_minutes = 60;
    kept.start_command = Some("systemctl --user start yardd".to_string());
    let value = read(&set);
    assert_eq!(
        value["silent"],
        json!([{"role": "surveyor", "since": asked.at.0}])
    );
    assert_eq!(value["start_command"], "systemctl --user start yardd");

    // The worker connects and sends its version and threads, then goes.
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("mac", tcp.accept().unwrap().0));
    let workers = &world.shared.workers;
    let tick = Arc::new(std::sync::atomic::AtomicI64::new(1_700_000_000_000));
    let fake = tick.clone();
    workers.set_clock(Arc::new(move || {
        fake.load(std::sync::atomic::Ordering::SeqCst)
    }));
    assert!(workers.insert(connection.clone()));
    workers.note_sent(
        "mac",
        crate::ports::job_runner::remote::WorkerSent {
            version: crate::worker::protocol::VERSION.to_string(),
            build: Some("170a8577".to_string()),
            ..Default::default()
        },
    );
    workers.note_capacity("mac", Some(3), true);
    let sent = json!({
        "version": crate::worker::protocol::VERSION,
        "build": "170a8577",
        "refused": null,
        "threads": 3,
    });
    let mac = host(&read(&config), "mac");
    assert_eq!(mac["connected"], true);
    assert_eq!(mac["since"], 1_700_000_000_000_i64);
    assert_eq!(mac["worker"], sent);
    tick.store(1_700_000_005_000, std::sync::atomic::Ordering::SeqCst);
    workers.remove(&connection);
    let mac = host(&read(&config), "mac");
    assert_eq!(mac["connected"], false);
    assert_eq!(mac["since"], 1_700_000_005_000_i64, "when it went");
    assert_eq!(mac["worker"], sent, "the last it sent");

    // A new worker registers: the old one's threads are not its own.
    workers.note_version("mac", "9.9.9");
    assert_eq!(
        host(&read(&config), "mac")["worker"],
        json!({"version": "9.9.9", "build": null, "refused": null, "threads": null}),
    );
}

#[test]
fn api_system_keeps_the_last_worker_and_when_it_went_across_a_restart() {
    let world = world("system-restart", Duration::from_secs(5));
    let mut config = world.config.clone();
    let mut mac = config.hosts["lane-host"].clone();
    mac.worker_token = Some(std::path::PathBuf::from("mac.token"));
    config.hosts.insert("mac".to_string(), mac);
    // The worker registered, sent its threads and went; then yardd restarted,
    // so the new run's Workers holds nothing of it.
    world.store.worker_registered("mac", "9.9.9").unwrap();
    world.store.worker_threads("mac", Some(3)).unwrap();
    world.store.worker_gone("mac", 12_345).unwrap();
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: Arc::new(crate::service::Shared::new(1)),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    let value = console.system().unwrap();
    let mac = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "mac")
        .unwrap();
    assert_eq!(mac["connected"], false);
    assert_eq!(mac["since"], 12_345);
    // The store keeps the version alone: build and refusal are
    // known again at the worker's next register.
    assert_eq!(
        mac["worker"],
        json!({"version": "9.9.9", "build": null, "refused": null, "threads": 3})
    );
}

#[test]
fn api_system_closes_a_worker_left_connected_when_yardd_started_again() {
    let world = world("system-crash", Duration::from_secs(5));
    let mut config = world.config.clone();
    let mut mac = config.hosts["lane-host"].clone();
    mac.worker_token = Some(std::path::PathBuf::from("mac.token"));
    config.hosts.insert("mac".to_string(), mac);
    // The worker registered and yardd died: worker_gone never ran.
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    world.store.worker_registered("mac", "9.9.9").unwrap();
    let seen = world.store.yardd_run_now().unwrap().unwrap().started_at.0;
    // The next run starts.
    world.store.start_yardd_run().unwrap();
    let kept = world.store.host_worker("mac").unwrap().unwrap();
    assert!(kept.down_at.is_some_and(|at| at >= seen), "{kept:?}");
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: Arc::new(crate::service::Shared::new(1)),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    let value = console.system().unwrap();
    let mac = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "mac")
        .unwrap();
    assert_eq!(mac["connected"], false);
    assert_eq!(mac["since"], kept.down_at.unwrap());
}

/// repos.md, Amendment 2026-12-12: each host's CPU pressure over the last
/// 7 days, median and 90th percentile; null for a host with no sample, as
/// a macOS host has none.
#[test]
fn system_gives_each_hosts_cpu_pressure_median_and_p90() {
    let world = world("system-cpu", Duration::from_secs(5));
    let host = |value: &Value| {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == "lane-host")
            .unwrap()["cpu_pressure"]
            .clone()
    };
    assert_eq!(host(&json_of(&world, "/api/system")), Value::Null);
    for pressure in [10, 20, 30, 40, 50, 60, 70, 80, 90, 95] {
        assert!(
            world
                .store
                .note_cpu_pressure("lane-host", pressure)
                .unwrap()
        );
        world.clock.advance(Duration::from_secs(61));
    }
    assert_eq!(
        host(&json_of(&world, "/api/system")),
        json!({"median": 50, "p90": 90, "samples": 10})
    );
}

/// repos.md section 6: `repo_hosts` gives each repo and host with a build
/// in the last 7 days its figures, in minutes, GB and percent, with null for
/// one nothing measured; no build gives an empty list.
#[test]
fn api_system_gives_each_repo_and_hosts_build_measures() {
    let world = world("system-builds", Duration::from_secs(5));
    assert_eq!(json_of(&world, "/api/system")["repo_hosts"], json!([]));
    let hold = |key: &str, until_ms| crate::store::SlotHold {
        key: key.to_string(),
        host: "lane-host".to_string(),
        ticket: None,
        repo: "example/widgets".to_string(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms,
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    let store = &world.store;
    store.keep_slot_hold(&hold("check", None)).unwrap();
    store.note_build_wait("check", 90_000).unwrap();
    world.clock.advance(Duration::from_secs(600));
    let measure = crate::ports::job_runner::BuildMeasure {
        peak_mem_mb: Some(3072),
        run_ms: Some(360_000),
        ..Default::default()
    };
    store.note_build_measure("check", &measure).unwrap();
    store.drop_slot_hold("check").unwrap();
    let mut job = hold("job", Some(i64::MAX));
    job.claim_by_ms = Some(i64::MAX);
    store.keep_slot_hold(&job).unwrap();
    store.claim_slot_hold("job", Some(1)).unwrap();
    world.clock.advance(Duration::from_secs(300));
    store.drop_slot_hold("job").unwrap();

    let value = json_of(&world, "/api/system");
    let builds = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "lane-host")
        .unwrap()["builds"]
        .as_f64()
        .unwrap();
    let busy = (15.0 * 100.0 / (builds * 7.0 * 24.0 * 60.0) * 10.0).round() / 10.0;
    assert_eq!(
        value["repo_hosts"],
        json!([{
            "repo": "example/widgets",
            "host": "lane-host",
            "checks_per_ticket": null,
            "check_minutes": {"median": 6.0, "p90": 6.0, "base_median": null, "base_p90": null},
            "slot_busy_pct": busy,
            "slot_wait_minutes": {"median": 1.5, "p90": 1.5},
            "build_peak_mem_gb": {"median": 3.0, "max": 3.0},
            "slot_dir_gb": [],
            "job_builds": {"count": 1, "slot_minutes": 5.0},
            "cache_suspect": 0,
            "worktree_build_gb": null,
            "test_peak_mem_gb": null,
            "test_disk_gb": null,
        }])
    );
}

/// A job that ended with a measured worktree build directory, and a
/// recorded cache suspect, reach `repo_hosts` as `worktree_build_gb` and
/// `cache_suspect` (repos.md section 6, t-728).
#[test]
fn api_system_shows_the_worktree_build_output_and_cache_suspects_that_were_stored() {
    let world = world("system-worktree-build", Duration::from_secs(5));
    let id = ticket(&world, "Built", &[]);
    let run = world.store.start_run(id, "lane-host").unwrap();
    let job = world.store.new_job(run, id, JobKind::Build).unwrap().id;
    let usage = crate::ports::job_runner::Usage {
        worktree_build_mb: Some(2048),
        ..Default::default()
    };
    world
        .store
        .finish_job_using(
            job,
            crate::ports::job_runner::JobState::Succeeded,
            "log",
            None,
            &usage,
        )
        .unwrap();
    world
        .store
        .append_event(
            id,
            "cache.suspect",
            &json!({"commit": "c1", "job": job.0, "host": "lane-host", "tests": ["a::b"]}),
        )
        .unwrap();
    let rows = json_of(&world, "/api/system")["repo_hosts"].clone();
    assert_eq!(rows[0]["host"], "lane-host");
    assert_eq!(rows[0]["cache_suspect"], 1);
    assert_eq!(
        rows[0]["worktree_build_gb"],
        json!({"median": 2.0, "max": 2.0})
    );
}

/// `models` (models.md section 5, t-184): per provider the picks,
/// fallbacks, tokens and limit failures of the last 7 days, the model
/// moves, and the minutes each `quota:<step>` wait was open.
#[test]
fn api_system_gives_the_model_measures_of_the_last_7_days() {
    let world = world("system-models", Duration::from_secs(5));
    let id = ticket(&world, "Built", &[]);
    let run = world.store.start_run(id, "lane-host").unwrap();
    let job = world.store.new_job(run, id, JobKind::Build).unwrap().id;
    let entry = crate::ports::job_runner::JobModel {
        model: "b".to_string(),
        family: "f".to_string(),
        provider: "p2".to_string(),
        harness: None,
    };
    world
        .store
        .set_job_model(job, &entry, crate::types::Tier::Normal)
        .unwrap();
    let picked = json!({"job": job, "model": "b", "provider": "p2",
                        "skipped": [{"model": "a", "why": "p1 depleted"}]});
    for (name, payload) in [
        ("job.model_picked", picked),
        (
            "job.retried",
            json!({"job": job, "kind": "build", "rule": "quota"}),
        ),
    ] {
        world.store.append_event(id, name, &payload).unwrap();
    }
    world
        .store
        .finish_job(
            job,
            crate::ports::job_runner::JobState::Failed,
            "log",
            Some(12),
        )
        .unwrap();
    world.store.condition_hold("quota:build", id).unwrap();
    world.clock.advance(Duration::from_secs(25 * 60));
    world.store.condition_close("quota:build").unwrap();
    assert_eq!(
        json_of(&world, "/api/system")["models"],
        json!({
            "days": 7,
            "providers": [{"provider": "p2", "picks": {"started": 1, "fallbacks": 1},
                           "tokens": 12, "limit_failures": 1}],
            "model_moves": {"moves": 0, "tickets": 0, "merged_clean": 0, "share": null},
            "waited_minutes": [{"step": "build", "minutes": 25}],
        })
    );
}

/// A job that began 45 minutes ago is stuck under `console.stuck_minutes`
/// 30 and not under the file's 60: the console reads the value in force.
#[test]
fn api_system_counts_stuck_jobs_by_the_stuck_minutes_in_force() {
    let text =
        crate::config::testing::full("yard.db") + "\n[console]\nlisten = \"127.0.0.1:7878\"\n";
    let world = world_from(
        "system-stuck-minutes",
        Duration::from_secs(5),
        Some("http://localhost"),
        None,
        &text,
    );
    let id = ticket(&world, "Slow", &[]);
    let run = world.store.start_run(id, "lane-host").unwrap();
    world.store.new_job(run, id, JobKind::Build).unwrap();
    world.clock.advance(Duration::from_secs(45 * 60));
    assert_eq!(json_of(&world, "/api/system")["stuck"], 0);

    world
        .store
        .set_setting(
            "console.stuck_minutes",
            Some("30"),
            crate::store::ADMIN,
            "call slow jobs sooner",
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(json_of(&world, "/api/system")["stuck"], 1);

    world
        .store
        .set_setting(
            "console.stuck_minutes",
            Some("50"),
            crate::store::ADMIN,
            "call slow jobs later",
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(json_of(&world, "/api/system")["stuck"], 0);
}

/// When the stored settings cannot be read, the system table says so; it
/// does not fall back to the file's threshold and drop stuck jobs.
#[test]
fn api_system_errors_when_the_stored_settings_cannot_be_read() {
    let world = world("system-settings-unread", Duration::from_secs(5));
    assert_eq!(
        status(&owner_get(&world, "/api/system")),
        "200",
        "readable at first"
    );
    rusqlite::Connection::open(&world.config.database)
        .unwrap()
        .execute_batch("ALTER TABLE settings RENAME TO settings_gone")
        .unwrap();
    assert_eq!(status(&owner_get(&world, "/api/system")), "500");
}

/// A review worker yardd refused is listed in System as not connected, with
/// why, and in `yard status` too (t-719); one never refused is listed in
/// neither while it is away.
#[test]
fn api_system_and_status_show_a_refused_review_worker() {
    let world = world("system-review-refused", Duration::from_secs(5));
    let review = crate::store::REVIEW_WORKER;
    let console = Console {
        config: world.config.clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    let listed = |value: &Value| {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == review)
            .cloned()
    };
    assert!(listed(&console.system().unwrap()).is_none());
    let why = "worker build 170a8577 (0.1.0+170a8577aaaa) is not yardd's 1232c6ff (0.1.0+1232c6ffbbbb): upgrade the worker";
    world.shared.workers.note_sent(
        review,
        crate::ports::job_runner::remote::WorkerSent {
            version: crate::worker::protocol::VERSION.to_string(),
            refused: Some(why.to_string()),
            ..Default::default()
        },
    );
    let entry = listed(&console.system().unwrap()).expect("the refused review worker");
    assert_eq!(entry["connected"], false);
    assert_eq!(entry["worker"]["refused"], why);
    let clock: Arc<dyn crate::ports::clock::Clock> = world.clock.clone();
    let (value, text) =
        crate::service::server::status(&world.config, &clock, &world.shared).unwrap();
    let entry = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == review)
        .expect("in yard status");
    assert_eq!(entry["connected"], false);
    assert!(
        text.contains(&format!("host {review}: not connected")),
        "{text}"
    );
    assert!(text.contains(&format!("refused: {why}")), "{text}");
}

/// D-1694-1 point 4: from a resume on, with no tick since, a ticket whose
/// open wait is `paused` shows `tick`, not the ended pause.
#[test]
fn a_resumed_ticket_shows_tick_with_no_tick_since() {
    let world = world("system-ended-pause", Duration::from_secs(5));
    let id = ticket(&world, "t", &[]);
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    yard(&world, &["pause"]);
    let paused = crate::store::Waiting::new(crate::store::Reason::Paused);
    world.store.wait_set(id, &paused).unwrap();
    yard(&world, &["resume"]);

    let answer = yard(&world, &["ticket", "show", &id.to_string()]);
    let crate::service::server::Response::Ok(shown) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(shown.value["waiting"]["reason"], "tick", "{}", shown.value);
}

/// The same for a repo's own pause, on the ticket read, the ticket page and
/// System's list; while either pause still holds, all show `paused`.
#[test]
fn a_ticket_shows_paused_until_both_pauses_are_lifted() {
    let world = world("system-ended-repo-pause", Duration::from_secs(5));
    let id = ticket(&world, "t", &[]);
    let repo = world.store.ticket(id).unwrap().repo;
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    yard(&world, &["pause"]);
    yard(&world, &["pause", "--repo", &repo]);
    let paused = crate::store::Waiting::new(crate::store::Reason::Paused).detail(&repo);
    world.store.wait_set(id, &paused).unwrap();
    let shows = |reason: &str, detail: Value| {
        let answer = yard(&world, &["ticket", "show", &id.to_string()]);
        let crate::service::server::Response::Ok(shown) = answer else {
            panic!("{answer:?}");
        };
        assert!(
            shown.text.contains(&format!("\nwaiting: {reason} since ")),
            "{}",
            shown.text
        );
        let page = crate::service::console::tickets::one(&world.store, &world.config.models, id)
            .unwrap()
            .unwrap();
        let list = crate::service::console::tickets::waiting(&world.store).unwrap();
        for waiting in [&shown.value["waiting"], &page["waiting"], &list[0]["why"]] {
            assert_eq!(waiting["reason"], reason);
            assert_eq!(waiting["detail"], detail);
        }
    };
    shows("paused", json!(repo));
    // The global pause is lifted, the repo's holds; then the other way.
    yard(&world, &["resume"]);
    shows("paused", json!(repo));
    yard(&world, &["pause"]);
    yard(&world, &["resume", "--repo", &repo]);
    shows("paused", json!(repo));
    yard(&world, &["resume"]);
    shows("tick", Value::Null);
    // The repo's alone.
    yard(&world, &["pause", "--repo", &repo]);
    shows("paused", json!(repo));
    yard(&world, &["resume", "--repo", &repo]);
    shows("tick", Value::Null);
    // The stored row is the dispatcher's to change.
    assert_eq!(world.store.open_wait(id).unwrap().unwrap().reason, "paused");
}

/// `yard status` and `GET /api/status` (one payload) give the outage's line
/// in the console's zone, from the last sight to the first after the gap;
/// `outage` is null with no gap (identities.md section 3, "Sleep and
/// restarts").
#[test]
fn the_status_gives_the_outage_line_in_the_console_zone() {
    let (world, phone) = enrolled_in(world_with_passkeys("system-outage-line"));
    world.clock.set_los_angeles();
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let shown = |answer: crate::service::server::Response| match answer {
        crate::service::server::Response::Ok(shown) => shown,
        other => panic!("{other:?}"),
    };
    // `GET /api/status` is the same payload, read by the signed-in owner.
    let over_http = || {
        let answer = request(
            world.addr,
            Some(&phone.session),
            "GET",
            "/api/status",
            "",
            None,
        );
        assert_eq!(status(&answer), "200", "{answer}");
        json_body(&answer)
    };
    let none = shown(yard(&world, &["status"]));
    assert_eq!(none.value["outage"], Value::Null, "{}", none.value);
    assert!(!none.text.contains("Nothing ran"), "{}", none.text);
    assert_eq!(over_http()["outage"], Value::Null);

    let from = world.store.now().0;
    world.clock.advance(Duration::from_secs(61 * 60));
    world.store.yardd_ticked().unwrap();
    let to = world.store.now().0;
    let text = format!(
        "Nothing ran from {} to {}.",
        crate::store::shown_at(crate::types::Timestamp(from)),
        crate::store::shown_at(crate::types::Timestamp(to)),
    );
    let gap = shown(yard(&world, &["status"]));
    assert_eq!(gap.value["outage"]["from"], from, "{}", gap.value);
    assert_eq!(gap.value["outage"]["to"], to, "{}", gap.value);
    assert_eq!(gap.value["outage"]["text"], text, "{}", gap.value);
    assert!(gap.text.lines().any(|line| line == text), "{}", gap.text);
    let api = over_http();
    assert_eq!(api["outage"]["from"], from, "{api}");
    assert_eq!(api["outage"]["to"], to, "{api}");
    assert_eq!(api["outage"]["text"], text, "{api}");
}

/// worker.md section 6a: a ticket waiting at its merge without a lane is
/// counted as waiting to merge, by `yard status` and System alike. One that
/// keeps its lane, as unsaved work does, is a lane held.
#[test]
fn status_and_system_count_a_ticket_held_at_merge_as_waiting_to_merge() {
    use crate::store::{Reason, Waiting};
    let world = world("system-at-merge", Duration::from_secs(5));
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let waits = |title: &str, reason: Reason, cause: Option<&str>, holds: bool| {
        let id = ticket(&world, title, &[]);
        world.store.claim(id, &holder("lane-host"), LEASE).unwrap();
        let mut row = Waiting::new(reason).on("lane-host").holding(holds);
        row.cause = cause.map(str::to_string);
        world.store.wait_set(id, &row).unwrap();
        id.to_string()
    };
    let checks = waits("checks", Reason::Ci, None, false);
    waits("held", Reason::Merge, Some("merge_hold"), false);
    // Its hold cleared and no lane has been free since.
    waits("cleared", Reason::Merge, Some("hold_over"), false);
    let unsaved = waits("unsaved", Reason::Merge, Some("merge_hold"), true);

    let system = json_of(&world, "/api/system");
    let host = &system["hosts"][0];
    assert_eq!(
        [
            &host["lanes_busy"],
            &host["lanes_released"],
            &host["lanes_at_merge"],
            &host["lanes_held_parked"]
        ],
        [1, 1, 2, 0]
    );
    let running: Vec<&str> = system["running"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["ticket"].as_str().unwrap())
        .collect();
    assert_eq!(running, [unsaved.as_str(), checks.as_str()]);

    let clock: Arc<dyn Clock> = world.clock.clone();
    let (value, text) =
        crate::service::server::status(&world.config, &clock, &world.shared).unwrap();
    for lanes in [&value["lanes"], &value["hosts"][0]["lanes"]] {
        assert_eq!(
            [&lanes["in_use"], &lanes["released"], &lanes["at_merge"]],
            [1, 1, 2],
            "{lanes}"
        );
    }
    for line in [
        "\non checks without a lane: 1\n",
        "\nwaiting to merge without a lane: 2",
        "; on checks without a lane 1",
        "; waiting to merge without a lane 2",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

/// `stalled` and the nav's state appear 5 minutes after the last tick ended,
/// or twice `tick_secs` when longer, not while paused, and go after the next
/// tick.
#[test]
fn a_stalled_dispatcher_shows_on_api_system_and_the_nav_until_a_tick_ends() {
    let world = world("system-stalled", Duration::from_secs(5));
    let tick = || world.shared.tick.begin(world.clock.clone());
    let shown = || {
        let system = json_of(&world, "/api/system")["stalled"].clone();
        let nav = json_of(&world, "/api/nav")["system"]["state"].clone();
        (system, nav)
    };
    let fine = (Value::Null, json!("running"));

    drop(tick());
    let since = world.clock.now().0;
    world.clock.advance(Duration::from_secs(299));
    assert_eq!(shown(), fine);
    world.clock.advance(Duration::from_secs(1));
    assert_eq!(
        shown(),
        (json!({"since": since, "step": null}), json!("stalled"))
    );
    world.shared.lock().paused = true;
    assert_eq!(shown(), (Value::Null, json!("paused")));
    world.shared.lock().paused = false;

    let running = tick();
    assert_eq!(shown().0, Value::Null, "a tick under 5 minutes");
    running.step("reading main's CI");
    world.clock.advance(Duration::from_secs(300));
    assert_eq!(
        shown(),
        (
            json!({"since": since, "step": "reading main's CI"}),
            json!("stalled")
        )
    );
    drop(running);
    assert_eq!(shown(), fine);

    // With trouble open too: paused, then stalled, then trouble.
    world
        .store
        .condition_set("worker:far-host", &[], Some("down"))
        .unwrap();
    assert_eq!(shown().1, json!("trouble"));
    world.clock.advance(Duration::from_secs(300));
    assert_eq!(shown().1, json!("stalled"));
    world.shared.lock().paused = true;
    assert_eq!(shown().1, json!("paused"));
}

/// A host's `display_name` is what `yard status` and `/api/system` show; a
/// host with none shows its key. The keys stay in `name`. The host keys are
/// this test's own: display names are kept for the whole process.
#[test]
fn api_system_and_status_show_a_hosts_display_name_or_its_key() {
    let world = world_config(
        "system-host-names",
        "\n[hosts.shown-host]\nlanes = 1\nbuilds = 1\ndisplay_name = \"roundhouse-9\"\n\
         \n[hosts.plain-host]\nlanes = 1\nbuilds = 1\n",
    );
    let system = json_of(&world, "/api/system");
    let clock: Arc<dyn Clock> = world.clock.clone();
    let (value, text) =
        crate::service::server::status(&world.config, &clock, &world.shared).unwrap();
    for hosts in [&system["hosts"], &value["hosts"]] {
        let shown = |key: &str| {
            let hosts = hosts.as_array().unwrap();
            let host = hosts.iter().find(|h| h["name"] == key).expect(key);
            host["display_name"].clone()
        };
        assert_eq!(shown("shown-host"), "roundhouse-9");
        assert_eq!(shown("plain-host"), "plain-host");
    }
    assert!(text.contains("roundhouse-9"), "{text}");
    assert!(!text.contains("shown-host"), "{text}");
    assert!(text.contains("plain-host"), "{text}");
}

/// A console request and a socket command, each answered by the service,
/// flushed by the dispatcher, are in the day's figures after a restart
/// (contracts.md, Service).
#[test]
fn answered_requests_are_in_the_days_figures_after_a_restart() {
    use std::io::BufRead;
    use std::os::unix::net::{UnixListener, UnixStream};

    let world = world("speed-figures", Duration::from_secs(5));
    let answer = owner_get(&world, "/api/tickets");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");

    let socket = world.dir.join("s");
    let server = crate::service::server::Server {
        config: world.live.clone(),
        clock: world.clock.clone(),
        lanes: world.lanes.clone(),
        shared: world.shared.clone(),
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
    };
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || server.serve(listener));
    let command = crate::cli::Cli::try_parse_from(["yard", "--config", "c", "status"])
        .unwrap()
        .command;
    let request = crate::service::server::Request {
        command,
        stdin: String::new(),
        token: None,
    };
    let mut stream = UnixStream::connect(&socket).unwrap();
    writeln!(stream, "{}", serde_json::to_string(&request).unwrap()).unwrap();
    let mut answer = String::new();
    std::io::BufReader::new(stream)
        .read_line(&mut answer)
        .unwrap();
    assert!(!answer.is_empty());

    // The guards drop after the peers have their answers.
    let tick = |shared: Arc<Shared>| {
        crate::dispatcher::Dispatcher::new(
            &world.live,
            world.clock.clone(),
            world.lanes.clone(),
            shared,
        )
        .unwrap()
        .tick()
        .unwrap();
    };
    std::thread::sleep(Duration::from_millis(100));
    tick(world.shared.clone());
    world.clock.advance(Duration::from_secs(24 * 60 * 60));
    tick(Arc::new(Shared::new(1)));

    let trends = world.store.speed_trends().unwrap();
    for name in [
        "request.command status.count",
        "request.GET /api/tickets.count",
    ] {
        let trend = trends.iter().find(|t| t.name == name);
        let names: Vec<_> = trends.iter().map(|t| &t.name).collect();
        let trend = trend.unwrap_or_else(|| panic!("{name} in {names:?}"));
        assert_eq!(trend.days[0].value, Some(1.0), "{name}");
    }
}
