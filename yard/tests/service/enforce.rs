use super::*;

/// Hold a live connection as `host`'s worker in `shared`, its `capacity`
/// listing `repos`, as a worker that registered would. The peer end is
/// returned: dropping it ends nothing, as no reader runs.
pub fn fake_worker(shared: &Shared, host: &str, repos: &[&str]) -> std::net::TcpStream {
    fake_worker_with_lanes(shared, host, repos, None)
}

/// [`fake_worker`] whose `capacity` allows `lanes` lanes.
pub fn fake_worker_with_lanes(
    shared: &Shared,
    host: &str,
    repos: &[&str],
    lanes: Option<u32>,
) -> std::net::TcpStream {
    fake_worker_with(shared, host, repos, lanes, false)
}

/// [`fake_worker_with_lanes`] whose `capacity` also says whether the host
/// takes only marked tickets.
pub fn fake_worker_with(
    shared: &Shared,
    host: &str,
    repos: &[&str],
    lanes: Option<u32>,
    only_marked: bool,
) -> std::net::TcpStream {
    fake_worker_jobs(shared, host, repos, lanes, None, only_marked)
}

/// [`fake_worker_with`] whose `capacity` also gives a job ceiling.
pub fn fake_worker_jobs(
    shared: &Shared,
    host: &str,
    repos: &[&str],
    lanes: Option<u32>,
    jobs: Option<u32>,
    only_marked: bool,
) -> std::net::TcpStream {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (stream, _) = tcp.accept().unwrap();
    let connection = Arc::new(Connection::new(host, stream));
    connection.receive(Message::Capacity {
        lanes,
        builds: None,
        jobs,
        repos: repos.iter().map(ToString::to_string).collect(),
        only_marked,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(shared.workers.insert(connection));
    peer
}

/// A world under `enforce = "on"`, which loads only with the service host's
/// jobs in a worker. The fake lanes run its passes; a fake worker holds the
/// host's connection.
pub(super) fn enforcing(name: &str, enforce: &str) -> World {
    let world = World::with(name, |text| {
        let text = text.replacen("enforce = \"off\"", &format!("enforce = \"{enforce}\""), 1);
        assert!(text.contains(&format!("enforce = \"{enforce}\"")));
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        )
    });
    connect_worker(world)
}

/// Connects the service host's worker, so passes launch there; its jobs run
/// in the fake runner. Admission refuses a worker host with none, and one
/// whose worker does not list the ticket's repo: this one lists every repo
/// in the config.
fn connect_worker(world: World) -> World {
    let host = world.config().service.host.clone();
    let repos: Vec<String> = world.config().repos.keys().cloned().collect();
    let repos: Vec<&str> = repos.iter().map(String::as_str).collect();
    std::mem::forget(fake_worker(&world.shared, &host, &repos));
    world
}

/// The uid the role tokens of these tests are bound to.
pub(super) fn role_uid() -> u32 {
    own() + 1
}

/// A role token for `role`, issued by admin and bound to [`role_uid`].
pub(super) fn role_token(world: &World, role: &str) -> String {
    let uid = role_uid().to_string();
    let identity = format!("role:{role}");
    let args = [
        "token",
        "issue",
        "--identity",
        &identity,
        "--bind-uid",
        &uid,
    ];
    issued(ask_as(world, &args, own(), None))
}

/// A lane token for `ticket`, as yardd will mint at launch.
pub(super) fn lane_token(world: &World, ticket: TicketId) -> String {
    let token = format!("yard_lane_{ticket}");
    let new = yard::store::NewToken {
        identity: format!("lane:{ticket}"),
        hash: yard::service::actor::hash(&token),
        scope: json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    token
}

pub(super) fn park(world: &World, ticket: TicketId, reason: &str) {
    let payload = json!({"step": "wait_ci", "reason": reason, "seen": "", "logs": []});
    world
        .store
        .append_event(ticket, "parked", &payload)
        .unwrap();
}

/// The last event and who it names. A close done at once ends in
/// `after_merge.done`, which names no one: the close's own row says who.
pub(super) fn last_by(world: &World, ticket: TicketId) -> (String, String) {
    let events = world.store.events(ticket).unwrap();
    let mut events = events.iter().rev();
    let last = events
        .find(|event| event.name != "after_merge.done")
        .unwrap();
    let by = last.payload["by"].as_str().unwrap_or_default().to_string();
    (last.name.clone(), by)
}

#[test]
fn under_on_a_request_without_a_valid_token_from_another_uid_is_refused() {
    let world = enforcing("on-no-token", "on");
    world.ticket("a", TicketKind::Task);
    let error = refusal(ask_as(&world, &["ticket", "list"], own() + 1, None));
    assert!(error.contains("no valid token"), "{error}");
    let bad = ask_as(&world, &["ticket", "list"], own() + 1, Some("yard_role_x"));
    assert_eq!(refusal(bad), "unauthorized");
    // A role token from a uid it is not bound to is no token.
    let surveyor = role_token(&world, "surveyor");
    let elsewhere = ask_as(&world, &["ticket", "list"], own() + 2, Some(&surveyor));
    assert_eq!(refusal(elsewhere), "unauthorized");
    // Admin needs none, and a role's own token works.
    assert!(matches!(
        ask_as(&world, &["ticket", "list"], own(), None),
        Response::Ok(_)
    ));
    let listed = ask_as(&world, &["ticket", "list"], role_uid(), Some(&surveyor));
    assert!(matches!(listed, Response::Ok(_)), "{listed:?}");
}

#[test]
fn under_off_and_warn_what_the_table_refuses_still_runs() {
    for enforce in ["off", "warn"] {
        let world = enforcing(&format!("lenient-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        // No token, a name that is not the caller's, and a role the table
        // gives no `ticket tier`: all logged, none applied.
        let args = ["ticket", "tier", "t-1", "deep", "--by", "surveyor"];
        let response = ask_as(&world, &args, own() + 1, None);
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        assert_eq!(last_by(&world, a), ("tier.set".into(), "surveyor".into()));
        // With no --by the record names the actor.
        let response = ask_as(&world, &["ack", "t-1"], own() + 1, None);
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        let by = format!("uid:{}", own() + 1);
        assert_eq!(last_by(&world, a), ("rounds.acknowledged".into(), by));
    }
}

#[test]
fn under_on_a_pause_reports_its_caller_and_refuses_a_name_that_is_not() {
    let world = enforcing("on-pause-by", "on");
    for by in ["flywheel", "owner"] {
        let error = refusal(ask_as(&world, &["pause", "--by", by], own(), None));
        assert!(error.contains(by), "{error}");
        assert!(!world.shared.lock().paused, "{by} paused launching");
    }
    assert!(matches!(
        ask_as(&world, &["pause", "--by", "admin"], own(), None),
        Response::Ok(_)
    ));
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("admin"));
    ask_as(&world, &["resume"], own(), None);
    assert!(matches!(
        ask_as(&world, &["pause"], own(), None),
        Response::Ok(_)
    ));
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("admin"));
}

#[test]
fn under_on_by_must_be_the_caller_and_an_absent_one_is_the_caller() {
    let world = enforcing("on-by", "on");
    let a = world.ticket("a", TicketKind::Task);
    let surveyor = role_token(&world, "surveyor");
    let ask = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&surveyor));
    let before = world.store.events(a).unwrap().len();
    for args in [
        &["ack", "t-1"][..],
        &["unpark", "t-1"],
        &["answer", "t-1", "--text", "A"],
        &["settle", "t-1", "1", "--text", "R"],
        &["ticket", "close", "t-1", "--note", "split"],
        &["ticket", "tier", "t-1", "deep"],
    ] {
        let named: Vec<&str> = args.iter().copied().chain(["--by", "flywheel"]).collect();
        let error = refusal(ask(&named));
        assert!(
            error.contains("names flywheel but the caller is surveyor"),
            "{error}"
        );
    }
    let error = refusal(ask(&["resolve", "1", "--by", "flywheel"]));
    assert!(error.contains("names flywheel"), "{error}");
    assert_eq!(world.store.events(a).unwrap().len(), before);

    // Absent, or the caller's own name: the record carries the actor.
    let by = |name: &str| (name.to_string(), "surveyor".to_string());
    for args in [&["ack", "t-1"][..], &["ack", "t-1", "--by", "surveyor"]] {
        let response = ask(args);
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        assert_eq!(last_by(&world, a), by("rounds.acknowledged"));
    }
    assert!(matches!(
        ask(&["unpark", "t-1", "--why", "go on"]),
        Response::Ok(_)
    ));
    assert_eq!(last_by(&world, a), by("unparked"));
    assert!(matches!(
        ask(&["ticket", "tier", "t-1", "deep"]),
        Response::Ok(_)
    ));
    assert_eq!(last_by(&world, a), by("tier.set"));
    park(&world, a, "questions");
    let response = ask(&["answer", "t-1", "--text", "A fade."]);
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
    let events = world.store.events(a).unwrap();
    let answered = &events[events.len() - 2];
    assert_eq!(answered.name, "questions.answered");
    assert_eq!(answered.payload["by"], "surveyor");
    assert_eq!(last_by(&world, a), by("unparked"));
    let close = ask(&["ticket", "close", "t-1", "--note", "split"]);
    assert!(matches!(close, Response::Ok(_)), "{close:?}");
    assert_eq!(last_by(&world, a), by("close.requested"));
    // Admin's records say admin.
    let b = world.ticket("b", TicketKind::Task);
    assert!(matches!(
        ask_as(&world, &["ack", "t-2"], own(), None),
        Response::Ok(_)
    ));
    assert_eq!(
        last_by(&world, b),
        ("rounds.acknowledged".into(), "admin".into())
    );
}

