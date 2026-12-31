//! Restarts of the worker or yardd mid-build, and forgetting a host. The
//! restart cases that need a pass run on real processes against a fake
//! GitHub server, in `tests/restarts/passes.rs` and `pass_ends.rs` (t-988).

use super::*;

/// [`FAKE_CLAUDE`] whose build runs until `go` exists or the directory it
/// is in is gone. It writes its pid to `go.pid` as it reaches the gate;
/// stopped by a TERM, it writes `go.cancelled` and ends.
fn gated_harness(go: &Path) -> String {
    let cancelled = go.with_extension("cancelled");
    let pid = go.with_extension("pid");
    let dir = go.parent().unwrap();
    FAKE_CLAUDE.replacen(
        BUILD_GATE,
        &format!(
            "trap 'touch {cancelled:?}; exit 143' TERM\n  \
             echo $$ > {pid:?}.tmp && mv {pid:?}.tmp {pid:?}\n  \
             while [ -d {dir:?} ] && [ ! -f {go:?} ]; do sleep 0.05; done"
        ),
        1,
    )
}

/// The `go` of a [`gated_harness`], in a directory of its own. Dropping it
/// removes the directory, which opens the gate too: a test that fails part
/// way leaves no build running behind it.
struct Gate {
    dir: TempDir,
}

impl Gate {
    fn new(name: &str) -> Gate {
        Gate {
            dir: temp_dir(name),
        }
    }

    fn go(&self) -> PathBuf {
        self.dir.join("go")
    }

    fn harness(&self) -> String {
        gated_harness(&self.go())
    }

    /// Let the build end.
    fn open(&self) {
        fs::write(self.go(), "").unwrap();
    }

    /// Whether the build's harness was stopped while the gate was shut: it
    /// caught the TERM, or, as a stop that ran past its wait kills with no
    /// TERM to catch, it reached the gate and is gone.
    fn cancelled(&self) -> bool {
        if self.go().with_extension("cancelled").exists() {
            return true;
        }
        let Ok(pid) = fs::read_to_string(self.go().with_extension("pid")) else {
            return false;
        };
        let Ok(pid) = pid.trim().parse::<libc::pid_t>() else {
            return false;
        };
        // SAFETY: kill takes plain integers and touches no memory; signal 0
        // only asks whether the pid exists.
        let gone = unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        gone && !self.go().exists()
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A result being made on another thread.
struct Bounded<T>(std::sync::mpsc::Receiver<T>);

/// Run `f` on its own thread, so the test can go on and then wait for it
/// with [`Bounded::end`].
fn in_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Bounded<T> {
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(f());
    });
    Bounded(received)
}

impl<T> Bounded<T> {
    /// Wait at most the shared wait bound for the result of `what`.
    fn end(self, what: &str) -> T {
        let bound = wait::bound();
        match self.0.recv_timeout(bound) {
            Ok(value) => value,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out after {bound:?} waiting for {what}")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("{what} panicked"),
        }
    }
}

#[test]
fn a_worker_killed_mid_build_and_restarted_leaves_the_build_recorded_once() {
    let gate = Gate::new("kill-worker-go");
    let lane = Lane::open("kill-worker", "test -f widget.txt", &gate.harness(), false);
    let (workers, config) = (lane.shared.workers.clone(), lane.worker.config.clone());
    let store = Store::open(&lane.config.database, Arc::new(SystemClock)).unwrap();
    let ticket = lane.ticket;
    let passing = in_thread(move || {
        lane.pass();
        lane
    });
    // Started means yardd holds the build's handle: the worker's lock file
    // comes before its `started` reply, and a drop between the two fails
    // the launch rather than its wait.
    wait_until("the build to start", || {
        store
            .jobs(ticket)
            .unwrap()
            .iter()
            .any(|job| job.kind == JobKind::Build && job.handle.is_some() && job.state.is_none())
    });
    // The worker dies: yardd sees its connection close.
    let connection = workers.get("lane-host").unwrap();
    workers.remove(&connection);
    let restarted = Arc::new(Worker::new(config).unwrap());
    let serving = restarted.clone();
    serve_in_thread(serving);
    // The build runs on under its supervisor: the restarted worker waits on
    // it to send `finished`.
    wait_until("the restarted worker to wait on the build", || {
        runner_for(&restarted.config)
            .lock_watching()
            .iter()
            .any(|key| key.contains("-build-"))
    });
    gate.open();
    let mut lane = passing.end("the pass over the ticket");
    lane.worker = restarted;
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert!(
        lane.names().contains(&"push.done".to_string()),
        "{:?}",
        lane.names()
    );
    assert_eq!(builds(&lane).len(), 1, "{:?}", builds(&lane));
}

