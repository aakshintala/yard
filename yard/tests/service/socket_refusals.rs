use super::*;

/// Order O1: a lane token is refused any priority, under every `enforce`
/// value, whatever `--by` it types.
#[test]
fn a_lane_token_sets_no_priority_whatever_by_it_names() {
    for enforce in ["warn", "on"] {
        let world = enforcing(&format!("lane-priority-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let lane = lane_token(&world, a);
        let ask = |args: &[&str]| ask_as(&world, args, own() + 3, Some(&lane));
        let set = ["ticket", "priority", "t-1", "low", "--by", "surveyor"];
        assert!(refusal(ask(&set)).contains("may not set a ticket's priority"));
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            "t",
            "--priority",
            "low",
        ];
        assert!(refusal(ask(&new)).contains("may not set a ticket's priority"));
        assert!(world.store.events(a).unwrap().is_empty());
        assert_eq!(world.store.list_tickets().unwrap().len(), 1);
    }
}

#[test]
fn under_on_a_lane_unparks_only_its_own_ticket_and_only_a_park_that_is_no_brake() {
    let world = enforcing("on-lane-unpark", "on");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let lane = lane_token(&world, a);
    let unpark = |ticket: &str| ask_as(&world, &["unpark", ticket], own() + 3, Some(&lane));

    // Nothing parked: nothing for a lane to lift.
    assert!(refusal(unpark("t-1")).contains("not a park a lane may lift"));
    for reason in [
        "job_failed",
        "merge_conflict",
        "ci_failed",
        "head_moved",
        "pass_failed",
    ] {
        park(&world, a, reason);
        let response = unpark("t-1");
        assert!(
            matches!(response, Response::Ok(_)),
            "{reason}: {response:?}"
        );
        assert_eq!(last_by(&world, a), ("unparked".into(), "lane:t-1".into()));
    }
    for reason in [
        "round_limit",
        "questions",
        "surveyor",
        "ci_missing",
        "pr_closed",
        "no_progress",
    ] {
        park(&world, a, reason);
        let error = refusal(unpark("t-1"));
        assert!(
            error.contains("not a park a lane may lift"),
            "{reason}: {error}"
        );
        assert_eq!(world.last_event(a), "parked");
    }
    // A spend stop after a park a lane could lift is still a brake.
    park(&world, a, "ci_failed");
    let stop = json!({"tokens": 9, "median_tokens": 1});
    world.store.append_event(a, "spend.stopped", &stop).unwrap();
    assert!(matches!(unpark("t-1"), Response::Error(_)));
    // Another lane's ticket, whatever its park.
    park(&world, b, "ci_failed");
    let error = refusal(unpark("t-2"));
    assert!(error.contains("other than its own"), "{error}");
    assert_eq!(world.last_event(b), "parked");
    // A role lifts any of them.
    let flywheel = role_token(&world, "flywheel");
    let lifted = ask_as(
        &world,
        &["unpark", "t-2", "--why", "go on"],
        role_uid(),
        Some(&flywheel),
    );
    assert!(matches!(lifted, Response::Ok(_)), "{lifted:?}");
}

#[test]
fn under_on_a_holder_is_named_only_by_admin() {
    let world = enforcing("on-holder", "on");
    let a = world.ticket("a", TicketKind::Task);
    let flywheel = role_token(&world, "flywheel");
    let claim = ["claim", "t-1", "--holder", "flywheel", "--lease-secs", "60"];
    let error = refusal(ask_as(&world, &claim, role_uid(), Some(&flywheel)));
    assert!(error.contains("may not claim"), "{error}");
    let run = ["run", "t-1", "--holder", "run@lane-host"];
    let error = refusal(ask_as(&world, &run, role_uid(), Some(&flywheel)));
    assert!(error.contains("--holder is admin only"), "{error}");
    let lane = lane_token(&world, a);
    let error = refusal(ask_as(&world, &run, own() + 3, Some(&lane)));
    assert!(error.contains("--holder is admin only"), "{error}");
    assert!(!world.store.is_claimed(a).unwrap());
    assert!(world.store.events(a).unwrap().is_empty());

    let claimed = ask_as(&world, &claim, own(), None);
    assert!(matches!(claimed, Response::Ok(_)), "{claimed:?}");
    assert_eq!(
        world.store.live_holder(a).unwrap().as_deref(),
        Some("flywheel")
    );
}

#[test]
fn direct_writes_carry_the_uid_whatever_by_says() {
    let world = World::new("direct-by");
    let a = world.ticket("a", TicketKind::Task);
    let path = &world.config_path;
    let direct = format!("direct:{}", own());
    run_cli(&cli(path, &["--direct", "ack", "t-1", "--by", "surveyor"])).unwrap();
    assert_eq!(
        last_by(&world, a),
        ("rounds.acknowledged".into(), direct.clone())
    );
    run_cli(&cli(path, &["--direct", "unpark", "t-1"])).unwrap();
    assert_eq!(last_by(&world, a), ("unparked".into(), direct.clone()));
    run_cli(&cli(path, &["--direct", "ticket", "tier", "t-1", "deep"])).unwrap();
    assert_eq!(last_by(&world, a), ("tier.set".into(), direct.clone()));
    let close = [
        "--direct", "ticket", "close", "t-1", "--note", "split", "--by", "x",
    ];
    run_cli(&cli(path, &close)).unwrap();
    assert_eq!(last_by(&world, a), ("close.requested".into(), direct));
}

#[test]
fn a_question_whose_body_is_not_the_question_object_is_refused_and_nothing_written() {
    let world = World::new("board-question-body");
    let path = &world.config_path;
    let post = |kind: &str, text: &str| {
        run_cli(&cli(
            path,
            &[
                "--direct", "post", "--from", "surveyor", "--to", "owner", "--kind", kind,
                "--text", text,
            ],
        ))
    };
    let mut missing = serde_json::from_str::<serde_json::Value>(&question("Tier?")).unwrap();
    missing.as_object_mut().unwrap().remove("recommendation");
    let mut wrong = serde_json::from_str::<serde_json::Value>(&question("Tier?")).unwrap();
    wrong["keep_list"] = json!("no");
    for bad in [
        "Tier?".to_string(),
        "[]".to_string(),
        missing.to_string(),
        wrong.to_string(),
    ] {
        let error = post("question", &bad).unwrap_err().to_string();
        assert!(
            error.contains("a question's body is a JSON object"),
            "{error}"
        );
    }
    let read = run_cli(&cli(path, &["--direct", "read", "--for", "owner"])).unwrap();
    assert_eq!(read.text, "");
    // Every other kind keeps a plain-text body.
    assert_eq!(post("post", "Tier?").unwrap().text, "1");
    assert_eq!(post("question", &question("Tier?")).unwrap().text, "2");
}

#[test]
fn a_question_option_takes_body_or_for_and_against_and_is_refused_with_neither_or_both() {
    let world = World::new("board-question-options");
    let path = &world.config_path;
    let post = |option: serde_json::Value| {
        let mut body = serde_json::from_str::<serde_json::Value>(&question("Tier?")).unwrap();
        body["options"] = json!([option]);
        run_cli(&cli(
            path,
            &[
                "--direct",
                "post",
                "--from",
                "surveyor",
                "--to",
                "owner",
                "--kind",
                "question",
                "--text",
                &body.to_string(),
            ],
        ))
    };
    let base = || json!({"key": "B", "label": "Wait", "recommended": false});
    let with = |fields: serde_json::Value| {
        let mut option = base();
        option
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        option
    };
    for (bad, says) in [
        (base(), "option B needs body"),
        (with(json!({"for": ["Quick."]})), "option B needs body"),
        (with(json!({"body": []})), "option B has an empty body"),
        (
            with(json!({"body": [], "for": ["Quick."], "against": ["Costly."]})),
            "option B has an empty body",
        ),
        (
            with(json!({"body": ["Prose."], "for": [], "against": []})),
            "option B has both body and for/against",
        ),
        (
            with(json!({"body": ["Prose."], "against": ["No."]})),
            "option B has both body and for/against",
        ),
    ] {
        let error = post(bad).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    }
    let read = run_cli(&cli(path, &["--direct", "read", "--for", "owner"])).unwrap();
    assert_eq!(read.text, "", "a refused question writes nothing");
    let prose = with(json!({"body": ["First paragraph.", "Second paragraph."]}));
    assert_eq!(post(prose).unwrap().text, "1");
    let argued = with(json!({"for": ["Quick."], "against": ["Late."]}));
    assert_eq!(post(argued).unwrap().text, "2");
}

#[test]
fn a_request_over_the_limit_gets_an_error_and_is_not_buffered() {
    use std::io::{BufRead, Write};
    use yard::service::server::MAX_REQUEST;
    let world = World::new("socket-limit");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    // yardd answers once it has read the limit and closes: had it buffered
    // the rest, all 64 MiB would be written.
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    client.set_read_timeout(Some(test_wait::bound())).unwrap();
    // Count what yardd accepted: at most the limit plus the socket's
    // buffers, so it cannot hold more than that.
    let chunk = vec![b'x'; 64 * 1024];
    let mut taken = 0_u64;
    let written = (0..1024).try_for_each(|_| {
        client.write_all(&chunk)?;
        taken += chunk.len() as u64;
        Ok::<_, std::io::Error>(())
    });
    assert!(written.is_err(), "yardd took 64 MiB with no newline");
    assert!(taken < 4 * MAX_REQUEST, "yardd took {taken} bytes");
    let mut line = String::new();
    std::io::BufReader::new(client)
        .read_line(&mut line)
        .unwrap();
    match serde_json::from_str::<Response>(&line).unwrap() {
        Response::Error(error) => assert!(error.contains("over 1048576 bytes"), "{error}"),
        Response::Ok(output) => panic!("answered: {output:?}"),
    }
}

#[test]
fn bind_makes_its_directory_closed_to_others_and_the_socket_0660() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("socket-mode");
    let socket = world.dir.join("run/yard/yardd.sock");
    let _listener = yard::service::bind(&socket, None).unwrap();
    let dir = socket.parent().unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir) & 0o007, 0, "{:o}", mode(dir));
    assert_eq!(mode(&socket), 0o660);
    let left: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn the_socket_refuses_a_post_from_owner_or_admin_and_writes_nothing() {
    let world = World::new("post-owner");
    let asked = ask_as(
        &world,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text",
            &question("Approve?"),
        ],
        own() + 1,
        None,
    );
    assert!(matches!(asked, Response::Ok(_)), "{asked:?}");
    for (from, peer) in [
        ("owner", own() + 1),
        ("owner", own()),
        ("admin", own() + 1),
        ("admin", own()),
    ] {
        let refused = refusal(ask_as(
            &world,
            &[
                "post",
                "--from",
                from,
                "--kind",
                "answer",
                "--reply-to",
                "1",
                "--text",
                "A: approve",
            ],
            peer,
            None,
        ));
        assert!(refused.contains("console"), "{from} as {peer}: {refused}");
    }
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
    let open = world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: None,
            open_questions: true,
        })
        .unwrap();
    assert_eq!(open.len(), 1, "the question is still open: {open:?}");
}