/// `yard settle` with no `--by`, through a real surveyor park.
#[test]
fn under_on_settle_is_any_roles_and_carries_its_name() {
    let mut world = enforcing("on-settle", "on");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![yard::types::FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        jobs.script(JobKind::Verify, JobState::Succeeded, verify);
    }
    for _ in 0..10 {
        let events = world.store.events(a).unwrap();
        if events.last().is_some_and(|last| last.name == "parked") {
            break;
        }
        world.tick();
        world.clock.advance(WAIT);
        world.pr_green_at_pushed_head();
    }
    let events = world.store.events(a).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "surveyor");

    let args = ["settle", "t-1", "1", "--text", "It refuses."];
    let lane = lane_token(&world, a);
    let error = refusal(ask_as(&world, &args, own() + 3, Some(&lane)));
    assert!(error.contains("may not settle findings"), "{error}");
    assert_eq!(world.last_event(a), "parked");

    // Any role settles, not only the surveyor the park went to.
    let switchyard = role_token(&world, "switchyard");
    let settled = ask_as(&world, &args, role_uid(), Some(&switchyard));
    assert!(matches!(settled, Response::Ok(_)), "{settled:?}");
    assert_eq!(last_by(&world, a), ("unparked".into(), "switchyard".into()));
}

/// A charter, the authority file every brief carries before it and the
/// auto-mode rules an activation launches with, written to temp files: the
/// charter's path, to remove, and the `[roles]` and `[roles.coordinator]`
/// tables that name them.
pub(super) fn coordinator_role(name: &str) -> (std::path::PathBuf, String) {
    let charter = hermetic::temp_path(&format!("{name}-charter.md"));
    std::fs::write(
        &charter,
        "# Coordinator\n\n## May decide\n\n- Its own lane.\n",
    )
    .unwrap();
    let authority = hermetic::temp_path(&format!("{name}-authority.md"));
    std::fs::write(&authority, "# Authority\n\nThe owner's rules.\n").unwrap();
    let rules = hermetic::temp_path(&format!("{name}-auto-mode.json"));
    std::fs::write(&rules, r#"{"autoMode":{"environment":[],"allow":[]}}"#).unwrap();
    let tables = format!(
        "\n[roles]\nstandup_chair = \"surveyor\"\nauthority = {:?}\nauto_mode_rules = {:?}\n\n[roles.coordinator]\n\
         charter = {:?}\nmax_tokens_per_day = 1000000\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
        authority.display().to_string(),
        rules.display().to_string(),
        charter.display().to_string()
    );
    (charter, tables)
}

/// [`enforcing`] under `on`, with `tables` added to the config.
pub(super) fn enforcing_with(name: &str, tables: &str) -> World {
    let tables = tables.replace(
        "[roles.coordinator]\n",
        "[roles.coordinator]\naccount = \"yard-test-coordinator\"\n",
    );
    let world = World::with(name, move |text| {
        let text = text.replacen("enforce = \"off\"", "enforce = \"on\"", 1);
        let text = text
            .replacen(
                "builds = 1\n",
                "builds = 1\nworker_token = \"keys/lane.token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        text + &tables
    });
    connect_worker(world)
}

/// Identities ticket 17: a role named only in the config holds every role
/// command. It settles, closes, pauses, raises a cap, cancels a job and
/// moves another role's park.
#[test]
fn a_role_named_only_in_the_config_holds_every_role_command() {
    let mut world = enforcing_with("on-config-role", "\n[roles.coordinator]\n");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![yard::types::FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        jobs.script(JobKind::Verify, JobState::Succeeded, verify);
    }
    for _ in 0..10 {
        let events = world.store.events(a).unwrap();
        if events.last().is_some_and(|last| last.name == "parked") {
            break;
        }
        world.tick();
        world.clock.advance(WAIT);
        world.pr_green_at_pushed_head();
    }
    assert_eq!(world.last_event(a), "parked");
    let token = role_token(&world, "coordinator");
    assert!(token.starts_with("yard_role_"));
    let ok = |args: &[&str]| match ask_as(&world, args, role_uid(), Some(&token)) {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{args:?}: {error}"),
    };

    // It posts, as before; records carry the bare name.
    let posted = ok(&[
        "post",
        "--from",
        "coordinator",
        "--to",
        "all",
        "--kind",
        "post",
        "--text",
        "Hello.",
    ]);
    assert_eq!(posted.value["sender"], "coordinator");

    // It settles the park that went to surveyor.
    ok(&["settle", "t-1", "1", "--text", "It refuses."]);
    assert_eq!(
        last_by(&world, a),
        ("unparked".into(), "coordinator".into())
    );

    // It moves flywheel's park to switchyard.
    let b = world.ticket("b", TicketKind::Task);
    park(&world, b, "job_failed");
    ok(&[
        "park",
        "move",
        "t-2",
        "--to",
        "switchyard",
        "--why",
        "a runner is down",
    ]);
    let moved = world.store.events(b).unwrap();
    let moved = moved.last().unwrap();
    assert_eq!(moved.name, "park.moved");
    assert_eq!(moved.payload["by"], "coordinator");

    // It closes a ticket.
    ok(&["ticket", "close", "t-2", "--note", "split"]);
    assert_eq!(
        last_by(&world, b),
        ("close.requested".into(), "coordinator".into())
    );

    // It cancels a running job.
    let c = world.ticket("c", TicketKind::Task);
    let run = world.store.start_run(c, "lane-host").unwrap();
    let job = world.store.new_job(run, c, JobKind::Build).unwrap();
    ok(&["job", "cancel", "t-3", "--why", "the wrong approach"]);
    let stopped = world.store.events(c).unwrap();
    let stopped = stopped.last().unwrap();
    assert_eq!(stopped.name, "job.stopped");
    assert_eq!(stopped.payload["job"], job.id.0);
    assert_eq!(stopped.payload["by"], "coordinator");
    assert_eq!(stopped.payload["why"], "the wrong approach");

    // It raises a cap.
    ok(&["caps", "--host", "lane-host", "--lanes", "5"]);
    assert_eq!(
        world.store.caps("lane-host").unwrap(),
        Some(Caps {
            lanes: 5,
            builds: 1
        })
    );

    // It pauses, and resumes its own pause with no reason.
    ok(&["pause", "--reason", "maintenance"]);
    assert_eq!(
        world.shared.lock().paused_by.as_deref(),
        Some("coordinator")
    );
    ok(&["resume"]);
    assert!(!world.shared.lock().paused);
}

/// Identities ticket 17, ruling 2: a role lifts any pause but the owner's.
/// Lifting another name's pause needs `--why`, is recorded with it, and is
/// reported to the pauser when the pauser is a role.
#[test]
fn a_role_resumes_another_names_pause_with_a_reason_but_not_the_owners() {
    use yard::store::{PostFilter, PostKind};

    let world = enforcing_with("on-resume", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let as_role = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&token));
    let pause = |by: &str| {
        let mut state = world.shared.lock();
        state.paused = true;
        state.pause_reason = Some("maintenance".to_string());
        state.paused_by = Some(by.to_string());
    };

    pause("owner");
    let error = refusal(as_role(&["resume", "--why", "it is late"]));
    assert!(error.contains("ask the owner"), "{error}");
    assert!(world.shared.lock().paused);

    pause("flywheel");
    let error = refusal(as_role(&["resume"]));
    assert!(error.contains("--why"), "{error}");
    assert!(world.shared.lock().paused);
    let resumed = as_role(&["resume", "--why", "the box is back"]);
    assert!(matches!(resumed, Response::Ok(_)), "{resumed:?}");
    assert!(!world.shared.lock().paused);
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Post),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        // The press to `all` is a `post` too: keep the one to flywheel.
        .filter(|post| post.addressee == "flywheel")
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].sender, "coordinator");
    assert!(
        reports[0].body.contains("the box is back"),
        "{}",
        reports[0].body
    );
    let mut actions = world.store.posts_since(Timestamp(0)).unwrap();
    // A press is the `post` to `all`; the report to flywheel is one too.
    actions.retain(|post| post.kind == PostKind::Post && post.addressee == "all");
    let last = actions.last().unwrap();
    assert_eq!(
        (last.sender.as_str(), last.body.as_str()),
        ("coordinator", "Resumed launching: the box is back")
    );

    // admin's pause: lifted with a reason, and no report, admin being no role.
    pause("admin");
    let resumed = as_role(&["resume", "--why", "done"]);
    assert!(matches!(resumed, Response::Ok(_)), "{resumed:?}");
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "admin",
            after: 0,
            kind: Some(PostKind::Post),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.addressee == "admin")
        .collect::<Vec<_>>();
    assert!(reports.is_empty(), "{reports:?}");
}

