use super::*;

/// A lane-host with `lanes` lanes, as many build slots, and `jobs` set in
/// its config when given.
pub(super) fn job_world(name: &str, lanes: u32, jobs: Option<u32>) -> World {
    World::with(name, |text| {
        let text = text
            .replacen("lanes = 2\n", &format!("lanes = {lanes}\n"), 1)
            .replacen("builds = 1\n", &format!("builds = {lanes}\n"), 1);
        match jobs {
            Some(jobs) => text.replacen("# jobs = 2\n", &format!("jobs = {jobs}\n"), 1),
            None => text,
        }
    })
}

impl World {
    /// `tickets` claimed by this host, each with a build running that no
    /// pass waits on, counted as running so no pass starts over them: the
    /// jobs hold their job slots as a restart finds them.
    fn running_jobs(&self, tickets: &[TicketId]) -> Vec<String> {
        let mut keys = Vec::new();
        for ticket in tickets {
            self.store
                .claim(*ticket, "run@lane-host", Duration::from_secs(3600))
                .unwrap();
            keys.push(self.running_build(*ticket));
            self.shared.lock().running.insert(*ticket);
        }
        let jobs = self.lanes.jobs.lock().unwrap();
        yard::service::reserve_unfinished(
            &self.store,
            self.config(),
            "lane-host",
            &self.shared,
            &*jobs,
            None,
            Some(&[]),
        )
        .unwrap();
        keys
    }

    /// Whether any job of `ticket` was started.
    fn started_a_job(&self, ticket: TicketId) -> bool {
        let jobs = self.store.jobs(ticket).unwrap();
        jobs.iter().any(|job| job.handle.is_some())
    }
}

/// worker.md section 6a: with lanes 4 and jobs 2 on one host, four tickets
/// are claimed and two jobs run at once; a ticket waiting on CI holds a
/// lane and no job slot.
#[test]
fn with_lanes_4_and_jobs_2_four_tickets_are_claimed_and_two_jobs_run() {
    let mut world = job_world("job-cap", 4, Some(2));
    world.pending_ci();
    let tickets = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));
    let keys = world.running_jobs(&tickets[..2]);
    let slots = world.shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 2);

    // c and d take the two free lanes; their jobs wait for a job slot.
    assert_eq!(world.tick(), tickets[2..]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), tickets);
    assert_eq!(
        slots.job_tickets(),
        std::collections::BTreeSet::from([tickets[0], tickets[1]])
    );
    // Held: nothing started, no wait condition, no park, and each keeps
    // its lane.
    for held in &tickets[2..] {
        assert!(!world.started_a_job(*held));
        assert_ne!(world.last_event(*held), "parked");
    }
    let status = world.ask(&["status"]);
    assert_eq!(status.value["conditions"], json!([]));
    assert_eq!(status.value["parked"], json!([]));
    assert_eq!(status.value["job_slots"], json!({"in_use": 2, "cap": 2}));
    assert_eq!(
        status.value["lanes"],
        json!({"in_use": 4, "cap": 4, "waiting": 2, "released": 0, "at_merge": 0})
    );
    assert!(
        status
            .text
            .contains("\nlanes: 4 of 4\nwaiting: 2\njobs: 2 of 2\n"),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains("; lanes 4 of 4; waiting 2; jobs 2 of 2;"),
        "{}",
        status.text
    );

    // The two jobs end and their passes go on; every ticket comes to wait
    // on CI, holding its lane and no job slot.
    world.shared.lock().running.clear();
    for key in &keys {
        slots.free_key(key);
    }
    for _ in 0..4 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), tickets);
    for ticket in tickets {
        assert!(world.started_a_job(ticket), "{ticket}");
    }
    assert_eq!(slots.jobs_in_use(), 0);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["lanes"],
        json!({"in_use": 4, "cap": 4, "waiting": 4, "released": 0, "at_merge": 0})
    );
}

/// A job held by a full job cap through many passes records at most one
/// `job.model_picked` or `job.started`, not one per pass.
#[test]
fn a_job_held_by_the_job_cap_records_its_start_once() {
    let mut world = job_world("job-cap-once", 2, Some(1));
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a]);
    assert_eq!(world.tick(), [b]);
    for _ in 0..6 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert!(!world.started_a_job(b));
    let starts = world
        .store
        .events(b)
        .unwrap()
        .iter()
        .filter(|e| e.name == "job.model_picked" || e.name == "job.started")
        .count();
    assert!(starts <= 1, "{starts} starts recorded for a held job");
}

/// The starts recorded for `ticket`: each `job.model_picked` and
/// `job.started` event's model and revision.
fn recorded_starts(world: &World, ticket: TicketId) -> Vec<(Option<String>, i64)> {
    world
        .store
        .events(ticket)
        .unwrap()
        .iter()
        .filter(|e| e.name == "job.model_picked" || e.name == "job.started")
        .map(|e| {
            (
                e.payload["model"].as_str().map(str::to_string),
                e.payload["revision"].as_i64().unwrap(),
            )
        })
        .collect()
}

/// A held job whose selected model changes records the new pick, and only
/// one pick for each model through the passes between.
#[test]
fn a_held_job_records_a_new_pick_when_its_model_changes() {
    let mut world = job_world("job-cap-model", 2, Some(1));
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world
        .lanes
        .jobs
        .lock()
        .unwrap()
        .use_model(JobKind::Questions, "a-1", "a");
    world.running_jobs(&[a]);
    assert_eq!(world.tick(), [b]);
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert!(!world.started_a_job(b));
    let models = |world: &World| -> Vec<Option<String>> {
        recorded_starts(world, b).into_iter().map(|s| s.0).collect()
    };
    assert_eq!(models(&world), [Some("a-1".to_string())]);

    world
        .lanes
        .jobs
        .lock()
        .unwrap()
        .use_model(JobKind::Questions, "a-2", "a");
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert_eq!(
        models(&world),
        [Some("a-1".to_string()), Some("a-2".to_string())]
    );
}