/// What a write as owner could leave: ticket t-1's events, the board's
/// posts, owner's role status and every commitment.
fn written(world: &World) -> (usize, usize, bool, usize) {
    use yard::store::CommitmentState::{Done, Dropped, Fired, Open};
    let all = [Open, Fired, Done, Dropped];
    (
        world.store.events(TicketId(1)).unwrap().len(),
        world.store.posts_since(Timestamp(0)).unwrap().len(),
        world.store.role_status("owner").unwrap().is_some(),
        world.store.commitments(None, &all).unwrap().len(),
    )
}

/// `args`, sent from yardd's uid and from another, under every `enforce`
/// value, after `setup` on a world with ticket t-1: refused as a write as
/// owner, and nothing written.
fn refused_as_owner(name: &str, args: &[&str], setup: impl Fn(&World)) {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("as-owner-{name}-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        setup(&world);
        let before = written(&world);
        for peer in [own(), own() + 1] {
            let error = refusal(ask_as(&world, args, peer, None));
            assert!(
                error.contains("on the socket; the owner writes from the console"),
                "{args:?} as {peer} under {enforce}: {error}"
            );
            assert_eq!(
                written(&world),
                before,
                "{args:?} as {peer} under {enforce}"
            );
        }
    }
}

#[test]
fn the_socket_refuses_a_resolve_by_owner_or_admin_and_the_topic_stays_open() {
    let open_question = |world: &World| {
        let root = yard::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: yard::store::PostKind::Question,
            ticket: None,
            reply_to: None,
            body: question("Approve?"),
        };
        world.store.new_post(&root).unwrap();
    };
    for by in ["owner", "admin"] {
        refused_as_owner(
            &format!("resolve-{by}"),
            &["resolve", "1", "--by", by],
            |world| {
                open_question(world);
            },
        );
    }
    let world = World::new("resolve-owner-open");
    open_question(&world);
    refusal(ask_as(
        &world,
        &["resolve", "1", "--by", "owner"],
        own(),
        None,
    ));
    assert!(world.store.topic(1).unwrap().open);
}

