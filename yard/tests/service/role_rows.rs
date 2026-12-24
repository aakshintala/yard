use super::*;

/// A worktree that cannot be read is not an absent one: `yard job stop`
/// stops nothing and records nothing, rather than a stop with no evidence.
#[test]
fn a_job_stop_whose_worktree_cannot_be_read_stops_nothing() {
    let world = enforcing_with("on-unreadable-worktree", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    world.store.new_job(run, a, JobKind::Build).unwrap();
    let args = ["job", "stop", "t-1", "--why", "wrong approach"];

    world.lanes.git.lock().unwrap().fail_next_state();
    let error = refusal(ask_as(&world, &args, role_uid(), Some(&token)));
    assert!(error.contains("could not be read"), "{error}");
    assert!(error.contains("not a git repository"), "{error}");
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    assert!(world.store.events(a).unwrap().is_empty());
    assert!(world.lanes.jobs.lock().unwrap().stopped().is_empty());

    // A ticket with no worktree is no failure: the stop is recorded with no
    // head and no paths.
    let stopped = ask_as(&world, &args, role_uid(), Some(&token));
    assert!(matches!(stopped, Response::Ok(_)), "{stopped:?}");
    assert_eq!(world.last_event(a), "job.stopped");
}

/// t-431: `yard job stop` and `yard lane stop`, by admin and by a role,
/// succeed once with a reason too long to be a headline and of more than one
/// line: the report to flywheel carries the headline yard builds, "<ticket>
/// was stopped by <actor>: <reason>" cut to 140 bytes, and the whole reason
/// in its body.
#[test]
fn a_stop_by_admin_or_a_role_reports_to_flywheel_with_a_built_headline() {
    use yard::store::{PostFilter, PostKind};

    let world = enforcing_with("on-stop-headline", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let first = "the widget holds four items, which the spec forbids, and this branch \
                 makes it worse with each round it runs; the plan is on the other ticket";
    let why = format!("\n  {first}  \nand a second line for the body");
    let cases = [
        ("job", "admin", None),
        ("job", "coordinator", Some(token.as_str())),
        ("lane", "admin", None),
        ("lane", "coordinator", Some(token.as_str())),
    ];
    for (n, (command, actor, token)) in cases.into_iter().enumerate() {
        let ticket = world.ticket(&format!("t{n}"), TicketKind::Task);
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        world.store.new_job(run, ticket, JobKind::Build).unwrap();
        let id = ticket.to_string();
        let args = [command, "stop", id.as_str(), "--why", why.as_str()];
        let peer = if token.is_some() { role_uid() } else { own() };

        let output = match ask_as(&world, &args, peer, token) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{args:?}: {error}"),
        };

        let said = match command {
            "job" => output.text.starts_with("stopped build job"),
            _ => output.text == format!("Stopped {id}; it is parked"),
        };
        assert!(said, "{command}: {}", output.text);
        assert!(output.notes.is_empty(), "{:?}", output.notes);
        let stops: Vec<_> = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "job.stopped")
            .collect();
        assert_eq!(stops.len(), 1, "{command} by {actor}");
        assert_eq!(stops[0].payload["by"], actor);
        let reports: Vec<_> = world
            .store
            .read_posts(&PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(PostKind::Post),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.ticket == Some(ticket) && post.addressee == "flywheel")
            .collect();
        assert_eq!(reports.len(), 1, "{command} by {actor}: {reports:?}");
        assert_eq!(reports[0].sender, actor);
        let headline = reports[0].headline();
        let reason = headline
            .strip_prefix(&format!("{id} was stopped by {actor}: "))
            .and_then(|rest| rest.strip_suffix('…'))
            .unwrap_or_else(|| panic!("{headline}"));
        assert!(reason.len() > 40 && first.starts_with(reason), "{headline}");
        assert!(headline.len() <= 140, "{headline}");
        assert!(reports[0].body.contains(first), "{}", reports[0].body);
        assert!(reports[0].body.contains("and a second line for the body"));
    }

    // A reason that fits is the headline's whole tail.
    assert_eq!(
        yard::cli::stop_headline(
            yard::types::TicketId(312),
            "admin",
            "duplicate of t-318\nmore"
        ),
        "t-312 was stopped by admin: duplicate of t-318"
    );
}

