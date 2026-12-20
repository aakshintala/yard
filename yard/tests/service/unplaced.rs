use super::*;

#[test]
fn a_ticket_whose_repo_is_not_configured_is_logged_once_and_listed_as_unplaced() {
    let mut world = World::new("unconfigured");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    world
        .dispatcher
        .log_unplaced_to(move |line| sink.lock().unwrap().push(line.to_string()));
    // Filed before its repo left the config; `yard ticket new` refuses it now.
    let new = NewTicket {
        github_issue: None,
        repo: "example/gone".to_string(),
        title: "Orphan".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let orphan = world.store.new_ticket(&new).unwrap().id;

    assert_eq!(world.tick(), []);
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    let why = "repo example/gone is not in the config";
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/gone", "why": why}])
    );
    assert!(
        status
            .text
            .contains(&format!("unplaced: t-1 (example/gone): {why}")),
        "{}",
        status.text
    );
    // Two ticks, one line.
    assert_eq!(
        *lines.lock().unwrap(),
        [format!(
            "yardd: {orphan} (example/gone) is placed nowhere: {why}"
        )]
    );
}

#[test]
fn a_repo_no_host_serves_launches_nowhere_and_shows_as_unplaced() {
    // Both hosts run through workers; neither lists the ticket's repo.
    let mut world = two_hosts("unserved", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/other"]);
    let a = world.ticket("a", TicketKind::Task);

    assert_eq!(world.tick(), []);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, a), None);
    let status = world.ask(&["status"]);
    let why = "no connected host lists example/widgets";
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
    assert!(status.text.contains("unplaced: t-1"), "{}", status.text);
    // A worker host that never connected is down, since no time.
    let hosts = status.value["hosts"].as_array().unwrap();
    assert_eq!(hosts[0]["name"], "lane-host");
    assert_eq!(hosts[0]["connected"], false);
    assert_eq!(hosts[0]["down_since"], json!(null));

    // `yard run --host` on a host that does not list the repo is refused,
    // naming both.
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-1", "--host", "far-host"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a run on a host without the repo started");
    };
    assert!(
        refused.contains("far-host does not list example/widgets"),
        "{refused}"
    );
}

#[test]
fn a_ticket_pinned_to_a_host_that_no_longer_lists_its_repo_is_refused_and_unplaced() {
    let mut world = two_hosts("pinned-unserved", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    // Neither worker lists the repo now; b was placed on far-host earlier.
    let _far = fake_worker(&world.shared, "far-host", &["example/other"]);
    let _lane = fake_worker(&world.shared, "lane-host", &["example/other"]);
    let b = world.ticket("b", TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world.store.append_event(b, "placed", &payload).unwrap();

    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    let why = "no connected host lists example/widgets";
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-1", "--host", "far-host"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a run on a pinned host without the repo started");
    };
    assert!(
        refused.contains("far-host does not list example/widgets"),
        "{refused}"
    );
}