#[test]
fn the_socket_refuses_a_resolve_by_yardd_and_the_park_stays_listed() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("resolve-yardd-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        park(&world, TicketId(1), "job_failed");
        let topic = world.store.parks().unwrap()[0].topic;
        for peer in [own(), own() + 1] {
            let error = refusal(ask_as(
                &world,
                &["resolve", &topic.to_string(), "--by", "yardd"],
                peer,
                None,
            ));
            assert!(error.contains("yardd resolves its own threads"), "{error}");
        }
        assert_eq!(world.store.parks().unwrap().len(), 1, "{enforce}");
    }
}

#[test]
fn the_socket_refuses_an_ack_by_owner() {
    refused_as_owner("ack", &["ack", "t-1", "--by", "owner"], |_| {});
}

#[test]
fn the_socket_refuses_an_unpark_by_owner() {
    refused_as_owner("unpark", &["unpark", "t-1", "--by", "owner"], |world| {
        park(world, TicketId(1), "job_failed");
    });
}

#[test]
fn the_socket_refuses_an_adopt_by_owner() {
    let args = ["adopt", "t-1", "--by", "owner", "--note", "fixed by hand"];
    refused_as_owner("adopt", &args, |world| {
        park(world, TicketId(1), "head_moved");
    });
}

#[test]
fn the_socket_refuses_an_answer_by_owner() {
    let args = ["answer", "t-1", "--by", "owner", "--text", "A: yes"];
    refused_as_owner("answer", &args, |world| {
        park(world, TicketId(1), "questions");
    });
}

