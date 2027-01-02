use super::*;

/// A request `yard run <args>` as yardd's server answers it.
fn run_request(world: &World, args: &[&str]) -> Response {
    let args: Vec<&str> = ["yard", "--config", "c", "run"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let request = Request {
        command: Cli::try_parse_from(args).unwrap().command,
        stdin: String::new(),
        token: None,
    };
    world.server().answer(&request)
}

/// A job whose stop is tried again after a restart runs on the host its
/// ticket is placed on, so status and admission count it there.
#[test]
fn a_stop_tried_again_counts_on_the_tickets_placed_host() {
    let mut world = two_hosts("stop-again-host", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(a, "placed", &json!({"host": "far-host"}))
        .unwrap();
    world.shared.lock().unstopped.insert("job-1".to_string(), a);
    // Paused, so no pass over the ticket sets its host: only the retry does.
    world.shared.lock().paused = true;
    world.tick();
    assert_eq!(
        world.shared.lock().on_host.get(&a).map(String::as_str),
        Some("far-host")
    );
}

/// `--holder` is judged against the host `admit` runs the ticket on: the one
/// it is placed on when `--host` is omitted.
#[test]
fn run_holder_is_judged_against_the_placed_host() {
    let world = two_hosts("holder-placed", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(a, "placed", &json!({"host": "far-host"}))
        .unwrap();
    let Response::Error(refused) = run_request(&world, &["t-1", "--holder", "run@lane-host"])
    else {
        panic!("a run as the wrong holder started");
    };
    assert!(
        refused.contains("yardd runs passes on far-host as run@far-host"),
        "{refused}"
    );
    let answer = run_request(&world, &["t-1", "--holder", "run@far-host"]);
    if let Response::Error(refused) = answer {
        assert!(!refused.contains("yardd runs passes on"), "{refused}");
    }
}

/// A pass running on one host counts there only, whichever host holds the
/// claim: admission and placement charge it to the running host, and status
/// counts it once.
#[test]
fn a_pass_running_on_another_host_than_its_claim_counts_on_the_running_host() {
    let world = two_hosts("claim-elsewhere", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    {
        let mut state = world.shared.lock();
        state.running.insert(a);
        state.on_host.insert(a, "far-host".to_string());
    }
    let config = world.config();
    let flying = yard::dispatcher::in_flight(&world.store, config, &world.shared, None).unwrap();
    let hosts: Vec<&str> = flying.iter().map(|(host, _)| host.as_str()).collect();
    assert_eq!(hosts, ["far-host"]);
    let counted = |host: &str| {
        let lanes =
            yard::dispatcher::host_lanes(&world.store, config, &world.shared, host).unwrap();
        lanes.taking.len() + lanes.held_parked.len()
    };
    assert_eq!((counted("lane-host"), counted("far-host")), (0, 1));
}

/// A ready ticket in retry backoff whose repo no connected host lists is
/// still unplaced.
#[test]
fn a_ticket_in_backoff_is_unplaced_when_no_host_lists_its_repo() {
    let mut world = two_hosts("backoff-unplaced", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/other"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .shared
        .lock()
        .not_before
        .insert(a, Duration::from_secs(1 << 30));
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets",
                "why": "no connected host lists example/widgets"}])
    );
}

/// A lane and a non-triage role are refused placement; triage can move the
/// thread and the event names it.
#[test]
fn a_lane_and_non_triage_role_are_refused_placing_a_thread() {
    let world = enforcing("on-place", "on");
    let a = world.ticket("a", TicketKind::Task);
    let ok = |role: &str, args: &[&str]| {
        let token = role_token(&world, role);
        match ask_as(&world, args, role_uid(), Some(&token)) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{args:?}: {error}"),
        }
    };
    ok(
        "flywheel",
        &[
            "work", "open", "--name", "Console", "--slug", "console", "--scope", "S", "--by",
            "flywheel",
        ],
    );
    ok(
        "surveyor",
        &[
            "work", "open", "--name", "Flakes", "--slug", "flakes", "--scope", "S", "--by",
            "surveyor",
        ],
    );
    let root = ok(
        "flywheel",
        &[
            "post", "--from", "flywheel", "--to", "owner", "--kind", "post", "--text", "hi",
            "--work", "flakes", "--key", "t::a",
        ],
    )
    .value["id"]
        .as_i64()
        .unwrap()
        .to_string();
    let place =
        |by: &str| ["topic", "place", &root, "--work", "console", "--by", by].map(String::from);
    let lane = lane_token(&world, a);
    for by in ["flywheel", "switchyard", "surveyor"] {
        let args = place(by);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let error = refusal(ask_as(&world, &args, own() + 3, Some(&lane)));
        assert!(error.contains("only a role or the owner"), "{error}");
    }
    assert_eq!(
        world
            .store
            .work_of(root.parse().unwrap())
            .unwrap()
            .unwrap()
            .slug,
        "flakes"
    );

    let token = role_token(&world, "switchyard");
    let args = place("switchyard");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let error = refusal(ask_as(&world, &args, role_uid(), Some(&token)));
    assert!(
        error.contains("only the triage role (surveyor) or the owner"),
        "{error}"
    );
    assert_eq!(
        world
            .store
            .work_of(root.parse().unwrap())
            .unwrap()
            .unwrap()
            .slug,
        "flakes"
    );

    let token = role_token(&world, "surveyor");
    let args = place("surveyor");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Response::Ok(placed) = ask_as(&world, &args, role_uid(), Some(&token)) else {
        panic!("triage places")
    };
    assert_eq!(placed.text, "Moved from Flakes to Console by surveyor");
}