/// t-431 (D-431-1): a flywheel report that cannot be posted once the stop is
/// recorded is a warning beside the stop's confirmation, exit 0, never an
/// error that invites a retry: `job.stopped` stands once.
#[test]
fn a_stop_whose_report_cannot_be_posted_warns_and_still_succeeds() {
    use yard::store::{PostFilter, PostKind};

    let world = enforcing_with("on-stop-report-fails", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_flywheel_post BEFORE INSERT ON posts
         WHEN NEW.addressee = 'flywheel' AND NEW.kind = 'post'
         BEGIN SELECT RAISE(ABORT, 'database is busy'); END;",
    )
    .unwrap();
    let cases = [
        ("job", "admin", None),
        ("job", "coordinator", Some(token.as_str())),
        ("lane", "admin", None),
        ("lane", "coordinator", Some(token.as_str())),
    ];
    for (n, (command, actor, token)) in cases.into_iter().enumerate() {
        let ticket = world.ticket(&format!("f{n}"), TicketKind::Task);
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        world.store.new_job(run, ticket, JobKind::Build).unwrap();
        let id = ticket.to_string();
        let args = [command, "stop", id.as_str(), "--why", "duplicate of t-318"];
        let peer = if token.is_some() { role_uid() } else { own() };

        let output = match ask_as(&world, &args, peer, token) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{command} by {actor}: {error}"),
        };

        assert_eq!(output.code, 0, "{command} by {actor}");
        let said = match command {
            "job" => output.text.starts_with("stopped build job"),
            _ => output.text == format!("Stopped {id}; it is parked"),
        };
        assert!(said, "{command}: {}", output.text);
        assert_eq!(
            output.notes.len(),
            1,
            "{command} by {actor}: {:?}",
            output.notes
        );
        assert!(
            output.notes[0].contains("report to the role that takes the park was not posted"),
            "{:?}",
            output.notes
        );
        let stops = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "job.stopped")
            .count();
        assert_eq!(stops, 1, "{command} by {actor}");
    }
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
        // The presses to `all` are `post`s too.
        .filter(|post| post.addressee == "flywheel")
        .collect::<Vec<_>>();
    assert!(reports.is_empty(), "{reports:?}");
}

/// A role stops a lane and restarts the workers from the CLI, as the console's
/// buttons do; a lane may not.
#[test]
fn a_role_stops_a_lane_and_restarts_workers_and_a_lane_may_not() {
    let world = enforcing_with("on-lane-stop", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let as_role = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&token));
    let ok = |args: &[&str]| match as_role(args) {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{args:?}: {error}"),
    };
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();

    // A ticket with no live claim is not a lane.
    let error = refusal(as_role(&["lane", "stop", "t-2", "--why", "stuck"]));
    assert!(error.contains("not running"), "{error}");

    // A stop gives its reason.
    let error = refusal(as_role(&["lane", "stop", "t-1", "--why", "  "]));
    assert!(error.contains("--why"), "{error}");
    assert!(world.store.events(a).unwrap().is_empty());

    // A ticket waiting on CI, with no job, is stopped: it parks `stopped`.
    let stopped = ok(&["lane", "stop", "t-1", "--why", "stuck"]);
    assert_eq!(stopped.text, "Stopped t-1; it is parked");
    let events = world.store.events(a).unwrap();
    let parked = events.last().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["reason"], "stopped");
    assert!(
        parked.payload["seen"]
            .as_str()
            .unwrap()
            .contains("coordinator"),
        "{parked:?}"
    );
    let actions: Vec<_> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == yard::store::PostKind::Post)
        .map(|post| (post.sender, post.body))
        .collect();
    assert_eq!(
        actions,
        [("coordinator".to_string(), "Stopped t-1".to_string())]
    );
    let error = refusal(as_role(&["lane", "stop", "t-1", "--why", "stuck"]));
    assert!(error.contains("already parked"), "{error}");

    // The workers: the one this world's lane host runs is sent `restart`.
    let restarted = ok(&["restart", "workers"]);
    assert_eq!(restarted.text, "Restarted the workers on lane-host");
    // A role that is not in the config, and a role with nothing running.
    let error = refusal(as_role(&["restart", "role", "nobody"]));
    assert!(error.contains("no role is named nobody"), "{error}");
    let error = refusal(as_role(&["restart", "role", "coordinator"]));
    assert!(error.contains("nothing running"), "{error}");

    // A lane is refused all three.
    let lane = lane_token(&world, b);
    for args in [
        &["lane", "stop", "t-2", "--why", "stuck"][..],
        &["restart", "workers"],
        &["restart", "role", "coordinator"],
    ] {
        let error = refusal(ask_as(&world, args, own() + 3, Some(&lane)));
        assert!(error.contains("may not"), "{args:?}: {error}");
    }
}