/// Both hosts through workers: far-host's connected and lists only
/// `example/other`; lane-host's never connected.
fn no_host_lists_widgets(name: &str) -> (World, std::net::TcpStream) {
    let world = two_hosts(name, |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let far = fake_worker(&world.shared, "far-host", &["example/other"]);
    (world, far)
}

#[test]
fn a_close_of_a_placed_ticket_runs_on_its_host_though_no_host_lists_its_repo() {
    let (mut world, _far) = no_host_lists_widgets("close-placed");
    let a = world.ticket("a", TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.ask(&["status"]).value["unplaced"], json!([]));
}

#[test]
fn a_paused_tick_still_lists_the_unplaced_tickets() {
    let (mut world, _far) = no_host_lists_widgets("paused-unplaced");
    world.ask(&["pause"]);
    world.ticket("a", TicketKind::Task);

    assert_eq!(world.tick(), []);
    let why = "no connected host lists example/widgets";
    assert_eq!(
        world.ask(&["status"]).value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
}

#[test]
fn a_ticket_placed_on_a_host_gone_from_the_config_waits_and_never_runs_here() {
    // lane-host runs in yardd and lists every repo; gone-host left yard.toml
    // after a was placed there, and a's close was requested.
    let mut world = two_hosts("gone-host", |text| text);
    let a = world.ticket("a", TicketKind::Task);
    let payload = json!({"host": "gone-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), []);
    assert_eq!(world.tick(), []);
    let why = "t-1 is placed on gone-host, which is not in [hosts]: it waits until it is";
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
    assert!(status.text.contains(why), "{}", status.text);
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-1"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a ticket placed on a host gone from the config ran here");
    };
    assert!(refused.contains(why), "{refused}");
}

#[test]
fn a_ticket_with_a_live_claim_on_a_host_gone_from_the_config_is_unplaced() {
    // a holds a live claim on gone-host and is neither ready nor closing;
    // b is placed there and blocked by c.
    let mut world = two_hosts("gone-host-claimed", |text| text);
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    let payload = json!({"host": "gone-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.store.append_event(b, "placed", &payload).unwrap();
    world
        .store
        .claim(a, "run@gone-host", Duration::from_secs(3600))
        .unwrap();
    world.store.block(b, c).unwrap();

    world.tick();
    let unplaced = world.ask(&["status"]).value["unplaced"].clone();
    let ids: Vec<&str> = unplaced
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["ticket"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["t-1", "t-2"], "{unplaced}");
}

#[test]
fn a_connected_worker_that_has_sent_no_capacity_has_no_caps_until_it_does() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("no-capacity-yet", |text| text);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let caps = || {
        yard::dispatcher::apply_caps(&world.store, world.config(), &world.shared, "far-host")
            .unwrap()
    };
    assert_eq!(
        caps(),
        Caps {
            lanes: 0,
            builds: 0
        }
    );
    assert_eq!(world.shared.slots("far-host").cap(), 0);
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        owner_account: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
    });
    assert_eq!(
        caps(),
        Caps {
            lanes: 1,
            builds: 1
        }
    );
}

/// Identities ticket 17: a cap over a worker's `capacity` is kept as asked
/// but takes effect at the capacity, and `yard caps` prints both.
#[test]
fn a_cap_over_a_workers_capacity_takes_effect_at_the_capacity() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let mut world = two_hosts("cap-over-capacity", |text| text);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    connection.receive(Message::Capacity {
        lanes: Some(2),
        builds: Some(3),
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        owner_account: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
    });
    assert!(world.shared.workers.insert(connection));

    let raised = world.ask(&[
        "caps", "--host", "far-host", "--lanes", "9", "--builds", "9",
    ]);

    assert_eq!(
        raised.text,
        "far-host: lanes 9, builds 9, jobs 2; in effect lanes 2, builds 3, jobs 2: the host's ceiling"
    );
    assert_eq!(
        world.store.caps("far-host").unwrap(),
        Some(Caps {
            lanes: 9,
            builds: 9
        })
    );
    assert_eq!(world.shared.slots("far-host").cap(), 3);
    // Work placed on the host: three tickets, and the host runs two.
    world.pending_ci();
    let placed = json!({"host": "far-host"});
    let tickets = ["a", "b", "c"].map(|title| {
        let id = world.ticket(title, TicketKind::Task);
        world.store.append_event(id, "placed", &placed).unwrap();
        id
    });
    let started = world.tick();
    assert_eq!(
        started,
        tickets[..2],
        "the host runs more than its capacity"
    );
    assert_eq!(
        world.store.held_by("run@far-host").unwrap(),
        tickets[..2],
        "a third lane started on the host"
    );
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), tickets[..2]);
    // Lowered under the capacity, the asked cap is the one in effect.
    let lowered = world.ask(&["caps", "--host", "far-host", "--lanes", "1"]);
    assert_eq!(
        lowered.text,
        "far-host: lanes 1, builds 9, jobs 1; in effect lanes 1, builds 3, jobs 1: the host's ceiling"
    );
    let unknown = world.server().answer(&Request {
        command: Cli::try_parse_from([
            "yard", "--config", "c", "caps", "--host", "nowhere", "--lanes", "1",
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    });
    assert!(
        matches!(unknown, Response::Error(ref error) if error.contains("nowhere")),
        "{unknown:?}"
    );
}

#[test]
fn a_build_waits_for_the_first_capacity_of_a_worker_that_connected_between_jobs() {
    use yard::ports::job_runner::remote::Connection;
    let peer = Mutex::new(None);
    let started = pass_with_change_before_the_build(
        "no-capacity-between",
        |_| (),
        |shared, ()| {
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let far = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
            let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
            assert!(shared.workers.insert(connection));
            *peer.lock().unwrap() = Some(far);
        },
    );
    assert_eq!(started.0, [JobKind::Questions]);
}

#[test]
fn a_close_runs_though_its_hosts_lane_ceiling_fell_to_zero() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let mut world = two_hosts("close-no-lane", |text| text);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    connection.receive(Message::Capacity {
        lanes: Some(0),
        builds: None,
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        owner_account: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
    });
    assert!(world.shared.workers.insert(connection));
    let a = world.ticket("a", TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn a_pass_sets_its_hosts_own_build_cap_not_the_first_hosts_or_the_last_ticks() {
    // The first cap `Shared` was given is lane-host's, 1; far-host's own is 3.
    let world = two_hosts("pass-cap", |text| {
        text.replacen(
            "builds = 1\nworker_token = \"keys/far",
            "builds = 3\nworker_token = \"keys/far",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.shared.slots("far-host").cap(), 1);
    let store = Store::open(&world.config().database, world.clock.clone()).unwrap();
    let github = world.lanes.github.lock().unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    let git = world.lanes.git.lock().unwrap();
    let ports = Ports {
        store: &store,
        github: &*github,
        jobs: &*jobs,
        git: &*git,
    };
    run_pass(ports, world.config(), &world.shared, "far-host", a).unwrap();
    assert_eq!(world.shared.slots("far-host").cap(), 3);
    assert_eq!(world.shared.slots("lane-host").cap(), 1);
}

/// The fakes' runner, which runs `then` once, when the first job's result
/// is read: between that job and the pass's next, with no tick between.
struct AfterFirstJob<'a> {
    jobs: &'a FakeJobRunner,
    then: Mutex<Option<Box<dyn FnOnce() + 'a>>>,
}

impl JobRunner for AfterFirstJob<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.jobs.pick(spec)
    }
    fn start(
        &self,
        key: &str,
        spec: &JobSpec,
    ) -> Result<yard::ports::job_runner::JobHandle, yard::ports::PortError> {
        self.jobs.start(key, spec)
    }
    fn find(
        &self,
        key: &str,
    ) -> Result<Option<yard::ports::job_runner::JobHandle>, yard::ports::PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), yard::ports::PortError> {
        self.jobs.stop(key)
    }
    fn wait(
        &self,
        job: &yard::ports::job_runner::JobHandle,
    ) -> Result<JobState, yard::ports::PortError> {
        self.jobs.wait(job)
    }
    fn result(
        &self,
        job: &yard::ports::job_runner::JobHandle,
    ) -> Result<yard::ports::job_runner::JobResult, yard::ports::PortError> {
        let result = self.jobs.result(job);
        if let Some(then) = self.then.lock().unwrap().take() {
            then();
        }
        result
    }
}