/// roles.md sections 4 and 9: a role marks a miss on its own post with its
/// own token, recorded with itself as `by`, which the per-day counts split
/// from the misses others mark.
#[test]
fn under_on_a_role_marks_a_miss_on_its_own_post_with_its_own_token() {
    let world = enforcing("on-own-miss", "on");
    let post = world
        .store
        .new_post(&yard::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: yard::store::PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "t-4 is done".to_string(),
        })
        .unwrap();
    let surveyor = role_token(&world, "surveyor");
    let id = format!("P-{}", post.id);
    let args = ["miss", &id, "--kind", "commitment", "--why", "it was not"];
    let marked = ask_as(&world, &args, role_uid(), Some(&surveyor));
    assert!(matches!(marked, Response::Ok(_)), "{marked:?}");
    let others = ["miss", &id, "--kind", "context", "--why", "missed t-3"];
    let marked = ask_as(&world, &others, own(), None);
    assert!(matches!(marked, Response::Ok(_)), "{marked:?}");
    let [day] = world
        .store
        .miss_days("surveyor", yard::types::Timestamp(0))
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!((day.misses_by_role, day.misses_by_others), (1, 1));
}

/// Roles ticket R6, D-170-1: a post written with a running activation's
/// token is stamped with that activation, and `yard activation cost`
/// counts the role's stamped notes that reply to nothing.
#[test]
fn a_post_with_an_activation_token_is_stamped_and_counted_as_an_unprompted_note() {
    let (charter, roles) = coordinator_role("stamp");
    let world = enforcing_with("stamp", &roles);
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let surveyor = role_token(&world, "surveyor");
    let args = [
        "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "look",
    ];
    let Response::Ok(root) = ask_as(&world, &args, role_uid(), Some(&surveyor)) else {
        panic!("the topic was not opened");
    };
    let subject = yard::store::Subject::parse(&format!("post:{}", root.text)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        model: None,
        family: None,
        brief_bytes: 0,
        stable_bytes: 0,
        stable_hash: "0".repeat(16),
        lessons_applied: vec![],
        lessons_left_out: vec![],
        resumes: None,
        prompt_cache: None,
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let role = role_token(&world, "coordinator");
    let post = |token: &str, reply_to: Option<&str>| {
        let mut args = vec!["post", "--from", "coordinator", "--text", "status"];
        match reply_to {
            Some(root) => args.extend(["--kind", "post", "--reply-to", root]),
            None => args.extend(["--kind", "post", "--ask", "surveyor"]),
        }
        match ask_as(&world, &args, role_uid(), Some(token)) {
            Response::Ok(output) => output.text,
            refused => panic!("{refused:?}"),
        }
    };
    let stamped = post("yard_activation_1", None);
    post("yard_activation_1", Some(&stamped));
    post(&role, None);

    let output = world.ask(&["activation", "cost", "--role", "coordinator", "--days", "1"]);
    assert_eq!(output.value[0]["unprompted_notes"], 1, "{}", output.value);
    assert!(
        output.text.contains("unprompted notes 1"),
        "{}",
        output.text
    );
    let _ = std::fs::remove_file(&charter);
}

/// Roles ticket R13: `yard activation cost --quality` prints, for the day,
/// the rounds after the role's unpark with the rulings it counted, and the
/// decision posts replaced by another role, by itself and by the owner,
/// each with its ids; a bad `--day` is refused.
#[test]
fn activation_cost_quality_lists_each_figure_with_its_ids() {
    let world = World::new("quality");
    let id = world.ticket("ruled", TicketKind::Task);
    let store = &world.store;
    let event = |name: &str, payload: serde_json::Value| {
        store.append_event(id, name, &payload).unwrap();
    };
    event("parked", json!({ "reason": "surveyor" }));
    event("unparked", json!({ "by": "flywheel", "ruling": "D-1-1" }));
    (0..3).for_each(|_| event("fix.done", json!({})));
    event("merge.done", json!({}));
    let decide = |sender: &str, replaces: Option<i64>| {
        let new = yard::store::NewPost {
            sender: sender.to_string(),
            addressee: Some("surveyor".to_string()),
            kind: yard::store::PostKind::Decision,
            ticket: Some(id),
            reply_to: None,
            body: format!("{sender} rules."),
        };
        let reach = yard::store::NewReach {
            replaces,
            ..Default::default()
        };
        store.new_post_reaching(&new, Some(&reach)).unwrap().id
    };
    let [other, itself, owner] = [(); 3].map(|_| decide("flywheel", None));
    decide("surveyor", Some(other));
    decide("flywheel", Some(itself));
    decide("owner", Some(owner));
    let today = store.last_days(1).unwrap().remove(0);

    let output = world.ask(&[
        "activation",
        "cost",
        "--quality",
        "--role",
        "flywheel",
        "--day",
        &today,
    ]);
    let text = &output.text;
    assert!(text.starts_with(&format!("flywheel {today}\n")), "{text}");
    assert!(
        text.contains("review rounds after a ruling, median 2 of 1: D-1-1 (2)"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "replaced by another role or the owner within 7 days 2: P-{other} P-{owner}"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("replaced by itself (corrections) 1: P-{itself}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("replaced by the owner 1: P-{owner}")),
        "{text}"
    );
    assert!(text.contains("a D- ruling has no replace path"), "{text}");
    assert_eq!(output.value[0]["rounds_median"], 2.0);
    let error = refused(
        &world,
        &["activation", "cost", "--quality", "--day", "yesterday"],
    );
    assert!(error.contains("yesterday"), "{error}");
}

/// Harness ticket H9: `yard job wait` is for an activation, as `yard job
/// run` is: a role's own token, outside an activation, is refused.
#[test]
fn job_wait_is_refused_to_a_role_token_outside_an_activation() {
    let (charter, roles) = coordinator_role("wait");
    let world = enforcing_with("wait", &roles);
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let opener = role_token(&world, "surveyor");
    let open = [
        "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "look",
    ];
    let Response::Ok(root) = ask_as(&world, &open, role_uid(), Some(&opener)) else {
        panic!("the topic was not opened");
    };
    let subject = yard::store::Subject::parse(&format!("post:{}", root.text)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        stable_hash: "0".repeat(16),
        ..yard::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let coordinator = role_token(&world, "coordinator");
    let wait = ["job", "wait", "7"];
    let refused = refusal(ask_as(&world, &wait, role_uid(), Some(&coordinator)));
    assert!(refused.contains("activation's own token"), "{refused}");
    // With the activation's token it gets past that check.
    let other = match ask_as(&world, &wait, role_uid(), Some("yard_activation_1")) {
        Response::Error(error) => error.text,
        Response::Ok(output) => format!("{output:?}"),
    };
    assert!(!other.contains("activation's own token"), "{other}");
    let _ = std::fs::remove_file(&charter);
}

/// Roles ticket R14: a journal line is written only with an activation's
/// token and stamped from it; a role's token reads only its own lines, and
/// admin reads any.
#[test]
fn a_journal_line_needs_an_activation_token_and_a_role_reads_only_its_own() {
    let (charter, roles) = coordinator_role("journal");
    let world = enforcing_with("journal", &roles);
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let opener = role_token(&world, "surveyor");
    let open = [
        "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "look",
    ];
    let Response::Ok(root) = ask_as(&world, &open, role_uid(), Some(&opener)) else {
        panic!("the topic was not opened");
    };
    let subject = yard::store::Subject::parse(&format!("post:{}", root.text)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        stable_hash: "0".repeat(16),
        ..yard::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let coordinator = role_token(&world, "coordinator");
    let surveyor = role_token(&world, "surveyor");
    let add = ["journal", "add", "--text", "held: surveyor owes the scope"];
    let written = ask_as(&world, &add, role_uid(), Some("yard_activation_1"));
    let Response::Ok(written) = written else {
        panic!("{written:?}")
    };
    assert_eq!(written.text, "J-1");
    assert_eq!(written.value["activation"], id);
    assert_eq!(written.value["session_id"], format!("post:{}", root.text));
    assert!(
        refusal(ask_as(&world, &add, role_uid(), Some(&coordinator)))
            .contains("only from an activation")
    );
    let list = |token: &str, args: &[&str]| ask_as(&world, args, role_uid(), Some(token));
    match list(&coordinator, &["journal", "list"]) {
        Response::Ok(output) => assert_eq!(output.value.as_array().unwrap().len(), 1),
        refused => panic!("{refused:?}"),
    }
    match list(&surveyor, &["journal", "list"]) {
        Response::Ok(output) => assert_eq!(output.value, serde_json::json!([])),
        refused => panic!("{refused:?}"),
    }
    assert!(
        refusal(list(
            &surveyor,
            &["journal", "list", "--role", "coordinator"]
        ))
        .contains("only its own")
    );
    assert!(refusal(list(&surveyor, &["journal", "show", "J-1"])).contains("only its own"));
    let shown = world.ask(&["journal", "show", "J-1"]);
    assert!(shown.text.starts_with("J-1 coordinator"), "{}", shown.text);
    let _ = std::fs::remove_file(&charter);
}

/// Roles ticket R18: a role's token searches and queries the store through
/// yardd, and a lane's is refused both under every `enforce` value.
#[test]
fn a_role_searches_and_queries_the_store_and_a_lane_may_not() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("lookups-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let surveyor = role_token(&world, "surveyor");
        let lane = lane_token(&world, a);
        let note = [
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "the flaky check again",
        ];
        let Response::Ok(_) = ask_as(&world, &note, role_uid(), Some(&surveyor)) else {
            panic!("{enforce}: the note was not posted");
        };
        let ask = |token: &str, args: &[&str]| ask_as(&world, args, role_uid(), Some(token));
        match ask(&surveyor, &["search", "flaky", "--kind", "post"]) {
            Response::Ok(output) => {
                assert_eq!(output.value.as_array().unwrap().len(), 1, "{enforce}");
                assert!(output.text.contains("[flaky]"), "{}", output.text);
            }
            refused => panic!("{enforce}: {refused:?}"),
        }
        match ask(&surveyor, &["query", "SELECT count(*) AS n FROM posts"]) {
            Response::Ok(output) => assert_eq!(output.value["rows"], json!([[1]]), "{enforce}"),
            refused => panic!("{enforce}: {refused:?}"),
        }
        match ask(&surveyor, &["query", "--schema"]) {
            Response::Ok(output) => assert!(output.text.contains("journal_own: id, role")),
            refused => panic!("{enforce}: {refused:?}"),
        }
        let why = refusal(ask(&surveyor, &["query", "SELECT * FROM tokens"]));
        assert!(why.contains("identity table"), "{enforce}: {why}");
        let why = refusal(ask(&surveyor, &["query", "SELECT * FROM journal"]));
        assert!(why.contains("journal_own"), "{enforce}: {why}");
        for args in [
            &["search", "flaky"][..],
            &["query", "SELECT 1"][..],
            &["query", "--schema"][..],
        ] {
            let why = refusal(ask(&lane, args));
            assert!(why.contains("search or query"), "{enforce} {args:?}: {why}");
        }
    }
}

/// Roles ticket R8: under identities enforcement an `improve` activation's
/// token runs only the run's writes. `unpark` is refused, a topic to
/// `owner` is opened and a topic to another role is refused; each refusal
/// is a `refusals` row; a ticket it files records the activation and shows
/// the label `improve` in `yard ticket list`.
#[test]
fn an_improve_token_runs_only_the_runs_writes_and_its_refusals_are_recorded() {
    let (charter, roles) = coordinator_role("improve");
    let world = enforcing_with("improve-scope", &roles);
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let subject = yard::store::Subject::parse("improve").unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        stable_hash: "0".repeat(16),
        ..yard::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let parked = world.ticket("parked", TicketKind::Task);
    let ask = |args: &[&str]| ask_as(&world, args, role_uid(), Some("yard_activation_1"));
    let topic = |flag: &str, to: &str| {
        let text = "t-1 should have been a repo decision";
        ask(&[
            "post",
            "--from",
            "coordinator",
            flag,
            to,
            "--kind",
            "post",
            "--text",
            text,
        ])
    };

    let error = refusal(ask(&["unpark", &parked.to_string(), "--by", "coordinator"]));
    assert!(error.contains("improve activation may not"), "{error}");
    let opened = topic("--to", "owner");
    assert!(matches!(opened, Response::Ok(_)), "{opened:?}");
    let error = refusal(topic("--ask", "surveyor"));
    assert!(error.contains("improve activation posts only"), "{error}");
    // Its own journal (roles.md, section 10): a line, the list and a show.
    let added = ask(&["journal", "add", "--text", "held: owner owes the scope"]);
    assert!(matches!(added, Response::Ok(_)), "{added:?}");
    match ask(&["journal", "list"]) {
        Response::Ok(output) => assert_eq!(output.value.as_array().unwrap().len(), 1),
        refused => panic!("{refused:?}"),
    }
    let shown = ask(&["journal", "show", "J-1"]);
    assert!(matches!(shown, Response::Ok(_)), "{shown:?}");

    let period = store.improve_period("coordinator").unwrap();
    let groups = store.improve_refusals("coordinator", &period).unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    assert!(
        groups.iter().any(|group| group.contains("(R-1; unpark)")),
        "{groups:?}"
    );
    assert!(
        groups.iter().any(|group| group.contains("; post)")),
        "{groups:?}"
    );
    assert!(
        groups
            .iter()
            .all(|group| group.contains(&format!("A-{id}"))),
        "{groups:?}"
    );

    let filed = ask(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "A defect",
        "--as-is",
    ]);
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    let ticket = world
        .store
        .list_tickets()
        .unwrap()
        .into_iter()
        .find(|ticket| ticket.title == "A defect")
        .unwrap();
    assert_eq!(ticket.activation, Some(id));
    assert_eq!(ticket.labels, vec!["improve".to_string()]);
    let listed = world.ask(&["ticket", "list"]);
    assert!(
        listed.text.contains("A defect\tlabels: improve"),
        "{}",
        listed.text
    );
    let _ = std::fs::remove_file(&charter);
}