#[test]
fn the_socket_refuses_a_settle_by_owner() {
    let args = ["settle", "t-1", "1", "--by", "owner", "--text", "R"];
    refused_as_owner("settle", &args, |world| {
        park(world, TicketId(1), "surveyor");
    });
}

#[test]
fn the_socket_refuses_a_ticket_close_by_owner() {
    let args = ["ticket", "close", "t-1", "--note", "split", "--by", "owner"];
    refused_as_owner("ticket-close", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_ticket_tier_by_owner() {
    let args = ["ticket", "tier", "t-1", "deep", "--by", "owner"];
    refused_as_owner("ticket-tier", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_ticket_priority_by_owner() {
    let args = ["ticket", "priority", "t-1", "low", "--by", "owner"];
    refused_as_owner("ticket-priority", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_ticket_new_priority_by_owner() {
    let args = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "t",
        "--priority",
        "low",
        "--by",
        "owner",
    ];
    refused_as_owner("ticket-new-priority", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_status_for_owner() {
    let args = ["status", "--role", "owner", "--doing", "reviewing"];
    refused_as_owner("status", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_commitment_for_owner() {
    let args = [
        "commitment",
        "add",
        "--role",
        "owner",
        "--when",
        "ticket:1:merged",
        "--then",
        "ship",
    ];
    refused_as_owner("commitment", &args, |_| {});
}

/// A clock that plays another writer: on one chosen reading it tries, once
/// and without waiting, to record a spend stop on t-1 from its own
/// connection.
struct Racing {
    inner: Arc<FakeClock>,
    database: PathBuf,
    calls: AtomicU32,
    fire_at: AtomicU32,
    /// Whether the other writer's stop was written.
    landed: AtomicBool,
}

impl yard::ports::clock::Clock for Racing {
    fn now(&self) -> Timestamp {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.fire_at.load(Ordering::SeqCst) {
            let other = rusqlite::Connection::open(&self.database).unwrap();
            other.busy_timeout(Duration::ZERO).unwrap();
            let stop = other.execute(
                "INSERT INTO events (ticket_id, name, payload, at)
                 VALUES (1, 'spend.stopped', '{}', 0)",
                [],
            );
            self.landed.store(stop.is_ok(), Ordering::SeqCst);
        }
        self.inner.now()
    }
}

/// The table check and the write are one transaction: a spend stop that
/// another writer records after yardd admitted a lane's unpark either comes
/// after the unpark or refuses it. It never sits under the lane's `unparked`.
#[test]
fn under_on_a_brake_recorded_while_a_lane_unparks_is_never_lifted() {
    let world = enforcing("on-unpark-race", "on");
    let a = world.ticket("a", TicketKind::Task);
    let lane = lane_token(&world, a);
    let clock = Arc::new(Racing {
        inner: world.clock.clone(),
        database: world.config().database.clone(),
        calls: AtomicU32::new(0),
        fire_at: AtomicU32::new(0),
        landed: AtomicBool::new(false),
    });
    let server = Server {
        clock: clock.clone(),
        ..world.server()
    };
    let cli = Cli::try_parse_from(["yard", "--config", "c", "unpark", "t-1"]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: Some(lane),
    };
    // Count the clock readings of one unpark: the last is the event's time,
    // read after the table check.
    park(&world, a, "job_failed");
    let response = server.answer_from(&request, own() + 3);
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
    let readings = clock.calls.swap(0, Ordering::SeqCst);
    assert!(readings > 0);

    // The same unpark, with the other writer arriving at that last reading.
    park(&world, a, "job_failed");
    clock.fire_at.store(readings, Ordering::SeqCst);
    let response = server.answer_from(&request, own() + 3);
    assert_eq!(clock.calls.load(Ordering::SeqCst), readings);
    let names: Vec<String> = world
        .store
        .events(a)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    let lifted = names.ends_with(&["spend.stopped".to_string(), "unparked".to_string()]);
    assert!(!lifted, "{names:?}");
    if clock.landed.load(Ordering::SeqCst) {
        assert!(matches!(response, Response::Error(_)), "{response:?}");
    }
}

#[test]
fn a_checked_write_checks_inside_its_transaction_and_writes_nothing_when_refused() {
    let world = World::new("checked-writes");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(60))
        .unwrap();
    // While the check runs, no other connection can write.
    let locked = || {
        let other = rusqlite::Connection::open(&world.config().database).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let written = other.execute("DELETE FROM claims", []);
        assert!(written.is_err(), "another writer got in during the check");
        Ok(())
    };
    let payload = json!({"by": "x"});
    let store = &world.store;
    store
        .append_event_checked(a, "unparked", &payload, locked)
        .unwrap();
    assert_eq!(world.last_event(a), "unparked");
    let no = || Err("no".to_string());
    let refused = store.append_event_checked(a, "unparked", &payload, no);
    assert_eq!(refused.unwrap_err().to_string(), "no");
    let refused = store.request_close_checked(a, "close.requested", &payload, no);
    assert_eq!(refused.unwrap_err().to_string(), "no");
    assert_eq!(store.events(a).unwrap().len(), 1);
    assert!(store.is_claimed(a).unwrap());
    store
        .request_close_checked(a, "close.requested", &payload, locked)
        .unwrap();
    assert_eq!(world.last_event(a), "close.requested");
    assert!(!store.is_claimed(a).unwrap());
}

/// A worker's close is checked against the claim and the record in the
/// transaction that writes it.
#[test]
fn under_on_a_worker_closes_only_a_merged_ticket_its_host_holds() {
    let world = enforcing("on-worker-close", "on");
    let a = world.ticket("a", TicketKind::Task);
    let worker = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:lane-host"],
        own(),
        None,
    ));
    let close = |world: &World| {
        let args = ["ticket", "close", "t-1", "--note", "merged"];
        ask_as(world, &args, own() + 4, Some(&worker))
    };
    let lease = Duration::from_secs(60);
    world.store.claim(a, "run@lane-host", lease).unwrap();
    assert!(refusal(close(&world)).contains("unless it holds its claim and the PR merged"));
    let merged = json!({"pr": 1, "commit": "c0ffee"});
    world.store.append_event(a, "merge.done", &merged).unwrap();
    let closed = close(&world);
    assert!(matches!(closed, Response::Ok(_)), "{closed:?}");
    assert_eq!(
        last_by(&world, a),
        ("close.requested".into(), "worker:lane-host".into())
    );
}

#[test]
fn under_on_a_worker_claims_as_its_host_and_names_no_holder() {
    let world = enforcing("on-worker-claim", "on");
    let a = world.ticket("a", TicketKind::Task);
    let worker = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:lane-host"],
        own(),
        None,
    ));
    let ask = |args: &[&str]| ask_as(&world, args, own() + 4, Some(&worker));
    for holder in ["run@lane-host", "run@elsewhere", "flywheel"] {
        let args = ["claim", "t-1", "--holder", holder, "--lease-secs", "60"];
        let error = refusal(ask(&args));
        assert!(error.contains("--holder is admin only"), "{error}");
    }
    assert!(!world.store.is_claimed(a).unwrap());
    let claimed = ask(&["claim", "t-1", "--lease-secs", "60"]);
    assert!(matches!(claimed, Response::Ok(_)), "{claimed:?}");
    let holder = world.store.live_holder(a).unwrap();
    assert_eq!(holder.as_deref(), Some("run@lane-host"));
    // Admin names one, and has to.
    world.ticket("b", TicketKind::Task);
    let bare = ask_as(&world, &["claim", "t-2", "--lease-secs", "60"], own(), None);
    assert!(refusal(bare).contains("give --holder"));
    let args = ["claim", "t-2", "--holder", "lane-a", "--lease-secs", "60"];
    assert!(matches!(
        ask_as(&world, &args, own(), None),
        Response::Ok(_)
    ));
}

/// Flake and host tickets are filed by the conductor's pass in yardd, never
/// through `ticket new`, so a worker's token creates no ticket of any kind.
#[test]
fn under_on_a_worker_creates_no_ticket_through_the_command() {
    let world = enforcing("on-worker-new", "on");
    let worker = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:lane-host"],
        own(),
        None,
    ));
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--as-is",
    ];
    for kind in ["bug", "task", "sweep"] {
        let args: Vec<&str> = new.iter().copied().chain(["--kind", kind]).collect();
        let error = refusal(ask_as(&world, &args, own() + 4, Some(&worker)));
        assert!(
            error.contains("yardd files flake and host tickets itself"),
            "{error}"
        );
    }
    assert!(world.store.list_tickets().unwrap().is_empty());
    // A role still files one.
    let flywheel = role_token(&world, "flywheel");
    let filed = ask_as(&world, &new, role_uid(), Some(&flywheel));
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
}

/// A ticket's filer is the caller, not a name it types: under `warn` a role
/// that types another role's name is filed under its own, nobody files as
/// yardd, and admin, which may name a role, keeps what it types.
#[test]
fn a_ticket_is_filed_by_its_caller_and_never_by_yardd() {
    let world = enforcing("warn-filer", "warn");
    let flywheel = role_token(&world, "flywheel");
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--as-is",
    ];
    let with = |by: &str| -> Vec<String> {
        new.iter()
            .map(|word| word.to_string())
            .chain(["--by".to_string(), by.to_string()])
            .collect()
    };
    let ask = |by: &str, uid: u32, token: Option<&str>| {
        let args = with(by);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        ask_as(&world, &args, uid, token)
    };
    for (uid, token) in [(role_uid(), Some(flywheel.as_str())), (own(), None)] {
        let error = refusal(ask("yardd", uid, token));
        assert!(error.contains("ticket filed by yardd"), "{error}");
    }
    assert!(world.store.list_tickets().unwrap().is_empty());
    let filed = ask("surveyor", role_uid(), Some(&flywheel));
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    let filed = ask("surveyor", own(), None);
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    let filers: Vec<String> = world
        .store
        .list_tickets()
        .unwrap()
        .into_iter()
        .map(|ticket| ticket.filed_by)
        .collect();
    assert_eq!(filers, ["flywheel", "surveyor"]);
}