/// A held job whose ticket is edited records a fresh start on the new
/// revision.
#[test]
fn a_held_job_records_a_new_start_when_its_ticket_is_edited() {
    let mut world = job_world("job-cap-revision", 2, Some(1));
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a]);
    assert_eq!(world.tick(), [b]);
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert_eq!(recorded_starts(&world, b).len(), 1);

    let at = world.store.ticket(b).unwrap().revision;
    world
        .store
        .edit_ticket(
            b,
            &yard::store::TicketEdit {
                at: Some(at),
                title: None,
                body: Some("new text"),
                by: "owner",
                running: true,
            },
        )
        .unwrap();
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }
    let starts = recorded_starts(&world, b);
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert_eq!(starts[1].1, at + 1);
}

/// A config with no `jobs` behaves as before: the job cap is the lane cap,
/// so a ticket in each lane runs its job.
#[test]
fn a_config_with_no_jobs_caps_jobs_at_the_lane_cap() {
    let mut world = job_world("no-job-cap", 3, None);
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a, b]);

    assert_eq!(world.tick(), [c]);
    assert!(world.started_a_job(c));
    let status = world.ask(&["status"]);
    assert_eq!(status.value["job_slots"]["cap"], 3);
    let caps = world.ask(&["caps", "--host", "lane-host"]);
    assert_eq!(caps.text, "lane-host: lanes 3, builds 3, jobs 3");
}

/// `yard caps --jobs` lowers the job cap under the config's, and prints the
/// asked and in-effect caps; asked over the config, the config holds.
#[test]
fn yard_caps_sets_the_job_cap_under_the_hosts_ceiling() {
    let mut world = job_world("caps-jobs", 3, Some(2));
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a]);

    let lowered = world.ask(&["caps", "--host", "lane-host", "--jobs", "1"]);
    assert_eq!(lowered.text, "lane-host: lanes 3, builds 3, jobs 1");
    assert_eq!(lowered.value["asked"]["jobs"], 1);
    assert_eq!(lowered.value["effective"]["jobs"], 1);
    assert_eq!(world.tick(), [b]);
    assert!(!world.started_a_job(b));

    let raised = world.ask(&["caps", "--host", "lane-host", "--jobs", "5"]);
    assert_eq!(
        raised.text,
        "lane-host: lanes 3, builds 3, jobs 5; in effect lanes 3, builds 3, jobs 2: the host's ceiling"
    );
    assert_eq!(raised.value["effective"]["jobs"], 2);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b]);
    assert!(world.started_a_job(b));
}

/// `yard caps --jobs` on a host with no caps row stores the job cap and
/// nothing else: the host's lanes and builds stay its config's, so a config
/// raised later is not held down by a value the role never set.
#[test]
fn yard_caps_jobs_alone_stores_no_lane_or_build_cap() {
    let world = job_world("caps-jobs-only", 3, None);
    assert_eq!(world.store.caps("lane-host").unwrap(), None);
    world.ask(&["caps", "--host", "lane-host", "--jobs", "2"]);
    assert_eq!(world.store.job_cap("lane-host").unwrap(), Some(2));
    assert_eq!(world.store.caps("lane-host").unwrap(), None);
    // Setting the lanes stores them, and keeps the job cap.
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    assert_eq!(world.store.job_cap("lane-host").unwrap(), Some(2));
    assert_eq!(world.store.caps("lane-host").unwrap().unwrap().lanes, 2);
}