/// A second `pause` does not take a pause over: the owner's, or another
/// role's, stays theirs, so a bare `resume` cannot lift it afterwards.
#[test]
fn a_role_cannot_take_over_a_pause_another_name_set_by_pausing_again() {
    let world = enforcing_with("on-pause-takeover", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let as_role = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&token));
    let pause = |by: &str| {
        let mut state = world.shared.lock();
        state.paused = true;
        state.pause_reason = Some("maintenance".to_string());
        state.paused_by = Some(by.to_string());
    };

    pause("owner");
    let error = refusal(as_role(&["pause", "--reason", "mine now"]));
    assert!(error.contains("already paused by owner"), "{error}");
    {
        let state = world.shared.lock();
        assert_eq!(state.paused_by.as_deref(), Some("owner"));
        assert_eq!(state.pause_reason.as_deref(), Some("maintenance"));
    }
    let error = refusal(as_role(&["resume"]));
    assert!(error.contains("ask the owner"), "{error}");
    assert!(world.shared.lock().paused);

    // Another role's pause: a second role's pause leaves it theirs, and the
    // bare resume still needs a reason.
    pause("flywheel");
    let error = refusal(as_role(&["pause"]));
    assert!(error.contains("already paused by flywheel"), "{error}");
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("flywheel"));
    let error = refusal(as_role(&["resume"]));
    assert!(error.contains("--why"), "{error}");
    assert!(world.shared.lock().paused);

    // One's own pause is changed freely.
    pause("coordinator");
    let again = as_role(&["pause", "--reason", "longer"]);
    assert!(matches!(again, Response::Ok(_)), "{again:?}");
    assert_eq!(world.shared.lock().pause_reason.as_deref(), Some("longer"));
}