#[test]
fn a_yardd_restarted_mid_build_leaves_the_build_recorded_once() {
    let gate = Gate::new("restart-yardd-go");
    let lane = Lane::open("restart-yardd", "test -f widget.txt", &gate.harness(), true);
    pass_dying_in_build(&lane);
    assert_eq!(count(&lane, "build.done"), 0, "{:?}", lane.names());

    // A new yardd on the same address: new memory, the same store.
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let listener = Listener {
        config: crate::config::Live::from(lane.config.clone()),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    lane.relay.as_ref().unwrap().cut(Some(&addr));
    // The worker reconnects on its own, and yardd reserves the build from
    // its `register`.
    wait_until("the worker to register with the new yardd", || {
        shared.lock().awaiting.is_empty()
    });
    // A build job holds a job slot, not a build slot (D-178-2).
    assert_eq!(shared.slots("lane-host").jobs_in_use(), 1);
    gate.open();
    let live = crate::cli::live_ports(
        &lane.config,
        &yard_binary(),
        Some("example/widgets"),
        &Default::default(),
    )
    .unwrap();
    let jobs = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers: shared.workers.clone(),
        host: "lane-host".to_string(),
        policy: live.jobs,
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let git = crate::ports::git::remote::RemoteGit {
        lane_token: no_lane_token(),
        reopens: Arc::new(|_| Ok(0)),
        workers: shared.workers.clone(),
        host: "lane-host".to_string(),
        main: "main".to_string(),
        home: live.git,
    };
    let lane = in_thread(move || {
        use crate::service::{Ports, run_pass};
        // The reviews before the push end themselves, as the lane's do.
        let ends = EndsItself {
            jobs: &jobs,
            store: &lane.store,
            ticket: lane.ticket,
            spacing: &lane.spacing,
        };
        let ports = Ports {
            store: &lane.store,
            code_host: &lane.code_host,
            jobs: &ends,
            git: &git,
        };
        let _ = run_pass(ports, &lane.config, &shared, "lane-host", lane.ticket);
        lane
    })
    .end("the pass with the new yardd");
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert!(
        lane.names().contains(&"push.done".to_string()),
        "{:?}",
        lane.names()
    );
    assert_eq!(builds(&lane).len(), 1, "{:?}", builds(&lane));
}

/// A runner whose every wait that ends empty took its whole slice: the
/// pass's clock moves on by the slice, and the count of empty slices goes
/// up. So a claim lives exactly as long as the slices renew it, however
/// slow the host is.
struct Slices<'a> {
    jobs: &'a dyn JobRunner,
    clock: &'a crate::ports::clock::fake::FakeClock,
    empty: &'a std::sync::atomic::AtomicU64,
    /// The clock the host spaces build starts on: each start finds the
    /// last one long past, so the reviews' fix is not held back.
    spacing: &'a crate::ports::clock::fake::FakeClock,
}

impl JobRunner for Slices<'_> {
    fn pick(
        &self,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.jobs.pick(spec)
    }
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<JobHandle, PortError> {
        self.spacing.advance(crate::gauges::START_SPACING * 2);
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
    fn wait_for(
        &self,
        job: &JobHandle,
        timeout: Duration,
    ) -> Result<Option<crate::ports::job_runner::JobState>, PortError> {
        let state = self.jobs.wait_for(job, timeout)?;
        if state.is_none() {
            self.clock.advance(timeout);
            self.empty.fetch_add(1, Ordering::SeqCst);
        }
        Ok(state)
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.jobs.result(job)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.jobs.can_resume(job)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &crate::ports::job_runner::JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.jobs.resume(key, from, spec, prompt)
    }
}