/// worker.md section 6a: the job cap falls back for each source not given.
#[test]
fn the_job_cap_falls_back_for_each_unset_source() {
    struct Row {
        what: &'static str,
        /// `jobs` in the host's config.
        config: Option<u32>,
        /// `yard caps --jobs`.
        asked: Option<u32>,
        /// The worker's `capacity` (lanes, jobs); `None` for the host in
        /// process.
        capacity: Option<(Option<u32>, Option<u32>)>,
        /// (asked, ceiling, cap in effect).
        want: (Option<u32>, Option<u32>, Option<u32>),
    }
    let rows = [
        Row {
            what: "in process, nothing set: the lane cap",
            config: None,
            asked: None,
            capacity: None,
            want: (Some(3), Some(3), Some(3)),
        },
        Row {
            what: "in process, config jobs",
            config: Some(2),
            asked: None,
            capacity: None,
            want: (Some(2), Some(2), Some(2)),
        },
        Row {
            what: "in process, a role over the config",
            config: Some(2),
            asked: Some(5),
            capacity: None,
            want: (Some(5), Some(2), Some(2)),
        },
        Row {
            what: "in process, a role under the lanes",
            config: None,
            asked: Some(1),
            capacity: None,
            want: (Some(1), Some(3), Some(1)),
        },
        Row {
            what: "worker, no capacity.jobs: capacity.lanes",
            config: None,
            asked: None,
            capacity: Some((Some(2), None)),
            want: (Some(2), Some(2), Some(2)),
        },
        Row {
            what: "worker, capacity.jobs",
            config: None,
            asked: None,
            capacity: Some((Some(2), Some(1))),
            want: (Some(2), Some(1), Some(1)),
        },
        Row {
            what: "worker, config jobs under capacity.jobs",
            config: Some(1),
            asked: None,
            capacity: Some((None, Some(2))),
            want: (Some(1), Some(2), Some(1)),
        },
        Row {
            what: "worker, a role over capacity.jobs",
            config: None,
            asked: Some(5),
            capacity: Some((None, Some(2))),
            want: (Some(5), Some(2), Some(2)),
        },
        Row {
            what: "worker, no ceiling at all: the lane cap",
            config: None,
            asked: None,
            capacity: Some((None, None)),
            want: (Some(3), None, Some(3)),
        },
    ];
    for (n, row) in rows.iter().enumerate() {
        let remote = row.capacity.is_some();
        let host = if remote { "far-host" } else { "lane-host" };
        let world = World::with(&format!("job-fallback-{n}"), |text| {
            let jobs = row
                .config
                .map(|jobs| format!("jobs = {jobs}\n"))
                .unwrap_or_default();
            let text = text.replacen("lanes = 2\n", "lanes = 3\n", 1);
            match remote {
                false => text.replacen("# jobs = 2\n", &jobs, 1),
                true => text
                    .replacen(
                        "\n[github]\n",
                        &format!("\n[hosts.far-host]\nlanes = 3\nbuilds = 1\n{jobs}worker_token = \"keys/far.token\"\n\n[github]\n"),
                        1,
                    )
                    .replacen("[service]\n", "[service]\nworker_listen = \"127.0.0.1:7979\"\n", 1),
            }
        });
        let _peer = row.capacity.map(|(lanes, jobs)| {
            fake_worker_jobs(
                &world.shared,
                host,
                &["example/widgets"],
                lanes,
                jobs,
                false,
            )
        });
        if let Some(asked) = row.asked {
            world.ask(&["caps", "--host", host, "--jobs", &asked.to_string()]);
        }
        let lanes = yard::dispatcher::caps(&world.store, world.config(), &world.shared, host)
            .unwrap()
            .lanes;
        let caps =
            yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, host, lanes)
                .unwrap();
        assert_eq!(
            (caps.asked, caps.ceiling, caps.cap),
            row.want,
            "{}",
            row.what
        );
    }

    // The review worker has no lanes: nothing fills in for its
    // `capacity.jobs`.
    let world = World::new("job-fallback-review");
    let review = "worker:review";
    let _peer = fake_worker_jobs(&world.shared, review, &[], None, None, false);
    let caps =
        yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, review, 0).unwrap();
    assert_eq!((caps.asked, caps.ceiling, caps.cap), (None, None, None));
    let status = world.ask(&["status"]);
    let hosts = status.value["hosts"].as_array().unwrap();
    let entry = hosts.iter().find(|host| host["name"] == review).unwrap();
    assert_eq!(entry["job_slots"], json!({"in_use": 0, "cap": null}));
    assert!(
        status
            .text
            .contains("\nhost worker:review: connected; jobs 0"),
        "{}",
        status.text
    );

    let world = World::new("job-fallback-review-cap");
    let _peer = fake_worker_jobs(&world.shared, review, &[], None, Some(2), false);
    let caps =
        yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, review, 0).unwrap();
    assert_eq!(
        (caps.asked, caps.ceiling, caps.cap),
        (None, Some(2), Some(2))
    );
    let status = world.ask(&["status"]);
    let hosts = status.value["hosts"].as_array().unwrap();
    let entry = hosts.iter().find(|host| host["name"] == review).unwrap();
    assert_eq!(entry["job_slots"], json!({"in_use": 0, "cap": 2}));
}

/// worker.md section 6c: `yard status` shows each host's `test_threads`
/// beside its ceilings: the config's for a host in `yardd`, the worker's own
/// as its `capacity` gave it for a remote one, and nothing until then.
#[test]
fn status_shows_each_hosts_test_threads() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("status-test-threads", |text| text);
    let far = |world: &World| {
        let status = world.ask(&["status"]);
        let hosts = status.value["hosts"].as_array().unwrap().clone();
        let entry = hosts.into_iter().find(|h| h["name"] == "far-host").unwrap();
        (entry["test_threads"].clone(), status.text)
    };
    let (shown, text) = far(&world);
    assert_eq!(shown, json!(null));
    assert!(text.contains("test_threads unknown"), "{text}");

    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: Some(2),
        os: None,
        split: false,
    });
    let (shown, text) = far(&world);
    assert_eq!(shown, json!(2));
    assert!(text.contains("test_threads 2"), "{text}");

    // A host in `yardd` shows the config's value, 4 by default.
    let status = world.ask(&["status"]).value;
    let here = status["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "lane-host")
        .unwrap()
        .clone();
    assert_eq!(here["test_threads"], json!(4));
}

/// settings.md, "Worker files": `yard settings` prints, per host, the
/// worker's version and ceilings as it registered them and the host's
/// `test_threads`; a host in `yardd` gives yardd's own version and the
/// config's `test_threads`, and a worker not connected has neither version
/// nor ceilings.
#[test]
fn settings_prints_each_hosts_worker_version_ceilings_and_test_threads() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("settings-hosts", |text| text);
    let host = |world: &World, name: &str| {
        let settings = world.ask(&["settings"]);
        let hosts = settings.value["hosts"].as_array().unwrap().clone();
        let entry = hosts.into_iter().find(|h| h["name"] == name).unwrap();
        (entry, settings.text)
    };
    let (far, text) = host(&world, "far-host");
    assert_eq!(far["connected"], json!(false));
    assert!(
        text.contains("host far-host: not connected; test_threads unknown"),
        "{text}"
    );

    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    connection.set_version("9.8.7");
    assert!(world.shared.workers.insert(connection.clone()));
    connection.receive(Message::Capacity {
        lanes: Some(2),
        builds: Some(1),
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: Some(3),
        os: None,
        split: false,
    });
    let (far, text) = host(&world, "far-host");
    assert_eq!(far["version"], json!("9.8.7"));
    assert_eq!(
        far["ceilings"],
        json!({"lanes": 2, "builds": 1, "jobs": null})
    );
    assert_eq!(far["test_threads"], json!(3));
    assert!(
        text.contains(
            "host far-host: connected, worker version 9.8.7; ceilings lanes 2, builds 1, \
             jobs none; test_threads 3"
        ),
        "{text}"
    );

    let (here, text) = host(&world, "lane-host");
    assert_eq!(here["in_process"], json!(true));
    assert_eq!(here["test_threads"], json!(4));
    assert!(
        text.contains("host lane-host: runs in yardd, version "),
        "{text}"
    );
}