/// A worker connection for `host` in `shared` whose `capacity` gives
/// `builds` as its ceiling, inserted as the listener would but without the
/// listener applying it to the host's slots. The peer end is returned.
fn worker_with_ceiling(
    shared: &Shared,
    host: &str,
    builds: Option<u32>,
) -> (
    Arc<yard::ports::job_runner::remote::Connection>,
    std::net::TcpStream,
) {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new(host, tcp.accept().unwrap().0));
    connection.receive(Message::Capacity {
        lanes: None,
        builds,
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        owner_account: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
    });
    assert!(shared.workers.insert(connection.clone()));
    (connection, peer)
}

/// Run one pass over a new ticket on far-host, whose configured build cap
/// is 2 and one of whose slots another pass holds. `before` runs before the
/// pass and `between` after its first job, the questions job, and before its
/// build and check, with no tick between. The kinds of the jobs it started,
/// and the pass's outcome.
fn pass_with_change_before_the_build<T>(
    name: &str,
    before: impl FnOnce(&Shared) -> T,
    between: impl FnOnce(&Shared, &T),
) -> (Vec<JobKind>, String) {
    // A short lease, so a build queued for a slot gives up in a second.
    let world = two_hosts(name, |text| {
        text.replacen("lease_secs = 7200\n", "lease_secs = 2\n", 1)
            .replacen(
                "builds = 1\nworker_token = \"keys/far",
                "builds = 2\nworker_token = \"keys/far",
                1,
            )
    });
    let a = world.ticket("a", TicketKind::Task);
    world.shared.slots("far-host").reserve("another-pass", None);
    let kept = before(&world.shared);
    let store = Store::open(&world.config().database, world.clock.clone()).unwrap();
    let github = world.lanes.github.lock().unwrap();
    let fakes = world.lanes.jobs.lock().unwrap();
    let git = world.lanes.git.lock().unwrap();
    let jobs = AfterFirstJob {
        jobs: &fakes,
        then: Mutex::new(Some(Box::new(|| between(&world.shared, &kept)))),
    };
    let ports = Ports {
        store: &store,
        github: &*github,
        jobs: &jobs,
        git: &*git,
    };
    let report = run_pass(ports, world.config(), &world.shared, "far-host", a).unwrap();
    let kinds = fakes.started().into_iter().map(|spec| spec.kind).collect();
    (kinds, format!("{:?}", report.outcome))
}