/// A lane files no ticket with a host mark, under every `enforce` value, as
/// it runs no `ticket mark`: the refusal is not a logged warning under `off`
/// or `warn`, and nothing is filed.
#[test]
fn a_lane_files_no_ticket_with_a_host_mark_under_any_enforce() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("lane-new-host-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let token = lane_token(&world, a);
        let before = world.store.list_tickets().unwrap().len();
        let args = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            "T",
            "--internal",
            "--host",
            "lane-host",
        ];
        let error = refusal(ask_as(&world, &args, own() + 3, Some(&token)));
        assert!(
            error.contains("may not mark a ticket for a host"),
            "{enforce}: {error}"
        );
        assert_eq!(
            world.store.list_tickets().unwrap().len(),
            before,
            "{enforce}"
        );
    }
}

/// t-1562: `work edit` records the role its token names, under every
/// `enforce` value, whatever name the request carries; a lane is refused.
#[test]
fn work_edit_takes_its_writer_from_the_token() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("work-edit-{enforce}"), enforce);
        let flywheel = role_token(&world, "flywheel");
        let open = [
            "work", "open", "--name", "Kiln", "--slug", "kiln", "--scope", "S",
        ];
        let response = ask_as(&world, &open, role_uid(), Some(&flywheel));
        assert!(matches!(response, Response::Ok(_)), "{response:?}");

        let args = [
            "yard", "--config", "c", "work", "edit", "kiln", "--name", "Ovens",
        ];
        let mut command = Cli::try_parse_from(args).unwrap().command;
        yard::cli::set_by(&mut command, "owner", true);
        let request = Request {
            command,
            stdin: String::new(),
            token: Some(flywheel.clone()),
        };
        let response = world.server().answer_from(&request, role_uid());
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        let events = world.store.work_events().unwrap();
        assert_eq!(events[0].payload["by"], "flywheel", "{enforce}");

        let ticket = world.ticket("Fire it", TicketKind::Task);
        let lane = lane_token(&world, ticket);
        let holder = "run@lane-host";
        let hour = Duration::from_secs(3600);
        world.store.claim(ticket, holder, hour).unwrap();
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        let review = world.store.new_job(run, ticket, JobKind::Review).unwrap();
        let reviewer = "yard_reviewer_edit".to_string();
        let hash = yard::service::actor::hash(&reviewer);
        world
            .store
            .issue_reviewer_token(ticket, holder, &hash, &review.key)
            .unwrap();
        let edit = ["work", "edit", "kiln", "--name", "Hearth"];
        for (kind, token) in [("lane", lane), ("reviewer", reviewer)] {
            let error = refusal(ask_as(&world, &edit, role_uid(), Some(&token)));
            let who = format!("{kind}:{ticket} may not edit a channel: only the owner");
            assert!(error.contains(&who), "{enforce}: {error}");
            assert!(error.contains("opened or keeps it"), "{enforce}: {error}");
            assert_eq!(world.store.work("kiln").unwrap().name, "Ovens");
        }
    }
}

