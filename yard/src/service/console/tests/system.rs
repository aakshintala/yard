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

/// `running[]` holds each ticket taking a lane, parked ones left out, with
/// its group by the rule: its piece of work, else its title's words before
/// its number, else its repo. `merged_today` counts today's merges and
/// names the latest; `quota_warn_pct` and `version` are served.
#[test]
fn api_system_says_what_runs_by_group_and_what_merged_today() {
    let world = world("system-running", Duration::from_secs(5));
    let fixture: Value =
        serde_json::from_str(include_str!("../../../../console/fixtures/system.json")).unwrap();
    let value = json_of(&world, "/api/system");
    assert_eq!(value["running"], json!([]));
    assert_eq!(value["roles_running"], json!([]));
    assert_eq!(value["merged_today"], json!({"count": 0, "latest": null}));
    assert_eq!(value["quota_warn_pct"], 20);
    assert_eq!(value["version"], crate::worker::protocol::VERSION);

    // A numbered title, with a job running.
    let numbered = ticket(&world, "Console 45: System: what is running", &[]);
    pushed(&world, numbered);
    let run = world.store.start_run(numbered, "lane-host").unwrap();
    world.store.new_job(run, numbered, JobKind::Build).unwrap();
    world.clock.advance(Duration::from_secs(60));
    let job = world.store.new_job(run, numbered, JobKind::Build).unwrap();
    // A title of another form in a piece of work, held with no record yet.
    world
        .store
        .open_work(&crate::store::NewWork {
            slug: "notes".to_string(),
            name: "Release notes".to_string(),
            scope: "What each release says".to_string(),
            keeper: None,
            by: "owner".to_string(),
        })
        .unwrap();
    let in_work = ticket(&world, "Console 46: the page", &[]);
    world.store.set_ticket_work(in_work, "notes").unwrap();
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

    // Two merges today: the later is the latest.
    world
        .store
        .append_event(plain, "merge.done", &json!({}))
        .unwrap();
    world.clock.advance(Duration::from_secs(60));
    let merged_at = world.store.now().0;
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
               "group": "Release notes", "step": "claiming", "host": "lane-host",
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
    assert_eq!(
        value["merged_today"],
        json!({"count": 2, "latest": {"ticket": numbered.to_string(),
               "title": "Console 45: System: what is running", "at": merged_at}})
    );
    same_fields(&value["running"], &fixture["running"], "system.running");
    same_fields(
        &value["merged_today"],
        &fixture["merged_today"],
        "system.merged_today",
    );
}

/// `yard ticket file` (`new`) and `yard ticket edit` take `--work` and
/// refuse a slug no piece of work has, writing nothing.
#[test]
fn ticket_file_and_edit_take_work_and_refuse_an_unknown_slug() {
    use crate::service::server::Response;
    let world = world("system-ticket-work", Duration::from_secs(5));
    world
        .store
        .open_work(&crate::store::NewWork {
            slug: "notes".to_string(),
            name: "Release notes".to_string(),
            scope: "What each release says".to_string(),
            keeper: None,
            by: "owner".to_string(),
        })
        .unwrap();
    let file = |title: &str, work: &str| {
        yard(
            &world,
            &[
                "ticket",
                "file",
                "--repo",
                "example/widgets",
                "--title",
                title,
                "--work",
                work,
            ],
        )
    };
    let before = world.store.list_tickets().unwrap().len();
    let answer = file("Refused", "nope");
    assert!(
        matches!(&answer, Response::Error(error) if error.contains("--work nope")),
        "{answer:?}"
    );
    assert_eq!(
        world.store.list_tickets().unwrap().len(),
        before,
        "nothing filed"
    );

    assert!(matches!(file("Filed", "notes"), Response::Ok(_)));
    let filed = world.store.list_tickets().unwrap().last().unwrap().clone();
    assert_eq!(
        world
            .store
            .ticket_work(filed.id)
            .unwrap()
            .map(|work| work.slug),
        Some("notes".to_string())
    );
    assert_eq!(
        crate::service::console::tickets::group(&world.store, &filed).unwrap(),
        "Release notes"
    );

    let other = ticket(&world, "Plain", &[]);
    let id = other.to_string();
    let answer = yard(&world, &["ticket", "edit", &id, "--work", "nope"]);
    assert!(
        matches!(&answer, Response::Error(error) if error.contains("--work nope")),
        "{answer:?}"
    );
    assert_eq!(world.store.ticket_work(other).unwrap(), None);
    let answer = yard(&world, &["ticket", "edit", &id, "--work", "notes"]);
    assert!(matches!(answer, Response::Ok(_)), "{answer:?}");
    assert_eq!(
        world
            .store
            .ticket_work(other)
            .unwrap()
            .map(|work| work.slug),
        Some("notes".to_string())
    );
    assert_eq!(
        world.store.ticket(other).unwrap().revision,
        1,
        "no text changed"
    );
    // With a new title too, refused whole on an unknown slug.
    let answer = yard(
        &world,
        &[
            "ticket", "edit", &id, "--at", "1", "--title", "New", "--work", "nope",
        ],
    );
    assert!(matches!(answer, Response::Error(_)), "{answer:?}");
    assert_eq!(world.store.ticket(other).unwrap().title, "Plain");
}

/// The System fixtures hold the states the page draws: quiet, paused, every
/// trouble, and a subscription under the warn value; each has the served
/// read's fields.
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
            .any(|q| q["left"].as_i64().unwrap() < d["quota_warn_pct"].as_i64().unwrap())
    };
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
    // A subscription under the warn value, nothing else wrong.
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