/// Identities ticket 17: what stays refused to a role holding every role
/// command: tokens, the owner's passkeys and another role's rows.
#[test]
fn a_role_is_still_refused_tokens_passkeys_and_another_roles_rows() {
    let world = enforcing_with("on-still-refused", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let refused = |args: &[&str]| refusal(ask_as(&world, args, role_uid(), Some(&token)));
    for args in [
        &["token", "issue", "--identity", "surveyor"][..],
        &["token", "list"],
        &["token", "revoke", "--all"],
        &["owner", "enroll", "--label", "phone"],
    ] {
        refused(args);
    }
    let error = refused(&[
        "lesson",
        "add",
        "--role",
        "flywheel",
        "--kind",
        "fact",
        "--scope",
        "always",
        "--evidence",
        "P-1",
        "--text",
        "x",
    ]);
    assert!(
        error.contains("may not add a lesson for another role"),
        "{error}"
    );
    let error = refused(&[
        "commitment",
        "add",
        "--role",
        "flywheel",
        "--when",
        "ticket:1:closed",
        "--then",
        "T",
    ]);
    assert!(
        error.contains("may not add a commitment for another role"),
        "{error}"
    );
}

/// Console ticket 23: a post reaches a role when the role's own token reads
/// it, with no activation behind the token; a read made for a role by a lane
/// or by admin is not its pick-up.
#[test]
fn a_roles_own_token_picks_a_post_up_and_a_read_for_it_by_another_caller_does_not() {
    let world = enforcing("on-pick-up", "on");
    let as_role = |role: &str, args: &[&str]| {
        let token = role_token(&world, role);
        ask_as(&world, args, role_uid(), Some(&token))
    };
    let posted = as_role(
        "surveyor",
        &[
            "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    );
    let Response::Ok(posted) = posted else {
        panic!("post refused")
    };
    let id = posted.value["id"].as_i64().unwrap();
    let pickups = || world.store.pickups_in(id).unwrap();

    let admin = ask_as(&world, &["read", "--for", "flywheel"], own(), None);
    assert!(matches!(admin, Response::Ok(_)));
    let lane = lane_token(&world, world.ticket("a", TicketKind::Task));
    let by_lane = ask_as(
        &world,
        &["read", "--for", "flywheel"],
        own() + 3,
        Some(&lane),
    );
    assert!(matches!(by_lane, Response::Ok(_)));
    assert!(pickups().is_empty(), "{:?}", pickups());

    let read = as_role("flywheel", &["read", "--id", &id.to_string()]);
    assert!(matches!(read, Response::Ok(_)));
    let held = pickups();
    assert_eq!(held[&id].len(), 1);
    assert_eq!(held[&id][0].role, "flywheel");
}

/// Identities ticket 13: a lane reads the board and posts nothing; a role
/// acts only on its own commitments and lessons; a role that is not a
/// park's taker moves it and unparks it, and the record names that role.
#[test]
fn the_rows_the_later_designs_added_hold_by_the_callers_token() {
    let world = enforcing("on-later-rows", "on");
    let a = world.ticket("a", TicketKind::Task);
    let as_role = |role: &str, args: &[&str]| {
        let token = role_token(&world, role);
        ask_as(&world, args, role_uid(), Some(&token))
    };
    let ok = |role: &str, args: &[&str]| match as_role(role, args) {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{role} {args:?}: {error}"),
    };

    // A lane reads and waits, and is refused a post and a close.
    let lane = lane_token(&world, a);
    let as_lane = |args: &[&str]| ask_as(&world, args, own() + 3, Some(&lane));
    let post = |from: &str| {
        [
            "post", "--from", from, "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ]
        .map(String::from)
    };
    let args = post("lane:t-1");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let error = refusal(as_lane(&args));
    assert!(error.contains("may not post"), "{error}");
    let args = post("surveyor");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let root = ok("surveyor", &args).value["id"].as_i64().unwrap();
    let root = root.to_string();
    let error = refusal(as_lane(&["resolve", &root, "--by", "lane:t-1"]));
    assert!(error.contains("resolve a thread"), "{error}");
    match as_lane(&["read", "--for", "flywheel"]) {
        Response::Ok(read) => assert!(read.text.contains("hi"), "{}", read.text),
        Response::Error(error) => panic!("a lane reads: {error}"),
    }

    // Commitments: surveyor's own, which flywheel may not drop or finish.
    let added = ok(
        "surveyor",
        &[
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            "ticket:1:closed",
            "--then",
            "T",
        ],
    );
    let id = format!("C-{}", added.value["id"].as_i64().unwrap());
    let error = refusal(as_role(
        "flywheel",
        &["commitment", "drop", &id, "--why", "W"],
    ));
    assert!(error.contains("another role's commitment"), "{error}");
    let error = refusal(as_role("flywheel", &["commitment", "done", &id]));
    assert!(error.contains("another role's commitment"), "{error}");
    ok("flywheel", &["commitment", "list", "--role", "surveyor"]);
    ok("surveyor", &["commitment", "drop", &id, "--why", "W"]);
    // Admin adds one for a role, through the service: the name it gives is
    // the role's, not its own.
    let admin = |args: &[&str]| ask_as(&world, args, own(), None);
    match admin(&[
        "commitment",
        "add",
        "--role",
        "surveyor",
        "--when",
        "ticket:1:closed",
        "--then",
        "T",
    ]) {
        Response::Ok(_) => {}
        Response::Error(error) => panic!("admin adds a commitment for a role: {error}"),
    }

    // Lessons: flywheel may not add one for surveyor or retire surveyor's.
    let lesson = |role: &str| {
        [
            "lesson",
            "add",
            "--role",
            role,
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            &format!("P-{root}"),
            "--text",
            "x",
        ]
        .map(String::from)
    };
    let args = lesson("surveyor");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let error = refusal(as_role("flywheel", &args));
    assert!(error.contains("lesson for another role"), "{error}");
    match admin(&args) {
        Response::Ok(_) => {}
        Response::Error(error) => panic!("admin adds a lesson for a role: {error}"),
    }
    let added = ok("surveyor", &args);
    let id = format!("L-{}", added.value["id"].as_i64().unwrap());
    let error = refusal(as_role(
        "flywheel",
        &["lesson", "retire", &id, "--why", "W"],
    ));
    assert!(error.contains("another role's lesson"), "{error}");
    ok("flywheel", &["lesson", "list", "--role", "surveyor"]);
    ok("surveyor", &["lesson", "retire", &id, "--why", "W"]);

    // A park for flywheel: surveyor moves it to switchyard, then unparks it
    // with a note, and both records name surveyor.
    park(&world, a, "job_failed");
    ok(
        "surveyor",
        &["park", "move", "t-1", "--to", "switchyard", "--why", "W"],
    );
    assert_eq!(last_by(&world, a), ("park.moved".into(), "surveyor".into()));
    ok("surveyor", &["unpark", "t-1", "--note", "go on"]);
    assert_eq!(last_by(&world, a), ("unparked".into(), "surveyor".into()));
}

#[test]
fn a_bare_built_in_token_row_is_its_role_and_a_role_that_left_the_config_is_unauthorized() {
    let world = enforcing_with("on-role-rows", "\n[roles.coordinator]\n");
    world.ticket("a", TicketKind::Task);
    let token_row = |identity: &str, token: &str| {
        let new = yard::store::NewToken {
            identity: identity.to_string(),
            hash: yard::service::actor::hash(token),
            scope: json!({}),
            bind_uid: Some(role_uid()),
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        world.store.issue_token(&new, "admin").unwrap();
    };
    // A row issued before roles carried `role:`.
    token_row("surveyor", "yard_role_old_surveyor");
    let tier = ["ticket", "tier", "t-1", "deep"];
    let tiered = ask_as(&world, &tier, role_uid(), Some("yard_role_old_surveyor"));
    assert!(matches!(tiered, Response::Ok(_)), "{tiered:?}");
    assert_eq!(last_by(&world, TicketId(1)).1, "surveyor");
    // A live token whose role is in no config.
    token_row("role:design", "yard_role_design");
    let listed = ask_as(
        &world,
        &["ticket", "list"],
        role_uid(),
        Some("yard_role_design"),
    );
    assert_eq!(refusal(listed), "unauthorized");
}

fn row(world: &World, identity: &str, token: &str) {
    let new = yard::store::NewToken {
        identity: identity.to_string(),
        hash: yard::service::actor::hash(token),
        scope: json!({}),
        bind_uid: Some(role_uid()),
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
}

#[test]
fn a_token_whose_role_left_the_config_is_unauthorized_under_every_enforce_value() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("retired-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        row(&world, "role:design", "yard_role_design");
        let listed = ask_as(
            &world,
            &["ticket", "list"],
            role_uid(),
            Some("yard_role_design"),
        );
        assert_eq!(refusal(listed), "unauthorized", "{enforce}");
    }
}

#[test]
fn a_retired_role_token_is_unauthorized_from_another_uid_too() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("retired-other-uid-{enforce}"), enforce);
        row(&world, "role:design", "yard_role_design");
        let listed = ask_as(
            &world,
            &["ticket", "list"],
            role_uid() + 1,
            Some("yard_role_design"),
        );
        assert_eq!(refusal(listed), "unauthorized", "{enforce}");
    }
}

#[test]
fn a_busy_database_does_not_let_a_retired_role_token_run_unchecked() {
    let world = enforcing("retired-busy", "off");
    row(&world, "role:design", "yard_role_design");
    let lock = rusqlite::Connection::open(&world.config().database).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let response = ask_as(&world, &["pause"], own() + 1, Some("yard_role_design"));
    lock.execute_batch("ROLLBACK").unwrap();
    assert!(matches!(response, Response::Error(_)), "{response:?}");
}

#[test]
fn revoking_a_built_in_role_by_identity_ends_its_bare_and_prefixed_rows() {
    let world = World::new("revoke-legacy-role");
    row(&world, "surveyor", "yard_role_old");
    row(&world, "role:surveyor", "yard_role_new");
    row(&world, "role:flywheel", "yard_role_other");
    let revoked = ask_as(
        &world,
        &["token", "revoke", "--identity", "role:surveyor"],
        own(),
        None,
    );
    let Response::Ok(revoked) = revoked else {
        panic!("{revoked:?}")
    };
    assert_eq!(revoked.text, "revoked 2");
    let live = world.store.live_tokens().unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].identity, "role:flywheel");
}