#[test]
fn a_build_ceiling_lowered_between_ticks_holds_for_the_next_build_a_running_pass_takes() {
    let started = pass_with_change_before_the_build(
        "lowered",
        |shared| worker_with_ceiling(shared, "far-host", None),
        |_, (connection, _)| {
            // The worker lowers its ceiling to 1, the slot another pass holds.
            connection.receive(yard::worker::protocol::Message::Capacity {
                lanes: None,
                builds: Some(1),
                jobs: None,
                repos: vec!["example/widgets".to_string()],
                only_marked: false,
                owner_account: false,
                refuse_harness: Vec::new(),
                check_env: Vec::new(),
                test_threads: None,
                os: None,
            });
        },
    );
    // A build job takes no slot; the check after it is queued, not started.
    let (started, outcome) = started;
    assert_eq!(started, [JobKind::Questions, JobKind::Build]);
    assert!(outcome.contains("Held"), "{outcome}");
}

#[test]
fn a_newly_connected_hosts_own_build_ceiling_holds_for_the_next_build_taken() {
    let peer = Mutex::new(None);
    let started = pass_with_change_before_the_build(
        "connected",
        |_| (),
        |shared, ()| {
            let (_, connected) = worker_with_ceiling(shared, "far-host", Some(1));
            *peer.lock().unwrap() = Some(connected);
        },
    );
    assert!(peer.lock().unwrap().is_some());
    // A build job takes no slot; the check after it is queued, not started.
    let (started, outcome) = started;
    assert_eq!(started, [JobKind::Questions, JobKind::Build]);
    assert!(outcome.contains("Held"), "{outcome}");
}