/// worker.md section 6a (D-340-2): `yardd` keeps the waiting set in memory,
/// so after a restart it is empty and a free job slot goes to the first
/// ticket to ask, though an urgent one that has not asked yet ranks above it.
#[test]
fn after_a_restart_the_first_ticket_to_ask_gets_the_free_job_slot() {
    let mut world = job_world("restart-order", 2, Some(1));
    world.pending_ci();
    let [older, urgent] = ["older", "urgent"].map(|title| world.ticket(title, TicketKind::Task));
    set_priority(&world, urgent, "urgent", Some("a user is down"));
    for ticket in [older, urgent] {
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
    }
    assert_eq!(world.tick(), [older, urgent]);
    assert!(world.started_a_job(older), "the first to ask has the slot");
}

/// worker.md section 6a: a review worker connected that has sent no
/// `capacity` yet has a job cap of zero, not none: after a restart the job it
/// still runs holds a slot, and no second job is admitted over the cap its
/// `capacity.jobs` then gives. With `capacity` sent and `jobs` unset it has
/// none.
#[test]
fn a_review_worker_that_has_sent_no_capacity_admits_no_job() {
    use yard::ports::job_runner::remote::Connection;
    use yard::service::gate::{JobAsk, Rank};
    use yard::worker::protocol::Message;
    let world = World::new("review-no-capacity");
    let review = "worker:review";
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (stream, _) = tcp.accept().unwrap();
    let connection = Arc::new(Connection::new(review, stream));
    assert!(world.shared.workers.insert(connection.clone()));
    let ask = |ticket| JobAsk {
        ticket: Some(TicketId(ticket)),
        repo: "example/repo".to_string(),
        fix: false,
    };
    let rank = |ticket| Rank {
        level: yard::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: TicketId(ticket),
    };
    let take = |ticket: i64, key: &str| {
        world
            .shared
            .slots(review)
            .take_job(key, &ask(ticket), rank(ticket), &Default::default())
    };
    // The job from before the restart holds a slot.
    world.shared.slots(review).reserve_job("old", None, ask(1));
    yard::dispatcher::apply_review_job_cap(&world.shared);
    let caps =
        yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, review, 0).unwrap();
    assert_eq!(caps.cap, Some(0));
    assert!(take(2, "new").is_err(), "no job over an unknown cap");
    // Its capacity gives two: one more job fits, and no more.
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: Some(2),
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    yard::dispatcher::apply_review_job_cap(&world.shared);
    assert!(take(2, "new").is_ok());
    assert!(take(3, "third").is_err());
    // With `capacity` sent and no `jobs`, there is no cap.
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    yard::dispatcher::apply_review_job_cap(&world.shared);
    assert!(take(3, "third").is_ok());
}

/// D-340-3: a pass reading the review worker's `capacity.jobs` cannot apply
/// that reading after a newer one was applied. The test holds the caps lock as
/// a pass in the middle of its read-and-set does: an older pass started now
/// must wait for it, then read the newer `capacity`.
#[test]
fn an_older_review_cap_reading_does_not_overwrite_a_newer_one() {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use yard::ports::job_runner::remote::Connection;
    use yard::service::gate::{JobAsk, Rank};
    use yard::worker::protocol::Message;
    let world = World::new("review-cap-interleave");
    let review = "worker:review";
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new(review, tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let capacity = |jobs| Message::Capacity {
        lanes: None,
        builds: None,
        jobs: Some(jobs),
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    };
    let take = |ticket: i64, key: &str| {
        world.shared.slots(review).take_job(
            key,
            &JobAsk {
                ticket: Some(TicketId(ticket)),
                repo: "example/repo".to_string(),
                fix: false,
            },
            Rank {
                level: yard::types::Priority::Normal,
                not_fix: true,
                fixes_main_at: None,
                urgent_at: None,
                unmarked: true,
                unclaimed: false,
                claimed_at: None,
                ticket: TicketId(ticket),
            },
            &Default::default(),
        )
    };
    connection.receive(capacity(2));
    yard::dispatcher::apply_review_job_cap(&world.shared);

    let held = world.shared.caps_guard();
    let (done, finished) = channel();
    let older = {
        let shared = world.shared.clone();
        std::thread::spawn(move || {
            yard::dispatcher::apply_review_job_cap(&shared);
            done.send(()).unwrap();
        })
    };
    assert_eq!(
        finished.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout),
        "a pass read and set the cap while another held the caps lock"
    );
    // The worker lowers its ceiling and that is applied before the older
    // pass goes on.
    connection.receive(capacity(1));
    world.shared.slots(review).set_job_caps(Some(1), Some(1));
    drop(held);
    older.join().unwrap();

    assert!(take(1, "first").is_ok());
    assert!(
        take(2, "second").is_err(),
        "the older reading restored jobs=2"
    );
}

/// worker.md section 6a: after a restart the model jobs running count
/// first; with the cap full no job is admitted.
#[test]
fn after_a_restart_a_running_job_fills_the_job_cap_and_none_is_admitted() {
    let mut world = job_world("restart-jobs", 2, Some(1));
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = world.running_build(a);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        yard::service::reserve_unfinished(
            &world.store,
            world.config(),
            "lane-host",
            &world.shared,
            &*jobs,
            None,
            Some(&[]),
        )
        .unwrap();
    }
    let slots = world.shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 1);

    world.shared.lock().running.insert(a);
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [b]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert!(!world.started_a_job(b));
    assert_eq!(slots.job_tickets(), std::collections::BTreeSet::from([a]));

    let _ = key;
}