#[test]
fn completing_a_role_rotation_records_the_bare_role_name() {
    let world = enforcing_with("rotate-role-name", "\n[roles.coordinator]\n");
    let old = role_token(&world, "coordinator");
    let new = issued(ask_as(&world, &["token", "rotate"], role_uid(), Some(&old)));
    let used = ask_as(&world, &["ticket", "list"], role_uid(), Some(&new));
    assert!(matches!(used, Response::Ok(_)), "{used:?}");
    let old_row = world
        .store
        .token_by_hash(&yard::service::actor::hash(&old))
        .unwrap()
        .unwrap();
    assert_eq!(old_row.revoked_by.as_deref(), Some("coordinator"));
    let audit = world.store.audit_rows().unwrap();
    let revoke = audit
        .iter()
        .find(|(_, action, _)| action == "token.revoke")
        .unwrap();
    assert_eq!(revoke.0, "coordinator");
}

/// console-api.md, The board, "Who may post": a lane's post is refused
/// whatever `enforce`, and writes nothing.
#[test]
fn a_lane_token_is_refused_a_post_under_enforce_off() {
    let world = enforcing("off-lane-post", "off");
    let a = world.ticket("a", TicketKind::Task);
    let lane = lane_token(&world, a);
    let error = refusal(ask_as(
        &world,
        &[
            "post", "--from", "lane:t-1", "--to", "flywheel", "--kind", "post", "--text", "hi",
        ],
        own() + 3,
        Some(&lane),
    ));
    assert!(error.contains("may not post"), "{error}");
    assert!(world.store.posts_since(Timestamp(0)).unwrap().is_empty());
}