#[test]
fn a_connection_dropped_for_longer_than_a_wait_slice_keeps_the_claim() {
    use crate::ports::clock::{Clock, fake::FakeClock};
    use std::sync::atomic::AtomicU64;
    let gate = Gate::new("partition-claim-go");
    let mut lane = Lane::open(
        "partition-claim",
        "test -f widget.txt",
        &gate.harness(),
        true,
    );
    // A claim lease of 100 ms: `wait_for` slices of 50 ms, each taken whole
    // on the pass's clock.
    lane.config.lease_override = Some(Duration::from_millis(100));
    let relay = lane.relay.take().unwrap();
    let workers = lane.shared.workers.clone();
    let store = Store::open(&lane.config.database, Arc::new(SystemClock)).unwrap();
    let ticket = lane.ticket;
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let empty = Arc::new(AtomicU64::new(0));
    let spacing = Arc::new(FakeClock::new(SystemClock.now()));
    lane.shared.slots("lane-host").set_clock(spacing.clone());
    let passing = {
        let (clock, empty) = (clock.clone(), empty.clone());
        in_thread(move || {
            use crate::service::{Ports, run_pass};
            let store = Store::open(&lane.config.database, clock.clone()).unwrap();
            let ends = EndsItself {
                jobs: &lane.jobs,
                store: &store,
                ticket: lane.ticket,
                spacing: &lane.spacing,
            };
            let jobs = Slices {
                jobs: &ends,
                clock: &clock,
                empty: &empty,
                spacing: &spacing,
            };
            let ports = Ports {
                store: &store,
                code_host: &lane.code_host,
                jobs: &jobs,
                git: &lane.git,
            };
            let report = run_pass(ports, &lane.config, &lane.shared, "lane-host", lane.ticket);
            let shown = format!("{:?}", report.as_ref().map(|report| &report.outcome));
            (lane, report.is_ok(), shown)
        })
    };
    // Started means yardd holds the build's handle and the pass goes on to
    // wait on it: a drop before then fails the launch, not the wait.
    wait_until("the build to start", || {
        store
            .jobs(ticket)
            .unwrap()
            .iter()
            .any(|job| job.kind == JobKind::Build && job.handle.is_some() && job.state.is_none())
    });
    let to = relay.target();
    relay.cut(None);
    wait_until("yardd to see the worker gone", || {
        workers.get("lane-host").is_none()
    });
    // Three slices with no worker: on the pass's clock, past the claim's
    // lease unless each slice renewed it.
    let before = empty.load(Ordering::SeqCst);
    wait_until("three empty slices with no worker", || {
        empty.load(Ordering::SeqCst) >= before + 3
    });
    assert!(workers.get("lane-host").is_none());
    relay.cut(to.as_deref());
    wait_until("the worker to reconnect", || {
        workers.get("lane-host").is_some()
    });
    gate.open();
    let (lane, ok, report) = passing.end("the pass over the ticket");
    // No `ClaimLost`: each empty slice renewed the claim.
    assert!(ok, "{report}");
    let names = lane.names();
    assert_eq!(count(&lane, "build.done"), 1, "{names:?}");
    assert!(names.contains(&"push.done".to_string()), "{names:?}");
    assert!(!names.contains(&"parked".to_string()), "{names:?}");
}

/// A runner whose wait on a build fails: a yardd killed mid-build never
/// reads the build's end.
struct DieInWait<'a>(&'a RemoteJobRunner);

impl JobRunner for DieInWait<'_> {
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
        match job.0.contains("-build-") {
            true => Err(failed("yardd was killed".to_string())),
            false => self.0.wait_for(job, timeout),
        }
    }
    fn result(&self, job: &JobHandle) -> Result<crate::ports::job_runner::JobResult, PortError> {
        self.0.result(job)
    }
}

/// Run a pass over the lane's ticket that dies in its build's wait, leaving
/// the build running and unfinished in the store.
fn pass_dying_in_build(lane: &Lane) {
    use crate::service::{Ports, run_pass};
    let ports = Ports {
        store: &lane.store,
        code_host: &lane.code_host,
        jobs: &DieInWait(&lane.jobs),
        git: &lane.git,
    };
    let _ = run_pass(ports, &lane.config, &lane.shared, "lane-host", lane.ticket);
    assert_eq!(builds(lane).len(), 1);
}

/// A lane mid-build whose worker then dies, and the [`Gate`] that lets its
/// build end.
fn lane_with_a_dead_worker(name: &str) -> (Lane, Gate) {
    let gate = Gate::new(&format!("{name}-go"));
    let lane = Lane::open(name, "test -f widget.txt", &gate.harness(), false);
    pass_dying_in_build(&lane);
    let connection = lane.shared.workers.get("lane-host").unwrap();
    lane.shared.workers.remove(&connection);
    (lane, gate)
}