/// After a restart a pending job whose stop fails holds its job slot until
/// it is stopped.
#[test]
fn after_a_restart_a_pending_job_holds_its_job_slot_until_stopped() {
    let world = job_world("restart-pending", 2, Some(1));
    let c = world.ticket("c", TicketKind::Task);
    let run = world.store.start_run(c, "lane-host").unwrap();
    let pending = world.store.new_job(run, c, JobKind::Build).unwrap();
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
    let listed = [yard::worker::protocol::JobEntry {
        key: pending.key.clone(),
        state: yard::worker::protocol::JobDirState::Pending,
        tools: None,
    }];
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        Some(&listed),
        Some(&[]),
    )
    .unwrap();
    let fresh = shared.slots("lane-host");
    assert!(
        fresh.job_tickets().contains(&c),
        "the pending job keeps its slot"
    );
    yard::service::stop_jobs(&world.store, "lane-host", &shared, &*jobs, c, None).unwrap();
    assert!(!fresh.job_tickets().contains(&c), "the stop frees it");
}

/// worker.md section 5: a job its worker lists `lost` (its supervisor died
/// with no `exit`) holds no slot after a restart, beside one listed running
/// that does. Restart recovery stops it and records it lost.
#[test]
fn after_a_restart_a_job_listed_lost_holds_no_slot() {
    use yard::worker::protocol::{JobDirState, JobEntry};
    let world = job_world("restart-lost", 2, Some(2));
    let job = |name: &str| {
        let ticket = world.ticket(name, TicketKind::Task);
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
        (ticket, job.key)
    };
    let (running, running_key) = job("running");
    let (lost, lost_key) = job("lost");
    let shared = Shared::new(2);
    let jobs = world.lanes.jobs.lock().unwrap();
    let listed = [
        JobEntry {
            key: running_key.clone(),
            state: JobDirState::Running,
            tools: None,
        },
        JobEntry {
            key: lost_key.clone(),
            state: JobDirState::Lost,
            tools: None,
        },
    ];
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        Some(&listed),
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 1);
    assert_eq!(
        slots.job_tickets(),
        std::collections::BTreeSet::from([running])
    );
    assert!(!slots.job_tickets().contains(&lost));
    let unfinished = world.store.unfinished_jobs_on("lane-host").unwrap();
    assert!(!unfinished.iter().any(|job| job.key == lost_key));
    assert!(unfinished.iter().any(|job| job.key == running_key));
    let jobs = world.store.jobs(lost).unwrap();
    let lost_job = jobs.iter().find(|job| job.key == lost_key).unwrap();
    assert_eq!(lost_job.log.as_deref(), Some(yard::store::LOST_UNREAD));
    assert!(lost_job.ended_at.is_some());
}

/// One lane, and milestones so a ticket filed later can sort ahead of an
/// older one in order.md's order.
fn one_lane(name: &str) -> World {
    let world = World::with(name, |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1).replacen(
            "ci_start_minutes = 15\n",
            "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\"]\n",
            1,
        )
    });
    world.pending_ci();
    world
}

/// [`one_lane`] on a host of eight lanes with the repo held to one, so the
/// open pull requests of the parked tickets do not hold new starts
/// (order.md section 3).
fn one_repo_lane(name: &str) -> World {
    let world = World::with(name, |text| {
        repo_lanes_of_eight(text, 1).replacen(
            "ci_start_minutes = 15\n",
            "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\"]\n",
            1,
        )
    });
    world.pending_ci();
    world
}

/// worker.md section 6a: a ticket parked past its lease and then unparked
/// takes the next lane ahead of a ready ticket of its priority that
/// order.md puts first, and behind an urgent one.
#[test]
fn an_unparked_ticket_whose_claim_lapsed_resumes_ahead_of_new_work() {
    let mut world = one_repo_lane("resume-lapsed");
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    park(&world, a, "job_failed");
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), []);
    world.ask(&[
        "unpark",
        &a.to_string(),
        "--by",
        "flywheel",
        "--why",
        "go on",
    ]);

    let ready = world.ticket("ready", TicketKind::Task);
    world.store.set_milestone(ready, Some("v1")).unwrap();
    let urgent = world.ticket("urgent", TicketKind::Task);
    set_priority(&world, urgent, "urgent", Some("a user is down"));
    assert_eq!(world.tick(), [urgent]);

    park(&world, urgent, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    park(&world, a, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [ready]);
}

/// While main is red, its `fixes_main` ticket goes ahead of a placed urgent
/// ticket though it was never placed.
#[test]
fn with_main_red_an_unplaced_fix_goes_before_a_placed_urgent_ticket() {
    let mut world = one_lane("resume-fix");
    let placed = world.ticket("placed", TicketKind::Task);
    set_priority(&world, placed, "urgent", Some("a user is down"));
    assert_eq!(world.tick(), [placed]);
    park(&world, placed, "job_failed");
    world.ask(&[
        "unpark",
        &placed.to_string(),
        "--by",
        "flywheel",
        "--why",
        "go on",
    ]);

    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "main is red");
    world.lanes.green.store(false, Ordering::SeqCst);
    world.store.record_main("example/widgets", true).unwrap();
    world.clock.advance(WAIT);
    world.observe_main(true);
    assert_eq!(world.tick(), [fix]);
}

/// A placed urgent ticket goes ahead of an unplaced one whose `urgent` was
/// set earlier.
#[test]
fn a_placed_urgent_ticket_goes_before_an_unplaced_one_marked_earlier() {
    let mut world = one_lane("resume-urgent");
    let placed = world.ticket("placed", TicketKind::Task);
    assert_eq!(world.tick(), [placed]);
    park(&world, placed, "job_failed");

    let earlier = world.ticket("earlier", TicketKind::Task);
    set_priority(&world, earlier, "urgent", Some("set first"));
    world.clock.advance(Duration::from_secs(1));
    set_priority(&world, placed, "urgent", Some("set second"));
    world.ask(&[
        "unpark",
        &placed.to_string(),
        "--by",
        "flywheel",
        "--why",
        "go on",
    ]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [placed]);
}