/// `yardd` is reserved like `owner`: under every `enforce` value, from
/// admin, another uid and a role, `ticket new --by yardd` is refused and
/// files nothing. yardd's own filing, in the store, still records `yardd`.
#[test]
fn the_socket_refuses_a_ticket_filed_by_yardd_and_yardd_still_files_its_own() {
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--by",
        "yardd",
    ];
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("new-by-yardd-{enforce}"), enforce);
        let flywheel = role_token(&world, "flywheel");
        let peers = [
            (own(), None),
            (own() + 1, None),
            (role_uid(), Some(flywheel.as_str())),
        ];
        for (peer, token) in peers {
            let error = refusal(ask_as(&world, &new, peer, token));
            assert!(
                error.contains("yardd is reserved"),
                "as {peer} under {enforce}: {error}"
            );
        }
        assert!(world.store.list_tickets().unwrap().is_empty(), "{enforce}");
    }
    let world = World::new("new-by-yardd-internal");
    let on = world.ticket("a", TicketKind::Task);
    let lease = Duration::from_secs(60);
    world.store.claim(on, "lane-a", lease).unwrap();
    let held = yard::store::Held {
        ticket: on,
        holder: "lane-a",
        lease,
    };
    let flake = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "Flake".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let filed = world
        .store
        .file_once(held, "flake.filed", &[("t1".to_string(), flake)], &[])
        .unwrap();
    assert_eq!(world.store.ticket(filed[0]).unwrap().filed_by, "yardd");
}

