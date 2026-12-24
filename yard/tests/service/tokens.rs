use super::*;

/// Send `args` as a peer running as `peer`, with `token`.
pub(super) fn ask_as(world: &World, args: &[&str], peer: u32, token: Option<&str>) -> Response {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: token.map(str::to_string),
    };
    world.server().answer_from(&request, peer)
}

pub(super) fn issued(response: Response) -> String {
    match response {
        Response::Ok(output) => output.value["token"].as_str().unwrap().to_string(),
        Response::Error(error) => panic!("{error}"),
    }
}

pub(super) fn refusal(response: Response) -> String {
    match response {
        Response::Error(error) => error.text,
        Response::Ok(output) => panic!("{output:?}"),
    }
}

pub(super) fn own() -> u32 {
    yard::service::actor::own_uid()
}

#[test]
fn an_issued_token_is_printed_once_and_only_its_hash_is_stored() {
    let world = World::new("token-hash");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    assert!(token.starts_with("yard_worker_"), "{token}");
    let hash = yard::service::actor::hash(&token);
    let row = world.store.token_by_hash(&hash).unwrap().unwrap();
    assert_eq!(row.identity, "worker:mac");
    assert_eq!(world.store.audit_rows().unwrap().len(), 1);
    let mut bytes = Vec::new();
    for suffix in ["", "-wal"] {
        let path = format!("{}{suffix}", world.config().database.display());
        bytes.extend(std::fs::read(path).unwrap_or_default());
    }
    let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
    assert!(contains(hash.as_bytes()));
    assert!(!contains(token.as_bytes()));
    // The list never shows a hash.
    let list = ask_as(&world, &["token", "list"], own(), None);
    let Response::Ok(list) = list else { panic!() };
    assert!(!list.value.to_string().contains(&hash));
}

#[test]
fn a_revoked_token_is_refused_on_the_next_request() {
    let world = World::new("token-revoke");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    let rotated = issued(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&token),
    ));
    // The new token's first use completes the rotate and revokes the old one.
    let error = refusal(ask_as(
        &world,
        &["token", "list"],
        own() + 1,
        Some(&rotated),
    ));
    assert_eq!(error, "only admin manages tokens");
    let id = world.store.live_tokens().unwrap()[0].id.to_string();
    ask_as(&world, &["token", "revoke", &id], own(), None);
    let error = refusal(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&rotated),
    ));
    assert_eq!(error, "unauthorized");
    let error = refusal(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&token),
    ));
    assert_eq!(error, "unauthorized");
}

#[test]
fn a_role_token_from_another_uid_is_refused() {
    let world = World::new("token-bind");
    let role = (own() + 1).to_string();
    let args = [
        "token",
        "issue",
        "--identity",
        "role:surveyor",
        "--bind-uid",
        &role,
    ];
    let token = issued(ask_as(&world, &args, own(), None));
    assert!(token.starts_with("yard_role_"));
    let error = refusal(ask_as(
        &world,
        &["token", "rotate"],
        own() + 2,
        Some(&token),
    ));
    assert_eq!(error, "unauthorized");
    let rotated = issued(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&token),
    ));
    let live = world.store.live_tokens().unwrap();
    assert_eq!(
        live.len(),
        2,
        "the old token stays live until the new one is used"
    );
    let new = &live[1];
    assert_eq!(new.replaces, Some(live[0].id));
    assert_eq!(new.bind_uid, Some(own() + 1));
    assert_eq!(new.identity, "role:surveyor");
    assert!(rotated.starts_with("yard_role_"));
}

#[test]
fn a_rotate_whose_reply_is_lost_leaves_the_old_token_live() {
    let world = World::new("token-lost-reply");
    let old = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    // The reply is lost: the caller never sees this token.
    let lost = issued(ask_as(&world, &["token", "rotate"], own() + 1, Some(&old)));
    // The old token still works, and a second rotate replaces the unused one.
    let new = issued(ask_as(&world, &["token", "rotate"], own() + 1, Some(&old)));
    let error = refusal(ask_as(&world, &["token", "rotate"], own() + 1, Some(&lost)));
    assert_eq!(error, "unauthorized");
    // The new token's first use revokes the old one.
    issued(ask_as(&world, &["token", "rotate"], own() + 1, Some(&new)));
    let error = refusal(ask_as(&world, &["token", "rotate"], own() + 1, Some(&old)));
    assert_eq!(error, "unauthorized");
}

#[test]
fn two_concurrent_rotates_of_one_token_leave_one_unused_replacement() {
    let world = World::new("token-race");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:review"],
        own(),
        None,
    ));
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "token", "rotate"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: Some(token),
    };
    let servers = [world.server(), world.server()];
    let responses: Vec<Response> = std::thread::scope(|scope| {
        let rotates: Vec<_> = servers
            .iter()
            .map(|server| scope.spawn(|| server.answer_from(&request, own() + 1)))
            .collect();
        rotates
            .into_iter()
            .map(|rotate| rotate.join().unwrap())
            .collect()
    });
    // Both succeed; the later one revokes the earlier one's unused token, so
    // the old token and one replacement are live.
    let live = world.store.live_tokens().unwrap();
    assert_eq!(live.len(), 2, "{responses:?}");
    assert_eq!(live[1].replaces, Some(live[0].id));
    assert_eq!(live[1].scope, json!({"review": true}));
    let accepted = responses
        .into_iter()
        .map(issued)
        .filter(|token| {
            let hash = yard::service::actor::hash(token);
            world.store.token_by_hash(&hash).unwrap().unwrap().id == live[1].id
        })
        .count();
    assert_eq!(accepted, 1);
}