/// A placed ticket never parked waits from its placement: placed before
/// another ticket's unpark, it takes the lane first, whatever the ids.
#[test]
fn a_ticket_never_parked_is_ordered_by_its_placement_against_an_unpark() {
    let mut world = one_repo_lane("resume-placement");
    let unparked = world.ticket("unparked", TicketKind::Task);
    assert_eq!(world.tick(), [unparked]);
    park(&world, unparked, "job_failed");
    let placed = world.ticket("placed", TicketKind::Task);
    assert_eq!(world.tick(), [placed]);
    // The unpark comes after the placement, with the lane taken.
    world.clock.advance(Duration::from_secs(60));
    world.ask(&[
        "unpark",
        &unparked.to_string(),
        "--by",
        "flywheel",
        "--why",
        "go on",
    ]);
    // Both claims lapse; neither is parked.
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), []);
    assert_eq!(world.tick(), [placed]);
}

/// worker.md section 6a: a close runs no job, so it needs neither a job
/// slot nor a build slot.
#[test]
fn a_close_needs_neither_a_job_slot_nor_a_build_slot() {
    let mut world = job_world("close-no-slot", 3, Some(1));
    world.pending_ci();
    let [a, closing] = ["a", "closing"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a]);
    world.ask(&["caps", "--host", "lane-host", "--builds", "1"]);
    let slots = world.shared.slots("lane-host");
    assert_eq!((slots.jobs_in_use(), slots.in_use()), (1, 1));

    // A request already pending, as one written before D-830-1: a close
    // asked for now of a ticket never placed is done in the command.
    let request = json!({"reason": "dup", "by": "surveyor"});
    world
        .store
        .request_close(closing, "close.requested", &request)
        .unwrap();
    assert_eq!(world.tick(), [closing]);
    assert_eq!(world.last_event(closing), "after_merge.done");
    assert!(!world.started_a_job(closing));
}

/// A lane whose review, behaviour or verify job runs on the review worker
/// is not waiting for a job: the review worker's slots count it.
#[test]
fn a_lane_whose_job_runs_on_the_review_worker_is_not_waiting() {
    let world = job_world("waiting-review", 2, None);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    for ticket in [a, b] {
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
    }
    world.shared.slots("worker:review").reserve_job(
        "a-review",
        None,
        yard::service::gate::JobAsk {
            ticket: Some(a),
            repo: "example/widgets".to_string(),
            fix: false,
        },
    );
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["lanes"],
        json!({"in_use": 2, "cap": 2, "waiting": 1, "released": 0, "at_merge": 0})
    );
}

/// After a restart a fix of a red main that ran over a role's cap keeps its
/// repo's exemption: a second fix of the repo is held, though the host's
/// ceiling has room.
#[test]
fn after_a_restart_a_fix_over_the_role_cap_keeps_its_repos_exemption() {
    let world = job_world("restart-fix", 2, Some(1));
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    for ticket in [a, b] {
        world
            .store
            .set_fixes_main(ticket, true, "surveyor", Some("main is red"))
            .unwrap();
    }
    world.store.record_main("example/widgets", true).unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.start(
        &job.key,
        &JobSpec {
            edit: false,
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: a,
            ticket_kind: TicketKind::Task,
            kind: JobKind::Build,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        },
    )
    .unwrap();
    let shared = Shared::new(1);
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 1);
    // The role's cap is 1, the host's ceiling 2.
    slots.set_job_caps(Some(1), Some(2));
    let effective = world.store.effective_priorities().unwrap();
    let (ask, rank) = yard::service::gate::job_ask_in(&world.store, b, &effective, "lane-host")
        .unwrap()
        .unwrap();
    assert!(ask.fix);
    assert!(
        slots
            .take_job("second-fix", &ask, rank, &Default::default())
            .is_err(),
        "one fix per repo over the cap"
    );
}

/// An owner's stop completed outside a pass frees a review's slot on the
/// review worker, not only on the ticket's host.
#[test]
fn a_stop_outside_a_pass_frees_the_review_workers_job_slot() {
    let world = job_world("stop-review", 2, None);
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let review = world.store.new_job(run, a, JobKind::Review).unwrap();
    world
        .store
        .order_review(&review.key, &yard::types::CommitSha("c1".to_string()))
        .unwrap();
    let slots = world.shared.slots("worker:review");
    slots.reserve_job(
        &review.key,
        None,
        yard::service::gate::JobAsk {
            ticket: Some(a),
            repo: "example/widgets".to_string(),
            fix: false,
        },
    );
    assert_eq!(slots.jobs_in_use(), 1);
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    assert_eq!(slots.jobs_in_use(), 0);
}

