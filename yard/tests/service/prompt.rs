use super::*;

/// Harness 12 (F-2036): the supervisor's ask path, whole. A prompt from a
/// session goes through `Asker` to the real `yard activation permission ask`
/// with the activation's token, over the real socket to the server, which
/// stores the request and its post. The owner's answer on the store is what
/// the session gets back; and with no answer the clock passes the wait, the
/// client's next read expires the request, and the session is denied with
/// the expiry message. Nothing here fakes the ask command or its answer.
#[test]
fn a_prompt_goes_from_the_supervisor_through_yardd_to_the_owner_and_back() {
    let (charter, roles) = coordinator_role("perm");
    let world = World::with("perm-real", |text| format!("{text}{roles}"));
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let root = store
        .new_post(&yard::store::NewPost {
            sender: "coordinator".to_string(),
            addressee: Some("owner".to_string()),
            kind: yard::store::PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "go".to_string(),
        })
        .unwrap();
    let subject = yard::store::Subject::parse(&format!("post:{}", root.id)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    store
        .mark_running(
            id,
            &yard::store::Started {
                key: "act-1".to_string(),
                model: None,
                family: None,
                brief_bytes: 0,
                stable_bytes: 0,
                stable_hash: "0".repeat(16),
                lessons_applied: vec![],
                lessons_left_out: vec![],
                resumes: None,
            },
        )
        .unwrap();
    let token = "yard_activation_perm";
    store
        .issue_activation_token(
            id,
            "coordinator",
            &yard::service::actor::hash(token),
            Timestamp(i64::MAX),
        )
        .unwrap();

    // A role's session reaches yardd as its own user, which a test cannot
    // be: the network API takes the same token, on the same commands.
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(30),
    };
    std::thread::spawn(move || console.serve(listener));

    let job_dir = world.dir.join("job");
    std::fs::create_dir_all(&job_dir).unwrap();
    let wait = world.config().owner.permission_wait_secs;
    let asker = || {
        let order = yard::ports::job_runner::permission::PermissionOrder {
            wait_secs: wait,
            ask: Some(
                [
                    "env",
                    &format!("YARD_TOKEN={token}"),
                    &format!("YARD_URL={url}"),
                    env!("CARGO_BIN_EXE_yard"),
                    "activation",
                    "permission",
                    "ask",
                    "--json",
                ]
                .map(str::to_string)
                .to_vec(),
            ),
        };
        yard::ports::job_runner::permission::Asker {
            dir: job_dir.clone(),
            order,
            redactor: yard::session_log::Redactor::new(
                &yard::session_log::LogRules::default(),
                vec![],
                None,
            )
            .unwrap(),
            handle: harness::Handle::default(),
            reason: Arc::new(Mutex::new("I need the build gone".to_string())),
            cutoff: yard::ports::job_runner::permission::CUTOFF,
        }
    };
    let waiting = |count: i64| {
        wait_until("the request is stored", || {
            store
                .permission_events()
                .unwrap()
                .iter()
                .filter(|event| event.0 == "permission.asked")
                .count() as i64
                >= count
        });
        count
    };

    // The owner allows the first.
    let first = std::thread::spawn({
        let asker = asker();
        move || asker.answer(&json!({"tool_name": "Bash", "input": {"command": "rm -rf build"}}))
    });
    let one = waiting(1);
    let request = store.permission_request(one).unwrap();
    assert_eq!(
        (request.state.as_str(), request.activation),
        ("waiting", id)
    );
    assert_eq!(request.reason, "I need the build gone");
    store
        .answer_permission(one, true, None, "owner")
        .expect("the owner's answer");
    assert_eq!(
        first.join().unwrap(),
        json!({"behavior": "allow", "updatedInput": {"command": "rm -rf build"}})
    );

    // Nobody answers the second: the wait passes.
    let second = std::thread::spawn({
        let asker = asker();
        move || asker.answer(&json!({"tool_name": "Bash", "input": {"command": "ls"}}))
    });
    let two = waiting(2);
    assert_eq!(store.permission_request(two).unwrap().state, "waiting");
    world
        .clock
        .advance(Duration::from_secs(wait) + Duration::from_secs(1));
    let answer = second.join().unwrap();
    assert_eq!(answer["behavior"], "deny");
    assert_eq!(
        answer["message"],
        yard::ports::job_runner::permission::expired_message(wait, None)
    );
    let kept = store.permission_request(two).unwrap();
    assert_eq!(
        (kept.state.as_str(), kept.why.as_deref()),
        ("expired", Some("timeout"))
    );
    let events: Vec<String> = store
        .permission_events()
        .unwrap()
        .into_iter()
        .map(|event| event.0)
        .collect();
    assert_eq!(
        events,
        [
            "permission.asked",
            "permission.answered",
            "permission.asked",
            "permission.expired"
        ]
    );
    let _ = std::fs::remove_file(&charter);
}