#[test]
fn a_pass_that_dies_after_its_worktree_runs_again_on_that_host_and_reuses_it() {
    let mut world = two_hosts("dies", |text| {
        text.replacen("lanes = 1\n", "lanes = 2\n", 1)
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    // lane-host is busy with a, so b goes to far-host, and dies there after
    // its worktree is made.
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .set_caps(
            "lane-host",
            Caps {
                lanes: 1,
                builds: 1,
            },
        )
        .unwrap();
    assert_eq!(world.tick(), [a]);
    let b = world.ticket("b", TicketKind::Task);
    world.lanes.git.lock().unwrap().fail_next_merge_main();
    assert_eq!(world.tick(), [b]);
    let names: Vec<String> = world
        .store
        .events(b)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["placed"]);
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
    assert_eq!(world.lanes.git.lock().unwrap().worktree_calls(), 2);
    // Made once: a's and b's, none made again by the second pass.
    assert_eq!(world.lanes.git.lock().unwrap().worktrees_made(), 2);

    // a is done with lane-host's lane; b's claim lapses. b runs again on
    // far-host though lane-host now has the lane free.
    world
        .store
        .set_caps(
            "lane-host",
            Caps {
                lanes: 2,
                builds: 1,
            },
        )
        .unwrap();
    world
        .clock
        .advance(world.config().lease() + Duration::from_secs(1));
    world.tick();
    let events = world.store.events(b).unwrap();
    let claimed = events.iter().find(|e| e.name == "claim.done").unwrap();
    assert_eq!(claimed.payload["holder"], "run@far-host");
    // One `placed`: the second pass found the host already in the record.
    assert_eq!(events.iter().filter(|e| e.name == "placed").count(), 1);
    let worktree = &claimed.payload["worktree"]["path"];
    let first = yard::ports::git::fake::located(b);
    assert_eq!(worktree, &json!(first.path));
    // The second pass found b's worktree: it was made once and not removed.
    let git = world.lanes.git.lock().unwrap();
    assert_eq!(git.worktree_calls(), 3);
    assert_eq!(git.worktrees_made(), 2);
    assert!(git.removed().is_empty());
}

#[test]
fn a_hosts_caps_are_the_lower_of_yardds_and_its_workers_ceiling() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("ceiling", |text| {
        text.replacen("lanes = 1\n", "lanes = 2\n", 1)
    });
    let caps = |host: &str| {
        yard::dispatcher::caps(&world.store, world.config(), &world.shared, host).unwrap()
    };
    // No worker yet: the config's.
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 1,
            builds: 1
        }
    );
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let ceiling = |lanes, builds| Message::Capacity {
        lanes,
        builds,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        owner_account: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
    };
    connection.receive(ceiling(Some(0), None));
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 0,
            builds: 1
        }
    );
    // A ceiling above yardd's cap leaves it; flywheel's cap in the store
    // counts as yardd's.
    connection.receive(ceiling(Some(5), Some(5)));
    world
        .store
        .set_caps(
            "far-host",
            Caps {
                lanes: 3,
                builds: 2,
            },
        )
        .unwrap();
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 3,
            builds: 2
        }
    );
    connection.receive(ceiling(Some(2), Some(1)));
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 2,
            builds: 1
        }
    );
    assert_eq!(
        caps("lane-host"),
        Caps {
            lanes: 2,
            builds: 1
        }
    );
}