/// `docs/design/pipeline.md`, P4: a reviewer job's token, minted at its
/// launch, runs `yard job end` on that one job and nothing else, under every
/// `enforce` value; it is refused another job's end, and dies once its job
/// has ended.
#[test]
fn a_reviewer_token_ends_its_own_job_and_runs_nothing_else() {
    use yard::ports::job_runner::{JobKind, JobState};
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("reviewer-token-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let holder = "run@lane-host";
        world
            .store
            .claim(a, holder, Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(a, "lane-host").unwrap();
        let review = world.store.new_job(run, a, JobKind::Review).unwrap();
        let other = world.store.new_job(run, a, JobKind::Behaviour).unwrap();
        let mint = |token: &str, key: &str| {
            let hash = yard::service::actor::hash(token);
            let row = world
                .store
                .issue_reviewer_token(a, holder, &hash, key)
                .unwrap();
            assert_eq!(row.identity, format!("reviewer:{a}"));
            token.to_string()
        };
        let token = mint("yard_reviewer_own", &review.key);
        mint("yard_reviewer_other", &other.key);
        let ask = |args: &[&str], stdin: &str| {
            let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
            let request = Request {
                command: cli.command,
                stdin: stdin.to_string(),
                token: Some(token.clone()),
            };
            world.server().answer_from(&request, own() + 3)
        };
        let id = a.to_string();
        let others: [&[&str]; 9] = [
            &["ticket", "show", &id],
            &["ticket", "list"],
            &["status"],
            &[
                "post",
                "--from",
                "x",
                "--to",
                "owner",
                "--kind",
                "post",
                "--text-file",
                "-",
            ],
            &["unpark", &id, "--by", "x"],
            &["gh-token", "--repo", "example/widgets", "--read-only"],
            &["job", "stop", &id, "--by", "x", "--why", "x"],
            &["run", &id],
            &["lane", "stop", &id, "--why", "x"],
        ];
        for args in others {
            let error = refusal(ask(args, "text"));
            assert!(
                error.contains("anything but `yard job end`"),
                "{enforce} {args:?}: {error}"
            );
        }
        let none = r#"{"findings": []}"#;
        fn end(job: &str) -> [&str; 7] {
            ["job", "end", "approved", "--form", "-", "--job", job]
        }
        // Another job's end: refused, nothing recorded.
        let error = refusal(ask(&end(&other.key), none));
        assert!(
            error.contains("a job ends only itself"),
            "{enforce}: {error}"
        );
        assert_eq!(world.store.handoff(other.id).unwrap(), None);
        // Its own: recorded, with the findings in the form.
        let recorded = ask(&end(&review.key), none);
        assert!(
            matches!(recorded, Response::Ok(_)),
            "{enforce}: {recorded:?}"
        );
        assert!(world.store.handoff(review.id).unwrap().is_some());
        // Once the job has ended, the token is dead.
        world
            .store
            .finish_job(review.id, JobState::Succeeded, "log", None)
            .unwrap();
        let error = refusal(ask(&["status"], ""));
        assert!(
            error == "unauthorized" || error.contains("anything but `yard job end`"),
            "{enforce}: {error}"
        );
        let error = refusal(ask(&end(&review.key), none));
        assert!(
            error == "unauthorized" || error.contains("already recorded"),
            "{enforce}: {error}"
        );
    }
}

/// A world of `lane-host` with two lanes and jobs 2. For a `remote` one the
/// host's jobs run in a worker: its connection is held, and its launches go
/// where a remote host's do. The peer end of the connection comes back.
fn drain_world(name: &str, remote: bool) -> (World, Option<std::net::TcpStream>) {
    let world = World::with(name, |text| {
        let text = text.replacen("# jobs = 2\n", "jobs = 2\n", 1);
        match remote {
            false => text,
            true => text
                .replacen(
                    "builds = 1\n",
                    "builds = 1\nworker_token = \"keys/lane.token\"\n",
                    1,
                )
                .replacen(
                    "[service]\n",
                    "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                    1,
                ),
        }
    });
    let peer = remote.then(|| {
        fake_worker_jobs(
            &world.shared,
            "lane-host",
            &["example/widgets"],
            Some(2),
            Some(2),
            false,
        )
    });
    (world, peer)
}

/// t-1215: a drain sets a host's job cap to 0 while a held ticket's job
/// runs. The job ends in its live pass and the pass goes on, but the
/// ticket's next job does not start: the runner is asked for nothing more,
/// the job slot stays free and the ticket keeps its lane. The next job's row
/// is reserved, with no handle, as any job the cap holds; once the cap is
/// raised that same row starts. Run on a host in `yardd` and on a host whose
/// jobs run in a worker.
fn a_held_tickets_next_job_does_not_start_at_cap_0(name: &str, remote: bool) {
    let (mut world, _peer) = drain_world(name, remote);
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    // The ticket's first job, its questions, runs in its live pass. While it runs
    // a role drains the host: the job cap goes to 0 in the store.
    let (database, clock) = (world.config().database.clone(), world.clock.clone());
    world
        .lanes
        .jobs
        .lock()
        .unwrap()
        .on_start(JobKind::Questions, move |_| {
            let store = Store::open(&database, clock).unwrap();
            store.set_job_cap("lane-host", 0).unwrap();
        });
    let slots = world.shared.slots("lane-host");
    for _ in 0..4 {
        world.tick();
        world.clock.advance(WAIT);
    }
    // The first job ran and ended; its pass went on, and the next job did not
    // start.
    let started = world.lanes.jobs.lock().unwrap().started();
    assert_eq!(started.len(), 1, "a job started at cap 0: {started:?}");
    assert_eq!(world.store.job_cap("lane-host").unwrap(), Some(0));
    assert_eq!(slots.jobs_in_use(), 0);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    let held = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!((held.handle.as_ref(), held.state), (None, None));
    assert_eq!(
        world.store.open_wait(a).unwrap().map(|wait| wait.reason),
        Some("job_cap".to_string())
    );

    // The cap is raised: the held job starts under the row it was reserved.
    world.ask(&["caps", "--host", "lane-host", "--jobs", "2"]);
    world.clock.advance(WAIT);
    world.tick();
    let job = world.store.jobs(a).unwrap();
    let job = job.iter().find(|job| job.id == held.id).unwrap();
    assert!(job.handle.is_some(), "{job:?}");
}

#[test]
fn with_the_job_cap_at_0_a_held_tickets_next_job_does_not_start() {
    a_held_tickets_next_job_does_not_start_at_cap_0("job-cap-0-next", false);
}

#[test]
fn with_the_job_cap_at_0_a_held_tickets_next_job_does_not_start_in_a_worker() {
    a_held_tickets_next_job_does_not_start_at_cap_0("job-cap-0-next-worker", true);
}

/// P-9481, worker.md section 6a: with its repo's main red, a live
/// `fixes_main` ticket starts no job on a host at job cap 0, in `yardd` or in
/// a worker. Over a role's cap of 1 that another ticket's running job fills,
/// with the host's ceiling at 2, it does start.
fn a_red_mains_fix_and_the_job_cap(name: &str, remote: bool) {
    let (mut world, _peer) = drain_world(name, remote);
    world.pending_ci();
    let other = world.ticket("other", TicketKind::Task);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "main is red");
    world.lanes.green.store(false, Ordering::SeqCst);
    world.store.record_main("example/widgets", true).unwrap();

    // Cap 0: the fix starts no job.
    world.ask(&["caps", "--host", "lane-host", "--jobs", "0"]);
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }
    let started = world.lanes.jobs.lock().unwrap().started();
    assert!(started.is_empty(), "a job started at cap 0: {started:?}");
    assert!(!world.started_a_job(fix));

    // Cap 1, filled by another ticket's running job: the fix starts over it.
    world.ask(&["caps", "--host", "lane-host", "--jobs", "1"]);
    let slots = world.shared.slots("lane-host");
    slots.set_job_caps(Some(1), Some(2));
    slots.reserve_job(
        "other-running",
        None,
        yard::service::gate::JobAsk {
            ticket: Some(other),
            repo: "example/widgets".to_string(),
            fix: false,
        },
    );
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert!(world.started_a_job(fix), "the fix did not start over cap 1");
    assert!(!world.started_a_job(other));
}

