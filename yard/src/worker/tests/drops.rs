//! A worker that drops or connects mid-ticket, and files it names in prompts.

use super::*;

/// A worker that names a file of `yardd`'s as a check's log gets it neither
/// as the job's log nor quoted in the repair job's prompt: `result` refuses a
/// log that is not a job file, and `prepare` reads a log only inside
/// `yardd`'s job dirs.
#[test]
fn a_worker_never_gets_a_file_it_names_read_back_in_a_prompt() {
    use crate::ports::job_runner::live::Model;
    use crate::ports::job_runner::remote::Connection;
    use crate::ports::job_runner::{
        CheckFailure, JobKind, JobOutput, JobSpec, JobState, NO_CHECK_LOG, UNSENT_CHECK_LOG,
        check_log_line,
    };
    use protocol::Ended;
    use std::sync::mpsc;

    let dir = temp_dir("named-path");
    let secret = dir.join("app-key.pem");
    fs::write(&secret, "SECRET\n").unwrap();
    let named = secret.display().to_string();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let (prompts, prompt) = mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    let log = named.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Result { id, .. } => {
                    let ended = Ended {
                        manifest: None,
                        state: JobState::Failed,
                        exit: "exit 1".to_string(),
                        log: log.clone(),
                        tokens: None,
                        usage: Default::default(),
                        cut: false,
                        output: JobOutput::Check {
                            failed: vec!["x".to_string()],
                            failed_on_base: Vec::new(),
                            exit: String::new(),
                            flaky: Vec::new(),
                            running: Vec::new(),
                            base_timed_out: false,
                            token_lost: false,
                            test_report: None,
                        },
                        files: Vec::new(),
                    };
                    let ok = serde_json::to_value(ended).unwrap();
                    Message::Reply { id, ok }
                }
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch { id, key, order, .. } => {
                    prompts
                        .send((order.prompt.unwrap_or_default(), order.check_log))
                        .unwrap();
                    let handle = key.clone();
                    Message::Started {
                        id,
                        key,
                        handle,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    // A worker sends its `capacity` first; a connection without one launches
    // nothing.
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
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT).live();
    config.state = dir.join("yardd-jobs");
    config.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into();
    let model = Model {
        harness: None,
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
        quota_key: None,
        equal: false,
    };
    config
        .models
        .insert((JobKind::Build, Tier::Normal), vec![model]);
    config.harness.table.insert(
        "claude".to_string(),
        crate::config::Harness {
            program: "claude".to_string(),
            models: vec!["example/".to_string()],
            carries_env: true,
            cache_ttl_minutes: None,
        },
    );
    let runner = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config),
        review: None,
        order_review: None,
        send_mid_run: true,
    };

    let error = runner
        .result(&JobHandle("t-1-check-1000-1".to_string()))
        .unwrap_err();
    assert!(error.to_string().contains("is not a job file"), "{error}");

    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Build,
        worktree: dir.join("worktrees/t-1"),
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        check_log: None,
        repair: Some(CheckFailure {
            tests: vec!["x".to_string()],
            log: named,
            running: None,
        }),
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
    };
    runner.start("t-1-build-1001-2", &spec).unwrap();
    let (text, sent) = prompt.recv_timeout(wait::bound()).unwrap();
    assert!(text.contains("## The local check failed"), "{text}");
    assert!(!text.contains("SECRET"), "{text}");
    // A log that cannot be sent: no path, and the brief says so.
    assert!(text.contains(NO_CHECK_LOG), "{text}");
    assert!(!text.contains("The full log is at"), "{text}");
    assert_eq!(sent, None);

    // One of yard's own goes with the order, and yardd's path to it does not.
    let log = dir.join("yardd-jobs/t-1-check-1000-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "why it failed\n").unwrap();
    let path = log.to_str().unwrap().to_string();
    let mut spec = spec;
    spec.repair.as_mut().unwrap().log = path.clone();
    runner.start("t-1-build-1001-3", &spec).unwrap();
    let (text, sent) = prompt.recv_timeout(wait::bound()).unwrap();
    assert!(text.contains(UNSENT_CHECK_LOG), "{text}");
    assert!(!text.contains(&path), "{text}");
    assert_eq!(sent.as_deref(), Some("why it failed\n"));

    // A group's fix has no `repair`: its brief names the log itself. All of
    // it goes, the start of a long one included.
    let long = format!("why it failed\n{}", "ok\n".repeat(1 << 20));
    fs::write(&log, &long).unwrap();
    spec.repair = None;
    spec.check_log = Some(path.clone());
    spec.brief = check_log_line(&path);
    runner.start("t-1-build-1001-4", &spec).unwrap();
    let (text, sent) = prompt.recv_timeout(wait::bound()).unwrap();
    assert!(text.contains(UNSENT_CHECK_LOG), "{text}");
    assert!(!text.contains(&path), "{text}");
    assert!(sent == Some(long), "the whole log is sent");

    // One too large to send, then one that is gone: no path and no part.
    let file = fs::File::create(&log).unwrap();
    file.set_len((16 << 20) + 1).unwrap();
    for (key, gone) in [("t-1-build-1001-5", false), ("t-1-build-1001-6", true)] {
        if gone {
            fs::remove_file(&log).unwrap();
        }
        runner.start(key, &spec).unwrap();
        let (text, sent) = prompt.recv_timeout(wait::bound()).unwrap();
        assert!(text.contains(NO_CHECK_LOG), "{text}");
        assert!(!text.contains(&path), "{text}");
        assert_eq!(sent, None);
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The lane's job runner, which drops the host's worker as the build starts.
struct DropAtBuild<'a>(&'a RemoteJobRunner);

impl JobRunner for DropAtBuild<'_> {
    fn pick(
        &self,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.0.pick(spec)
    }
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<JobHandle, PortError> {
        if spec.kind == JobKind::Build
            && let Some(connection) = self.0.workers.get(&self.0.host)
        {
            self.0.workers.remove(&connection);
        }
        self.0.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.0.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.0.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobState, PortError> {
        self.0.wait(job)
    }
    fn wait_for(
        &self,
        job: &JobHandle,
        timeout: Duration,
    ) -> Result<Option<crate::ports::job_runner::JobState>, PortError> {
        self.0.wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.0.result(job)
    }
}

/// Passes over a lane's ticket as `yardd`'s dispatcher runs them, with the
/// worker dropped as the build starts.
struct DroppingLanes {
    config: Config,
    workers: Arc<Workers>,
}

impl crate::service::Lanes for DroppingLanes {
    fn pass(
        &self,
        ticket: TicketId,
        shared: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        use crate::service::{Ports, run_pass};
        let store = Store::open(&self.config.database, Arc::new(SystemClock))?;
        let live = crate::cli::live_ports(
            &self.config,
            &yard_binary(),
            Some("example/widgets"),
            &Default::default(),
        )
        .unwrap();
        let remote = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: self.workers.clone(),
            host: "lane-host".to_string(),
            policy: live.jobs,
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        let git = crate::ports::git::remote::RemoteGit {
            lane_token: no_lane_token(),
            reopens: Arc::new(|_| Ok(0)),
            workers: self.workers.clone(),
            host: "lane-host".to_string(),
            main: "main".to_string(),
            home: live.git,
        };
        let github = crate::ports::github::fake::FakeCodeHost::new();
        let ports = Ports {
            store: &store,
            code_host: &github,
            jobs: &DropAtBuild(&remote),
            git: &git,
        };
        run_pass(ports, &self.config, shared, "lane-host", ticket)
    }

    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        Ok(crate::ports::github::BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!("the test adopts nothing")
    }
}

#[test]
fn a_ticket_whose_worker_drops_at_its_build_waits_and_does_not_park() {
    use crate::conductor::{Outcome, Wait};
    use crate::ports::clock::Clock;

    let lane = Lane::new("host-down", "test -f widget.txt");
    let lanes = DroppingLanes {
        config: lane.config.clone(),
        workers: lane.jobs.workers.clone(),
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    for _ in 0..crate::dispatcher::MAX_ERRORS {
        let report =
            crate::dispatcher::pass(&lanes, &lane.shared, &clock, &lane.config, lane.ticket)
                .unwrap();
        assert!(
            matches!(
                &report.outcome,
                Outcome::Wait { on: Wait::HostDown(host), .. } if host == "lane-host"
            ),
            "{:?}",
            report.outcome
        );
    }
    let names = lane.names();
    assert!(names.contains(&"questions.done".to_string()), "{names:?}");
    assert!(!names.contains(&"build.done".to_string()), "{names:?}");
    assert!(!names.contains(&"parked".to_string()), "{names:?}");

    // Nothing launches on the host until its worker is back.
    let refused = crate::dispatcher::admit(
        &lane.store,
        &lane.config,
        &lanes,
        &lane.shared,
        lane.ticket,
        None,
        &mut Default::default(),
    )
    .unwrap();
    assert!(
        refused.as_ref().unwrap_err().contains("not connected"),
        "{refused:?}"
    );
}

/// A worker for lane-host as a test drives it: registered through yardd's
/// listener at `addr`, it answers `find` with nothing and `launch` with a
/// start, and counts the launches. It sends `capacity` only when told.
struct ScriptedWorker {
    stream: TcpStream,
    launches: Arc<std::sync::atomic::AtomicUsize>,
}

impl ScriptedWorker {
    fn register(dir: &Path, addr: &str) -> ScriptedWorker {
        let (stream, answer) = register(dir, addr);
        assert!(matches!(answer, Message::Registered { .. }), "{answer:?}");
        let launches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (counted, mut replies) = (launches.clone(), stream.try_clone().unwrap());
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        // `register` read `registered` through a reader of its own; yardd
        // sends nothing more before the test's first call.
        std::thread::spawn(move || {
            while let Ok(Some(message)) = read(&mut reader) {
                let reply = match message {
                    Message::Find { id, .. } => Message::Reply {
                        id,
                        ok: serde_json::Value::Null,
                    },
                    Message::Launch { id, key, .. } => {
                        counted.fetch_add(1, Ordering::SeqCst);
                        Message::Started {
                            id,
                            handle: key.clone(),
                            key,
                            tools: None,
                            nonce: None,
                            head: None,
                        }
                    }
                    _ => continue,
                };
                let _ = replies.write_all(reply.line().as_bytes());
            }
        });
        ScriptedWorker { stream, launches }
    }

    fn capacity(&mut self, builds: Option<u32>) {
        let capacity = Message::Capacity {
            lanes: None,
            builds,
            jobs: None,
            repos: Vec::new(),
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        };
        self.stream.write_all(capacity.line().as_bytes()).unwrap();
    }

    fn launches(&self) -> usize {
        self.launches.load(Ordering::SeqCst)
    }
}

/// A runner that connects lane-host's worker, by `connect`, as the first
/// start begins: after the start took its build slot, before it launches.
struct ConnectAtStart<'a> {
    jobs: &'a RemoteJobRunner,
    connect: std::cell::RefCell<Option<Box<dyn FnOnce() + 'a>>>,
}

impl JobRunner for ConnectAtStart<'_> {
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<JobHandle, PortError> {
        if let Some(connect) = self.connect.borrow_mut().take() {
            connect();
        }
        self.jobs.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobState, PortError> {
        self.jobs.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.jobs.result(job)
    }
}

/// lane-host's worker, whose ceiling is `builds = 0`, connects for the
/// first time, or reconnects, while a pass is between jobs: the pass took
/// its build slot on the caps of the moment before, which allow one. No
/// build launches before the worker's `capacity` arrives, nor after.
#[test]
fn a_worker_with_no_builds_that_connects_as_a_build_starts_launches_nothing() {
    use crate::service::gate::Gated;

    for reconnect in [false, true] {
        let dir = temp_dir(&format!("connect-at-start-{reconnect}"));
        let shared = Arc::new(Shared::new(1));
        let (config, addr) = listen(&dir, shared.clone());
        let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
        let ticket = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "example/widgets".to_string(),
                title: "Add the widget".to_string(),
                body: String::new(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id;
        let lease = Duration::from_secs(3600);
        store.claim(ticket, "run@h", lease).unwrap();
        let earlier = reconnect.then(|| {
            // The earlier connection had no builds ceiling.
            let mut worker = ScriptedWorker::register(&dir, &addr);
            worker.capacity(None);
            wait_until("the earlier capacity", || {
                shared
                    .workers
                    .get("lane-host")
                    .is_some_and(|c| c.capacity().is_some())
            });
            // Its first heartbeat's reading: nothing is guarded.
            shared
                .slots("lane-host")
                .set_gauges(Some(crate::gauges::Gauges::default()));
            worker
        });
        let worker: std::cell::RefCell<Option<ScriptedWorker>> = Default::default();
        let remote = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: shared.workers.clone(),
            host: "lane-host".to_string(),
            policy: LiveJobRunner::new(worker_config(&dir, &addr, RIGHT).live()),
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        let jobs = ConnectAtStart {
            jobs: &remote,
            connect: std::cell::RefCell::new(Some(Box::new(|| {
                if let Some(earlier) = earlier {
                    let gone = shared.workers.get("lane-host").unwrap();
                    earlier.stream.shutdown(std::net::Shutdown::Both).unwrap();
                    wait_until("the earlier connection to drop", || !gone.alive());
                    wait_until("lane-host to be down", || {
                        shared.workers.get("lane-host").is_none()
                    });
                }
                let next = ScriptedWorker::register(&dir, &addr);
                wait_until("the connection", || {
                    shared.workers.get("lane-host").is_some()
                });
                *worker.borrow_mut() = Some(next);
            }))),
        };
        let slots = shared.slots("lane-host");
        let apply_caps =
            || crate::dispatcher::apply_caps(&store, &config, &shared, "lane-host").map(drop);
        let gate = Gated {
            jobs: &jobs,
            slots: &slots,
            review_slots: None,
            starts: &crate::service::gate::Starts::default(),
            apply_caps: &apply_caps,
            clear: &|| {},
            need: &|_| crate::service::gate::Need::default(),
            store: &store,
            holder: "run@h",
            lease,
            queue: Duration::from_millis(1),
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
            host_check: None,
            remote: None,
            paused: &|| None,
        };
        let spec = crate::ports::job_runner::JobSpec {
            edit: false,
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket,
            ticket_kind: TicketKind::Task,
            kind: JobKind::Check,
            worktree: dir.join("lane"),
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
        };
        let case = format!("reconnect: {reconnect}");
        let before = gate.start("t-1-check-1000-1", &spec);
        assert!(
            matches!(&before, Err(PortError::HostDown { .. })),
            "{case}: {before:?}"
        );
        let mut worker = worker.borrow_mut().take().unwrap();
        assert_eq!(worker.launches(), 0, "{case}");
        assert_eq!(slots.in_use(), 0, "{case}");

        worker.capacity(Some(0));
        wait_until("the capacity", || {
            shared
                .workers
                .get("lane-host")
                .is_some_and(|c| c.capacity().is_some())
        });
        let after = gate.start("t-1-check-1000-2", &spec);
        assert!(
            matches!(&after, Err(PortError::RateLimited { .. })),
            "{case}: {after:?}"
        );
        assert_eq!(worker.launches(), 0, "{case}");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_call_to_a_worker_that_is_gone_or_drops_under_it_fails_with_host_down() {
    use crate::ports::job_runner::remote::Connection;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    // The worker's end reads calls, says which it read, and never answers.
    let (server, _) = listener.accept().unwrap();
    let (read_call, call_read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let _ = read_call.send(message);
        }
    });
    let connection = Arc::new(Connection::new("lane-host", client));
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection.clone()));
    let dir = temp_dir("host-down-call");
    let runner = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers: workers.clone(),
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let down = PortError::HostDown {
        host: "lane-host".to_string(),
    };

    // A drop once the worker has the `find`, while it waits on its reply.
    let dropping = connection.clone();
    let dropper = std::thread::spawn(move || {
        let call = call_read.recv().unwrap();
        assert!(matches!(call, Message::Find { .. }), "{call:?}");
        workers.remove(&dropping);
    });
    assert_eq!(runner.find("t-1-build-1000-1"), Err(down.clone()));
    dropper.join().unwrap();

    // No connection at all.
    assert_eq!(runner.find("t-1-build-1000-1"), Err(down.clone()));
    assert_eq!(runner.stop("t-1-build-1000-1"), Err(down.clone()));
    let job = JobHandle("t-1-build-1000-1".to_string());
    assert_eq!(runner.result(&job).unwrap_err(), down);
    // The git port reaches the worker the same way.
    let git = crate::ports::git::remote::RemoteGit {
        lane_token: no_lane_token(),
        reopens: Arc::new(|_| Ok(0)),
        workers: runner.workers.clone(),
        host: "lane-host".to_string(),
        main: "main".to_string(),
        home: crate::ports::git::live::LiveGit::new(dir.join("clones"), dir.join("worktrees")),
    };
    use crate::ports::git::Git;
    assert_eq!(git.worktree("example/widgets", TicketId(1)), Err(down));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_tombstone_syncs_every_directory_above_it_even_one_the_ticket_lock_made() {
    let dir = temp_dir("tombstone-sync");
    let state = dir.join("worker-jobs");
    // The ticket's lock is taken first and creates the state root.
    ticket_lock(&state, "t-1").unwrap();
    let synced = write_tombstone(&state.join("closed").join("t-1"), b"").unwrap();
    assert!(state.join("closed/t-1").is_file());
    // `dir` gained the entry `worker-jobs`, so it is synced too, and so is
    // every directory above it.
    assert_eq!(
        synced[..3],
        [state.join("closed"), state.clone(), dir.to_path_buf()]
    );
    assert_eq!(synced.last().map(PathBuf::as_path), Some(Path::new("/")));
    let _ = fs::remove_dir_all(&dir);
}