#[test]
fn gh_token_is_refused_for_another_repo_than_the_lane_s_the_review_worker_and_a_role() {
    let world = World::new("gh-token-refusals");
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket("T", TicketKind::Task);
    let token = |identity: &str| {
        issued(ask_as(
            &world,
            &["token", "issue", "--identity", identity],
            own(),
            None,
        ))
    };
    let refused = |args: &[&str], token: &str| match ask_as(&world, args, own() + 1, Some(token)) {
        Response::Error(error) => error,
        Response::Ok(output) => panic!("{args:?} answered {}", output.value),
    };
    // yardd mints lane tokens at launch; this test puts one in the store.
    let lane = "yard_lane_test".to_string();
    let new = yard::store::NewToken {
        identity: format!("lane:{ticket}"),
        hash: yard::service::actor::hash(&lane),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: Some(ticket),
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    let other = refused(&["gh-token", "--repo", "example/other"], &lane);
    assert!(other.contains("other than its ticket's"), "{other}");
    let review = refused(
        &["gh-token", "--repo", "example/widgets"],
        &token("worker:review"),
    );
    assert!(review.contains("worker:review may not"), "{review}");
    // Identities 21: the review worker's token is granted from the receipt
    // of the job it names, for that job's repo only, until the job ends.
    let review_token = token("worker:review");
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let head = yard::types::CommitSha("c1".to_string());
    let nonce = world.store.order_review(&job.key, &head).unwrap();
    let asked = [
        "gh-token",
        "--repo",
        "example/widgets",
        "--job",
        job.key.as_str(),
    ];
    let unreceipted = refused(&asked, &review_token);
    assert!(
        unreceipted.contains("worker:review may not"),
        "{unreceipted}"
    );
    let answer = yard::store::ReviewAnswer {
        key: job.key.clone(),
        nonce,
        head: head.0.clone(),
    };
    let how = yard::store::ReceiptAnswer::Started;
    world
        .store
        .record_receipt(&answer, how, "worker:review@test", 1)
        .unwrap()
        .unwrap();
    let elsewhere = [
        "gh-token",
        "--repo",
        "example/other",
        "--job",
        job.key.as_str(),
    ];
    refused(&elsewhere, &review_token);
    // Admitted: this world has no App key to mint with, which is the only
    // thing that stops it.
    let Response::Error(minting) = ask_as(&world, &asked, own() + 1, Some(&review_token)) else {
        panic!("minted with no App key");
    };
    assert!(minting.contains("the key for the agents App"), "{minting}");
    world
        .store
        .finish_job(
            job.id,
            yard::ports::job_runner::JobState::Succeeded,
            "",
            None,
        )
        .unwrap();
    let ended = refused(&asked, &review_token);
    assert!(ended.contains("worker:review may not"), "{ended}");
    let surveyor = issued(ask_as(
        &world,
        &[
            "token",
            "issue",
            "--identity",
            "role:surveyor",
            "--bind-uid",
            &(own() + 1).to_string(),
        ],
        own(),
        None,
    ));
    let role = refused(&["gh-token", "--repo", "example/widgets"], &surveyor);
    assert!(role.contains("surveyor may not"), "{role}");
    // Admin may ask for any repo the config names, and no other.
    let Response::Error(unknown) = ask_as(
        &world,
        &["gh-token", "--repo", "example/other"],
        own(),
        None,
    ) else {
        panic!("a token for a repo yard does not serve");
    };
    assert!(unknown.contains("not a repo yard serves"), "{unknown}");
    // Every request above, the ones admission refused too, left one row with
    // its actor, repo and outcome.
    let rows: Vec<_> = world
        .store
        .github_calls(yard::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|(_, call)| (call.actor.unwrap(), call.route, call.outcome.unwrap()))
        .collect();
    let row =
        |actor: String, repo: &str, outcome: &str| (actor, repo.to_string(), outcome.to_string());
    assert_eq!(
        rows,
        [
            row(format!("lane:{ticket}"), "example/other", "refused"),
            row("worker:review".to_string(), "example/widgets", "refused"),
            row("worker:review".to_string(), "example/widgets", "refused"),
            row("worker:review".to_string(), "example/other", "refused"),
            row(
                "worker:review".to_string(),
                "example/widgets",
                "github_error"
            ),
            row("worker:review".to_string(), "example/widgets", "refused"),
            row("surveyor".to_string(), "example/widgets", "refused"),
            row("admin".to_string(), "example/other", "unconfigured"),
        ]
    );
}