#[test]
fn a_live_red_mains_fix_starts_over_a_job_cap_of_1_but_not_over_0() {
    a_red_mains_fix_and_the_job_cap("fix-job-cap", false);
}

#[test]
fn a_live_red_mains_fix_starts_over_a_job_cap_of_1_but_not_over_0_in_a_worker() {
    a_red_mains_fix_and_the_job_cap("fix-job-cap-worker", true);
}

/// P-9481, worker.md section 6a: a jobs cap of 0 stops every job on its
/// host, a red main's fix included, on a host in `yardd` and on a remote
/// worker's host alike. Over a role's cap of 1 that is full, with a ceiling
/// of 2, the fix still starts.
#[test]
fn a_red_mains_fix_starts_over_a_job_cap_of_1_but_not_over_0() {
    use yard::service::gate::{JobAsk, Rank};
    let world = World::with("fix-over-job-cap", |text| {
        text.replacen("lanes = 2\n", "lanes = 3\n", 1)
            .replacen("# jobs = 2\n", "jobs = 2\n", 1)
            .replacen(
                "\n[github]\n",
                "\n[hosts.far-host]\nlanes = 3\nbuilds = 1\njobs = 2\nworker_token = \"keys/far.token\"\n\n[github]\n",
                1,
            )
            .replacen("[service]\n", "[service]\nworker_listen = \"127.0.0.1:7979\"\n", 1)
    });
    let _peer = fake_worker_jobs(
        &world.shared,
        "far-host",
        &["example/widgets"],
        Some(3),
        Some(2),
        false,
    );
    let ask = |ticket: i64, fix: bool| JobAsk {
        ticket: Some(TicketId(ticket)),
        repo: "example/widgets".to_string(),
        fix,
    };
    let rank = |ticket: i64, fix: bool| Rank {
        level: yard::types::Priority::Normal,
        not_fix: !fix,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: TicketId(ticket),
    };
    for host in ["lane-host", "far-host"] {
        let slots = world.shared.slots(host);
        let apply = |jobs: &str| {
            world.ask(&["caps", "--host", host, "--jobs", jobs]);
            let lanes = yard::dispatcher::caps(&world.store, world.config(), &world.shared, host)
                .unwrap()
                .lanes;
            let caps = yard::dispatcher::job_caps(
                &world.store,
                world.config(),
                &world.shared,
                host,
                lanes,
            )
            .unwrap();
            assert_eq!(caps.ceiling, Some(2), "{host}: {caps:?}");
            slots.set_job_caps(caps.cap, caps.ceiling);
        };
        let take = |key: &str, ticket: i64, fix: bool| {
            slots.take_job(
                key,
                &ask(ticket, fix),
                rank(ticket, fix),
                &Default::default(),
            )
        };
        // Cap 0: nothing starts, the fix neither.
        apply("0");
        assert!(
            take("fix-0", 1, true).is_err(),
            "{host}: a fix started at cap 0"
        );
        assert_eq!(slots.jobs_in_use(), 0, "{host}");
        // Cap 1, full by another ticket's job: the fix goes over it.
        apply("1");
        // The fix that waited at cap 0 is dropped as a waiter, so it keeps
        // no slot from the other ticket.
        let dropped = std::collections::HashMap::from([(TicketId(1), None)]);
        let first = slots.take_job("other", &ask(2, false), rank(2, false), &dropped);
        assert!(first.is_ok(), "{host}: {first:?} {:?}", slots.jobs_in_use());
        assert!(take("other-2", 3, false).is_err(), "{host}");
        assert!(take("fix-1", 1, true).is_ok(), "{host}: no fix over cap 1");
        assert_eq!(slots.jobs_in_use(), 2, "{host}");
    }
}

/// t-1215: with the host's jobs cap at 0, a held ticket's next job is never
/// sent to the host's remote lane worker, through pass after pass; the
/// ticket keeps its lane and does not park. Raised to 1, the job goes out.
#[test]
fn at_jobs_cap_0_a_held_tickets_next_job_is_never_sent_to_its_remote_worker() {
    let mut world = remote_lane_world("cap-0-remote");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    let lane = world.connect_remote_lane();
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    world.ask(&["caps", "--host", "lane-host", "--jobs", "0"]);

    let mut passes = 0;
    for _ in 0..4 {
        passes += world.tick().iter().filter(|ticket| **ticket == a).count();
        world.clock.advance(WAIT);
    }
    assert!(passes > 0, "no pass ran over the held ticket");
    assert_eq!(lane.launched(), Vec::<String>::new());
    assert!(!world.started_a_job(a));
    assert_ne!(world.last_event(a), "parked");
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    assert_eq!(world.shared.slots("lane-host").jobs_in_use(), 0);

    world.ask(&["caps", "--host", "lane-host", "--jobs", "1"]);
    world.tick();
    let launched = lane.launched();
    assert!(
        launched
            .first()
            .is_some_and(|key| key.starts_with(&format!("{a}-"))),
        "{launched:?}"
    );
}