#[test]
fn forget_is_refused_until_the_lease_ends_then_parks_the_ticket_and_a_close_completes() {
    use crate::service::hosts::{FORGET_GRACE_MS, forget, lease_end};
    let (lane, _go) = lane_with_a_dead_worker("forget");
    let forget_at = |now: i64| {
        forget(
            &lane.store,
            &lane.config,
            &lane.shared,
            "lane-host",
            "switchyard",
            now,
        )
    };

    let refused = forget_at(now_ms()).unwrap_err();
    let allowed = lease_end(&lane.config, &lane.shared, "lane-host") + FORGET_GRACE_MS;
    assert!(refused.contains("lease has not ended"), "{refused}");
    assert!(refused.contains(&allowed.to_string()), "{refused}");
    assert!(!lane.names().contains(&"parked".to_string()));

    assert_eq!(forget_at(allowed).unwrap(), [lane.ticket]);
    let park = lane
        .events()
        .into_iter()
        .rfind(|event| event.name == "parked")
        .unwrap();
    assert_eq!(park.payload["reason"], "host_lost");
    assert_eq!(park.payload["for"], "flywheel");
    let events = lane.events();
    assert_eq!(crate::dispatcher::placed(&events), None);
    assert_eq!(crate::dispatcher::forgotten(&events), Some("lane-host"));
    assert!(
        lane.store
            .unfinished_jobs_on("lane-host")
            .unwrap()
            .is_empty()
    );
    assert_eq!(lane.shared.slots("lane-host").in_use(), 0);

    // The role closes it: the close runs on the box's clone, where removing
    // a worktree that is not there succeeds.
    let payload = serde_json::json!({"reason": "its host is gone", "by": "switchyard"});
    lane.store
        .request_close(lane.ticket, "close.requested", &payload)
        .unwrap();
    // The box's own clone of the repo, which yardd's roots name.
    let clone = lane.config.clones.join("example/widgets");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    let remote = lane.dir.join("remote.git");
    git(
        &lane.dir,
        &[
            "clone",
            "--quiet",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let live = crate::cli::live_ports(
        &lane.config,
        &yard_binary(),
        Some("example/widgets"),
        &Default::default(),
    )
    .unwrap();
    let report = {
        use crate::service::{Ports, run_pass};
        let ports = Ports {
            store: &lane.store,
            code_host: &lane.code_host,
            jobs: &live.jobs,
            git: &live.git,
        };
        let host = lane.config.service.host.clone();
        run_pass(ports, &lane.config, &lane.shared, &host, lane.ticket)
    };
    assert!(report.is_ok(), "{:?}", report.map(|report| report.outcome));
    assert_eq!(
        lane.store.ticket(lane.ticket).unwrap().state,
        crate::store::TicketState::Closed,
        "{:?}",
        lane.names()
    );
}

#[test]
fn a_forgotten_worker_that_connects_again_runs_nothing_and_loses_the_worktree() {
    use crate::service::hosts::{FORGET_GRACE_MS, forget, lease_end};
    let (lane, gate) = lane_with_a_dead_worker("forgotten-returns");
    let allowed = lease_end(&lane.config, &lane.shared, "lane-host") + FORGET_GRACE_MS;
    forget(
        &lane.store,
        &lane.config,
        &lane.shared,
        "lane-host",
        "switchyard",
        allowed,
    )
    .unwrap();
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    assert!(worktree.exists());
    let build = builds(&lane).pop().unwrap();
    // The build's harness has written the widget and waits at the gate.
    let dir = lane.state.join(&build);
    wait_until("the build's harness to reach the gate", || {
        worktree.join("widget.txt").exists()
    });
    assert!(!dir.join("exit").exists());
    let lock = fs::read_to_string(dir.join("lock")).unwrap();
    assert!(
        crate::ports::job_runner::live::alive(lock.trim()) && !gate.cancelled(),
        "the build still runs"
    );

    // The worker comes back.
    let returned = Arc::new(Worker::new(lane.worker.config.clone()).unwrap());
    let serving = returned.clone();
    serve_in_thread(serving);
    wait_until("the worker to connect", || {
        lane.shared.workers.get("lane-host").is_some()
    });
    // The registration's job snapshot may still list the build as running,
    // so its worktree is kept until a later registration after the stop.
    wait_until("the forgotten build to stop", || {
        gate.cancelled() && dir.join("exit").exists()
    });
    let connection = lane.shared.workers.get("lane-host").unwrap();
    lane.shared.workers.remove(&connection);
    let restarted = Arc::new(Worker::new(lane.worker.config.clone()).unwrap());
    serve_in_thread(restarted);
    wait_until("the worker to reconnect after the build stopped", || {
        lane.shared.workers.get("lane-host").is_some()
    });
    assert!(!worktree.exists(), "{worktree:?}");
    assert!(
        lane.state
            .join("closed")
            .join(lane.ticket.to_string())
            .exists()
    );
    assert!(gate.cancelled(), "the build's harness was not stopped");
    // Nothing of the ticket starts there again.
    gate.open();
    let mut order = check_order(&worktree);
    order.ticket = Some(lane.ticket);
    let launched = lane
        .jobs
        .workers
        .get("lane-host")
        .unwrap()
        .call(|id| Message::Launch {
            id,
            key: format!("{}-check-9000-9", lane.ticket),
            order: Box::new(order),
            token: None,
        });
    match launched {
        Err(PortError::Failed { message, .. }) => assert!(message.contains("closed"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(builds(&lane), [build]);
}