#[test]
fn a_lane_token_cannot_edit_a_ticket_under_any_enforce_value() {
    for enforce in ["off", "warn"] {
        let world = enforcing(&format!("edit-lane-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let lane = lane_token(&world, a);
        let args = ["ticket", "edit", "t-1", "--at", "1", "--title", "Changed"];
        let error = refusal(ask_as(&world, &args, own() + 3, Some(&lane)));
        assert!(error.contains("edit a ticket"), "{enforce}: {error}");
        assert_eq!(world.store.ticket(a).unwrap().title, "a", "{enforce}");
        assert_eq!(world.store.ticket(a).unwrap().revision, 1, "{enforce}");
    }
}

#[test]
fn token_management_is_admin_only_even_with_enforcement_off() {
    let world = World::new("token-admin");
    let lane = "yard_lane_secret";
    world
        .store
        .issue_token(
            &yard::store::NewToken {
                identity: "lane:t-1".to_string(),
                hash: yard::service::actor::hash(lane),
                scope: json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    for args in [
        &["token", "issue", "--identity", "worker:mac"][..],
        &["token", "list"],
        &["token", "revoke", "--all"],
    ] {
        let error = refusal(ask_as(&world, args, own() + 1, Some(lane)));
        assert!(error.contains("only admin"), "{error}");
    }
    let error = refusal(ask_as(&world, &["token", "rotate"], own() + 1, Some(lane)));
    assert!(error.contains("lane token"), "{error}");
    let error = refusal(ask_as(&world, &["token", "rotate"], own(), None));
    assert!(error.contains("none was sent"), "{error}");
    for name in ["lane:t-1", "admin", "roles", "surveyor", "role:coordinator"] {
        let error = refusal(ask_as(
            &world,
            &["token", "issue", "--identity", name],
            own(),
            None,
        ));
        assert!(error.contains("cannot hold a token"), "{error}");
    }
    // The owner token is held by no uid (t-1211, identities.md): it issues
    // unbound and is refused a bound uid.
    let error = refusal(ask_as(
        &world,
        &[
            "token",
            "issue",
            "--identity",
            "owner",
            "--bind-uid",
            "4242",
        ],
        own(),
        None,
    ));
    assert!(error.contains("owner"), "{error}");
    issued(ask_as(
        &world,
        &["token", "issue", "--identity", "owner"],
        own(),
        None,
    ));
}

#[test]
fn under_off_a_bad_token_on_an_existing_command_runs_as_before() {
    let world = World::new("token-off");
    world.ticket("a", TicketKind::Task);
    for peer in [own(), own() + 1] {
        match ask_as(&world, &["ticket", "list"], peer, Some("yard_role_unknown")) {
            Response::Ok(output) => assert_eq!(output.value.as_array().unwrap().len(), 1),
            Response::Error(error) => panic!("{error}"),
        }
    }
    let error = refusal(ask_as(
        &world,
        &["token", "list"],
        own(),
        Some("yard_role_unknown"),
    ));
    assert_eq!(error, "unauthorized");
}

#[test]
fn a_role_token_needs_a_bound_uid() {
    let world = World::new("token-role-unbound");
    let error = refusal(ask_as(
        &world,
        &["token", "issue", "--identity", "role:surveyor"],
        own(),
        None,
    ));
    assert!(error.contains("--bind-uid"), "{error}");
    assert!(world.store.live_tokens().unwrap().is_empty());
    issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
}

#[test]
fn listing_and_revoking_tokens_leave_audit_rows_and_skip_expired_ones() {
    let world = World::new("token-list-audit");
    issued(ask_as(
        &world,
        &[
            "token",
            "issue",
            "--identity",
            "worker:mac",
            "--expires-days",
            "0",
        ],
        own(),
        None,
    ));
    ask_as(&world, &["token", "list"], own(), None);
    let revoked = ask_as(&world, &["token", "revoke", "--all"], own(), None);
    let Response::Ok(revoked) = revoked else {
        panic!()
    };
    assert_eq!(revoked.text, "revoked 0");
    let actions: Vec<String> = world
        .store
        .audit_rows()
        .unwrap()
        .into_iter()
        .map(|(_, action, _)| action)
        .collect();
    assert_eq!(actions, ["token.issue", "token.list"]);
}

#[test]
fn a_busy_database_does_not_stop_an_existing_command_with_a_valid_token() {
    let world = World::new("token-busy");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    let lock = rusqlite::Connection::open(&world.config().database).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    // `resume` writes nothing to the store; `pause` writes its action post,
    // which a held write lock rightly delays.
    let response = ask_as(&world, &["resume"], own() + 1, Some(&token));
    lock.execute_batch("ROLLBACK").unwrap();
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
}