/// A role whose session shares `yardd`'s uid reaches the socket as admin
/// (identities.md): its lane note naming the role it is is accepted and
/// stored under every enforce value; any other mismatched `--from` on a lane
/// post stays refused.
#[test]
fn a_role_sharing_the_uid_may_post_a_lane_note_under_every_enforce() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("lane-note-shared-uid-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        let ask = |from: &str, to: &str, extra: &[&str]| {
            let mut args = vec![
                "post", "--from", from, "--to", to, "--kind", "post", "--text", "go",
            ];
            args.extend(extra);
            ask_as(&world, &args, own(), None)
        };
        let lane = ask("surveyor", "lane", &["--ticket", "t-1"]);
        assert!(matches!(lane, Response::Ok(_)), "{enforce}: {lane:?}");
        let stored = world
            .store
            .posts_from("surveyor", Timestamp(0), &[yard::store::PostKind::Post])
            .unwrap();
        assert_eq!(stored.len(), 1, "{enforce}");
        assert_eq!(stored[0].addressee, "lane", "{enforce}");
        assert_eq!(stored[0].body, "go", "{enforce}");
        assert_eq!(stored[0].ticket, Some(TicketId(1)), "{enforce}");
        // With no job running it waits for the next author-side brief, which
        // carries it once and no brief after that.
        let waiting = world.store.lane_notes_waiting(TicketId(1)).unwrap();
        assert_eq!(
            waiting.iter().map(|n| n.id).collect::<Vec<_>>(),
            [stored[0].id],
            "{enforce}"
        );
        let brief = format!("- P-{} by surveyor: go\n", stored[0].id);
        let carried = world
            .store
            .brief_lane_notes(TicketId(1), "t-1-fix-1-1", &brief)
            .unwrap();
        assert_eq!(carried.len(), 1, "{enforce}");
        assert!(
            world
                .store
                .lane_notes_waiting(TicketId(1))
                .unwrap()
                .is_empty()
        );
        for from in ["admin", "stranger"] {
            let refused = ask(from, "lane", &["--ticket", "t-1"]);
            assert!(
                matches!(refused, Response::Error(_)),
                "{enforce} {from}: {refused:?}"
            );
        }
        // A role naming another role is refused for a role's own caller.
        let surveyor = role_token(&world, "surveyor");
        let args = [
            "post", "--from", "flywheel", "--to", "lane", "--kind", "post", "--text", "go",
            "--ticket", "t-1",
        ];
        let other = ask_as(&world, &args, role_uid(), Some(&surveyor));
        assert!(matches!(other, Response::Error(_)), "{enforce}: {other:?}");
        if enforce != "on" {
            let owner = ask("surveyor", "owner", &[]);
            assert!(matches!(owner, Response::Ok(_)), "{enforce}: {owner:?}");
        }
    }
}