/// t-1188: `card withdraw` is held to the caller's own name under every
/// `enforce` value. Another role naming the asker with `--by` is refused and
/// the question stays; the asker's own call, with or without `--by`, works.
#[test]
fn a_forged_by_on_card_withdraw_is_refused_under_every_enforce() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("withdraw-forged-{enforce}"), enforce);
        let ask_question = || {
            world
                .store
                .new_post(&yard::store::NewPost {
                    sender: "surveyor".to_string(),
                    addressee: Some("owner".to_string()),
                    kind: yard::store::PostKind::Question,
                    ticket: None,
                    reply_to: None,
                    body: question("Keep it?"),
                })
                .unwrap()
                .id
        };
        let question = ask_question();
        let id = question.to_string();
        let flywheel = role_token(&world, "flywheel");
        let surveyor = role_token(&world, "surveyor");

        let forged = ["card", "withdraw", &id, "--why", "Moot", "--by", "surveyor"];
        let error = refusal(ask_as(&world, &forged, role_uid(), Some(&flywheel)));
        assert!(
            error.contains("names surveyor but the caller is flywheel"),
            "{enforce}: {error}"
        );
        assert!(world.store.topic(question).unwrap().open, "{enforce}");

        let own_name = ["card", "withdraw", &id, "--why", "Moot", "--by", "surveyor"];
        let response = ask_as(&world, &own_name, role_uid(), Some(&surveyor));
        assert!(
            matches!(response, Response::Ok(_)),
            "{enforce}: {response:?}"
        );
        assert!(!world.store.topic(question).unwrap().open, "{enforce}");

        // With no `--by`, the caller is the asker.
        let second = ask_question();
        let id = second.to_string();
        let bare = ["card", "withdraw", &id, "--why", "Moot"];
        let response = ask_as(&world, &bare, role_uid(), Some(&surveyor));
        assert!(
            matches!(response, Response::Ok(_)),
            "{enforce}: {response:?}"
        );
        assert!(!world.store.topic(second).unwrap().open, "{enforce}");
    }
}
