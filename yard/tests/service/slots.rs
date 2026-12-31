use super::*;
use yard::dispatcher::running_jobs;

#[test]
fn a_restart_reserves_a_slot_for_each_unfinished_build_or_check_on_its_host_the_runner_has() {
    let world = World::new("recover");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let here = world.store.start_run(a, "lane-host").unwrap();
    let there = world.store.start_run(a, "other-host").unwrap();
    // A build job holds no slot (repos.md section 3); a running check does.
    world.store.new_job(here, a, JobKind::Build).unwrap();
    let build = world.store.new_job(here, a, JobKind::Check).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    let spec = JobSpec {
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
        kind: JobKind::Check,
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
    };
    jobs.start(&build.key, &spec).unwrap();
    world.store.new_job(here, a, JobKind::Review).unwrap();
    // Queued and never started: the runner has no job under its key.
    let queued = world.store.start_run(b, "lane-host").unwrap();
    world.store.new_job(queued, b, JobKind::Check).unwrap();
    let done = world.store.new_job(here, a, JobKind::Check).unwrap();
    world
        .store
        .finish_job(done.id, JobState::Succeeded, "log", None)
        .unwrap();
    // Running on another host: this host's runner cannot find it, and a
    // restart here must leave it unfinished.
    let far = world.store.new_job(there, a, JobKind::Check).unwrap();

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
    assert_eq!(shared.slots("lane-host").in_use(), 1);
    let rows = world.store.jobs(a).unwrap();
    assert_eq!(rows.iter().find(|j| j.id == far.id).unwrap().state, None);
}

/// A record with every field the runner gives.
fn full_usage() -> Usage {
    Usage {
        input_tokens: Some(144),
        output_tokens: Some(51_142),
        cache_read_tokens: Some(9_050_561),
        cache_write_tokens: Some(173_988),
        cost_usd: Some(4.23),
        cost_estimated: Some(false),
        ..Usage::default()
    }
}

#[test]
fn a_restart_keeps_the_usage_of_a_stopped_tickets_build() {
    let world = World::new("recover-usage");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = world.running_build(a);
    world
        .store
        .append_event(
            a,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.use_usage(full_usage());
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
    assert!(jobs.stopped().contains(&key));
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.usage, full_usage());
    assert_eq!(ended.tokens, Some(100));
}

/// yardd died after a check took slot 2 and launched, before its
/// `check.started` was written: the restart keeps the slot's kept number, and
/// a new build is not given slot 2's checkout while the check still uses it.
#[test]
fn a_restart_keeps_a_running_checks_kept_slot_number_with_no_check_started_event() {
    let world = World::new("recover-slot-number");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_check(a);
    world
        .store
        .keep_slot_hold(&yard::store::SlotHold {
            key: key.clone(),
            host: "lane-host".to_string(),
            ticket: Some(a.0),
            repo: "example/widgets".to_string(),
            slot: 2,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    let shared = Shared::new(2);
    let jobs = world.lanes.jobs.lock().unwrap();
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
    assert_eq!(slots.number(&key), Some(2));
    assert_eq!(
        slots.take("next", Duration::ZERO, &Default::default()),
        Ok(1)
    );
}

/// A lane with a running job and a slot-run hold on its host; the lane's
/// token, whose claim generation is set as a minted one's is.
fn lane_with_slot_hold(world: &World) -> (TicketId, String, String) {
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let key = format!("{job}.slot.1-1");
    let host = world.config().service.host.clone();
    world.shared.slots(&host).set_cap(3);
    world
        .shared
        .slots(&host)
        .take(&key, Duration::ZERO, &Default::default())
        .unwrap();
    let token = format!("yard_lane_{a}_release");
    let new = yard::store::NewToken {
        identity: format!("lane:{a}"),
        hash: yard::service::actor::hash(&token),
        scope: json!({}),
        bind_uid: None,
        ticket: Some(a),
        claim_gen: Some(1),
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    (a, key, token)
}

/// The pid `file` holds once its line is complete.
fn pid_in(file: &Path) -> Option<i32> {
    let text = std::fs::read_to_string(file).ok()?;
    text.strip_suffix('\n')?.parse().ok()
}

/// t-524: a real `yard slot run` caller is killed while its command runs.
/// Its guard sees the liveness pipe close, kills the command's group and
/// frees the slot, and a second `yard slot run`, waiting on the host's one
/// slot, takes it and runs.
#[test]
fn a_killed_slot_run_caller_frees_its_slot_to_the_next_build() {
    // No `{slot}` placeholders, so the guard makes no slot directory. It
    // still runs in the lane's worktree: it records itself under that
    // worktree's root before it claims the slot (repos.md section 3).
    let world = World::with("slot-caller-killed", |text| {
        text.replacen(
            "base_branch = \"main\"\n",
            "base_branch = \"main\"\njob_build_dir = \"worktree\"\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let token = claimed_lane_token(&world, a, holder, "yard_lane_slot_caller");
    let host = world.config().service.host.clone();
    // A build job holds no build slot of its own; only its slot runs do.
    world.shared.slots(&host).free_key(&job);
    world.shared.slots(&host).set_cap(1);
    // The lane reaches yardd over the network API, as a lane on a worker
    // does: a test cannot be the lane's user on the socket.
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(120),
    };
    std::thread::spawn(move || console.serve(listener));
    let worktrees = world.config().worktrees.clone();
    let lane = worktrees.join("example/widgets").join(a.to_string());
    std::fs::create_dir_all(&lane).unwrap();
    let init = hermetic::command("git")
        .args(["init", "-q"])
        .current_dir(&lane)
        .status()
        .unwrap();
    assert!(init.success());
    let next_freer = std::cell::Cell::new(0);
    let slot_run = |script: &str| {
        let n = next_freer.get();
        next_freer.set(n + 1);
        let freer_file = world.dir.join(format!("freer-{n}.pid"));
        let child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .env("YARD_TEST_FREER_PID", &freer_file)
            .current_dir(&lane)
            .env("YARD_URL", &url)
            .env("YARD_TOKEN", &token)
            // As a placed role session names itself, with no `YARD_JOB`.
            .env("YARD_SLOT_JOB", &job)
            .env_remove("YARD_JOB")
            .args(["slot", "run", "--", "sh", "-c", script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        freer_support::GuardedChild::new(child, freer_file, worktrees.join(".guards"), &job)
    };
    let held = || world.shared.slots(&host).numbers();

    // The first build's command, its group's leader, says its pid and runs on.
    let first_pid = world.dir.join("first.pid");
    let mut first = slot_run(&format!("echo $$ > {}; sleep 300", first_pid.display()));
    wait_until("the first build's command runs", || {
        pid_in(&first_pid).is_some()
    });
    first.observe_guard();
    let group = pid_in(&first_pid).unwrap();
    let first_key = held()
        .get(&1)
        .cloned()
        .expect("the first build holds slot 1");
    assert!(first_key.starts_with(&job), "{first_key}");
    assert!(
        worktrees.join(".guards").join(&first_key).exists(),
        "the first build's guard is not recorded under the worktrees root"
    );

    // The second waits for the one slot; its command says whether any
    // process of the first's group was left when it began, then waits to be
    // let go.
    let (second_ran, go) = (world.dir.join("second"), world.dir.join("go"));
    let mut second = slot_run(&format!(
        "if kill -0 -{group} 2>/dev/null; then echo left; else echo gone; fi > {ran}.tmp; \
         mv {ran}.tmp {ran}; while [ ! -e {go} ]; do sleep 0.05; done",
        ran = second_ran.display(),
        go = go.display(),
    ));
    wait_until("the second build waits for the slot", || {
        world.shared.slots(&host).queued() == 1
    });
    assert!(!second_ran.exists(), "the second ran while the first held");

    // The caller dies: SIGKILL, so nothing of its own frees the slot.
    first.kill().unwrap();
    first.wait().unwrap();

    wait_until("the second build's command runs", || second_ran.exists());
    second.observe_guard();
    assert_eq!(
        std::fs::read_to_string(&second_ran).unwrap(),
        "gone\n",
        "a process of the killed caller's group outlived its slot"
    );
    // SAFETY: signal 0 only asks whether any process of the group is left.
    assert_ne!(
        unsafe { libc::kill(-group, 0) },
        0,
        "the first's group is left"
    );
    let second_key = held()
        .get(&1)
        .cloned()
        .expect("the second build holds slot 1");
    assert_ne!(second_key, first_key, "slot 1 is still the first build's");
    assert_eq!(held().len(), 1);

    std::fs::write(&go, "").unwrap();
    wait_until("the second build ends", || {
        second.try_wait().unwrap().is_some()
    });
    assert_eq!(second.wait().unwrap().code(), Some(0));
    wait_until("the second build frees its slot", || held().is_empty());
}

#[test]
fn a_guard_frees_its_slot_with_the_lane_token_an_owner_stop_revoked() {
    let world = World::new("slot-free-revoked");
    let (a, key, token) = lane_with_slot_hold(&world);
    let host = world.config().service.host.clone();
    // The owner's stop revokes the lane's token, then kills the job; the
    // guard frees its slot once its command's group is gone.
    world
        .store
        .revoke_tokens(
            &yard::store::Revoke::Identity(&format!("lane:{a}")),
            "admin",
        )
        .unwrap();
    let args = ["slot", "free", key.as_str()];
    // The token no longer opens any other command...
    let refused = ask_as(&world, &["ticket", "list"], own() + 1, Some(&token));
    assert_eq!(refusal(refused), "unauthorized");
    assert!(world.shared.slots(&host).number(&key).is_some());
    // ...but a free of its own slot, over the socket and over the network.
    let freed = ask_as(&world, &args, own() + 1, Some(&token));
    assert!(matches!(freed, Response::Ok(_)), "{freed:?}");
    assert!(world.shared.slots(&host).number(&key).is_none());
    world
        .shared
        .slots(&host)
        .take(&key, Duration::ZERO, &Default::default())
        .unwrap();
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    let (_, freed, _) = world
        .server()
        .answer_bearer(&request, &token, "10.0.0.2:1", &mut || false);
    assert!(matches!(freed, Response::Ok(_)), "{freed:?}");
    assert!(world.shared.slots(&host).number(&key).is_none());
    // It frees only its own lane's slots.
    world
        .shared
        .slots(&host)
        .take(&key, Duration::ZERO, &Default::default())
        .unwrap();
    let other = world.ticket("b", TicketKind::Task);
    let other_token = "yard_lane_other_release";
    world
        .store
        .issue_token(
            &yard::store::NewToken {
                identity: format!("lane:{other}"),
                hash: yard::service::actor::hash(other_token),
                scope: json!({}),
                bind_uid: None,
                ticket: Some(other),
                claim_gen: Some(1),
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    let refused = ask_as(&world, &args, own() + 1, Some(other_token));
    assert!(refusal(refused).contains("not"), "another lane's token");
    assert!(world.shared.slots(&host).number(&key).is_some());
}

/// The peer end of a fake worker answers each `cache` call with `answer`,
/// on a thread of its own; the calls it saw come back through `seen`.
fn answer_cache_calls(
    shared: &Arc<Shared>,
    host: &str,
    peer: std::net::TcpStream,
    answer: serde_json::Value,
) -> std::sync::mpsc::Receiver<yard::worker::protocol::CacheCall> {
    use std::io::BufRead;
    use yard::worker::protocol::Message;
    let (seen, calls) = std::sync::mpsc::channel();
    let (shared, host) = (shared.clone(), host.to_string());
    std::thread::spawn(move || {
        let mut lines = std::io::BufReader::new(peer);
        let mut line = String::new();
        while lines.read_line(&mut line).is_ok_and(|read| read > 0) {
            if let Ok(Message::Cache { id, call }) = serde_json::from_str(&line) {
                let _ = seen.send(call);
                let reply = Message::Reply {
                    id,
                    ok: answer.clone(),
                };
                shared.workers.get(&host).unwrap().receive(reply);
            }
            line.clear();
        }
    });
    calls
}

/// A world whose service host runs through a worker, as `enforcing`'s does,
/// and the peer end of that worker's connection.
fn world_with_worker(name: &str) -> (World, std::net::TcpStream) {
    let world = World::with(name, |text| {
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
    let host = world.config().service.host.clone();
    let repos: Vec<String> = world.config().repos.keys().cloned().collect();
    let repos: Vec<&str> = repos.iter().map(String::as_str).collect();
    let peer = fake_worker(&world.shared, &host, &repos);
    (world, peer)
}

#[test]
fn a_worker_hosts_cache_is_cleared_through_its_runner_while_no_build_of_the_repo_holds_a_slot() {
    let (world, peer) = world_with_worker("cache-clear-worker");
    let host = world.config().service.host.clone();
    assert!(world.config().remote(&host));
    let repo = world.config().repos.keys().next().unwrap().clone();
    let calls = answer_cache_calls(&world.shared, &host, peer, json!(true));
    // A build of the repo holds a slot: refused, and the worker is not asked.
    let need = yard::service::gate::Need {
        repo: repo.clone(),
        ..Default::default()
    };
    world
        .shared
        .slots(&host)
        .take("c1", Duration::ZERO, &need)
        .unwrap();
    let args = ["cache", "clear", "--repo", repo.as_str()];
    let refused = refusal(ask_as(&world, &args, own(), None));
    assert!(refused.contains("hold a slot"), "{refused}");
    assert!(calls.try_recv().is_err());
    // Once it is freed, the worker's runner is told to remove the cache.
    world.shared.slots(&host).free_key("c1");
    let cleared = world.ask(&args);
    assert_eq!(cleared.value["removed"], true, "{cleared:?}");
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(10)).unwrap(),
        yard::worker::protocol::CacheCall::Clear { repo }
    );
}

#[test]
fn status_shows_each_slot_directory_a_workers_runner_reports() {
    let (world, peer) = world_with_worker("status-worker-slot-dirs");
    let host = world.config().service.host.clone();
    let reply = json!([{"repo": "example/widgets", "dir": "slot-2", "gb": 12.5}]);
    answer_cache_calls(&world.shared, &host, peer, reply);
    let status = world.ask(&["status"]);
    let dirs = &status.value["hosts"][0]["slot_dirs"];
    assert_eq!(
        dirs,
        &json!([{"repo": "example/widgets", "dir": "slot-2", "slot_dir_gb": 12.5}]),
        "{}",
        status.value
    );
    assert!(
        status.text.contains("example/widgets slot-2 12.5 GB"),
        "{}",
        status.text
    );
}

#[test]
fn status_does_not_wait_for_a_worker_that_does_not_answer_for_its_slot_directories() {
    // The peer end is held and never read: the worker's runner is stuck.
    let (world, _peer) = world_with_worker("status-worker-silent");
    // Each status returns with no slot directories though the read never
    // ends: a status that waited on the worker would not return. No clock is
    // read; the second status finds the first's read still going and takes
    // what is known.
    let status = world.ask(&["status"]);
    assert_eq!(status.value["hosts"][0]["slot_dirs"], json!([]));
    let status = world.ask(&["status"]);
    assert_eq!(status.value["hosts"][0]["slot_dirs"], json!([]));
}

#[test]
fn a_service_stop_keeps_the_usage_of_the_jobs_it_ends() {
    let world = World::new("stop-usage");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.use_usage(full_usage());
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    assert!(jobs.stopped().contains(&key));
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert_eq!(ended.usage, full_usage());
}

#[test]
fn a_record_that_cannot_be_read_after_a_stop_leaves_the_job_to_be_read_again() {
    let mut world = World::new("stop-unreadable");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.use_usage(full_usage());
    jobs.fail_next_result();
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    drop(jobs);
    // The worker dropped before it gave the record: the job is not ended with
    // unknown usage, and the dispatcher reads it again.
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    assert!(world.shared.lock().unstopped.values().any(|t| *t == a));

    world.tick();
    world.assert_stopped(a, &key);
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.usage, full_usage());

    // The same at a restart.
    let b = world.ticket("b", TicketKind::Task);
    let key = world.running_build(b);
    world
        .store
        .append_event(
            b,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_result();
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
    assert!(jobs.stopped().contains(&key));
    assert_eq!(world.store.unfinished_jobs(b).unwrap().len(), 1);
    assert!(shared.lock().unstopped.values().any(|t| *t == b));
}

#[test]
fn a_restart_stops_and_ends_an_unfinished_row_the_runner_cannot_find() {
    let world = World::new("recover-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let build = world.store.new_job(run, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();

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

    // The supervisor may yet arrive, so the runner is told to stop the key
    // before anything is admitted; the row is ended and holds no slot.
    assert_eq!(jobs.stopped(), std::slice::from_ref(&build.key));
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert!(ended.log.unwrap().starts_with("not started"));
}

impl World {
    /// A build of `ticket` on this host that a pass started and no pass
    /// waits on now: unfinished, running in the runner, holding a slot.
    pub(super) fn running_build(&self, ticket: TicketId) -> String {
        self.running_job(ticket, JobKind::Build)
    }

    /// A check of `ticket` running as `running_build`'s build does: a check
    /// is the job that holds a build slot.
    pub(super) fn running_check(&self, ticket: TicketId) -> String {
        self.running_job(ticket, JobKind::Check)
    }

    fn running_job(&self, ticket: TicketId, kind: JobKind) -> String {
        let run = self.store.start_run(ticket, "lane-host").unwrap();
        let build = self.store.new_job(run, ticket, kind).unwrap();
        let spec = JobSpec {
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
            kind,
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
        };
        let jobs = self.lanes.jobs.lock().unwrap();
        let handle = jobs.start(&build.key, &spec).unwrap();
        self.shared
            .slots("lane-host")
            .reserve(&build.key, Some(&handle));
        build.key
    }

    /// The build under `key` was stopped and ended, and holds no slot.
    fn assert_stopped(&self, ticket: TicketId, key: &str) {
        assert_eq!(self.shared.slots("lane-host").in_use(), 0);
        assert!(
            self.lanes
                .jobs
                .lock()
                .unwrap()
                .stopped()
                .contains(&key.to_string())
        );
        assert_eq!(self.store.unfinished_jobs(ticket).unwrap(), []);
    }
}

#[test]
fn a_pass_failed_park_stops_the_ticket_s_running_build_and_frees_its_slot() {
    let mut world = World::new("park-frees");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    world.lanes.errors.store(MAX_ERRORS, Ordering::SeqCst);
    for _ in 0..MAX_ERRORS {
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    assert_eq!(world.last_event(a), "parked");
    world.assert_stopped(a, &key);
}

#[test]
fn a_stop_that_fails_after_a_park_is_tried_again_on_the_next_tick() {
    let mut world = World::new("park-stop-retry");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    world.lanes.jobs.lock().unwrap().fail_next_stop();
    world.lanes.errors.store(MAX_ERRORS, Ordering::SeqCst);
    for _ in 0..MAX_ERRORS {
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    assert_eq!(world.last_event(a), "parked");
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);

    assert_eq!(world.tick(), []);
    world.assert_stopped(a, &key);
    assert!(world.shared.lock().unstopped.is_empty());
}

#[test]
fn a_stop_that_fails_before_listing_the_jobs_is_tried_again_on_the_next_tick() {
    let mut world = World::new("park-listing-retry");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    world.lanes.stop_errors.store(1, Ordering::SeqCst);
    world.lanes.errors.store(MAX_ERRORS, Ordering::SeqCst);
    for _ in 0..MAX_ERRORS {
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    assert_eq!(world.last_event(a), "parked");
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);
    assert!(world.shared.lock().unlisted.contains(&a));

    assert_eq!(world.tick(), []);
    world.assert_stopped(a, &key);
    assert!(world.shared.lock().unlisted.is_empty());
}

#[test]
fn the_spend_brake_at_launch_stops_the_ticket_s_running_build_and_frees_its_slot() {
    let mut world = World::new("brake-frees");
    let spent = |id: TicketId, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job_using(
                job.id,
                JobState::Succeeded,
                "log",
                Some(100),
                &paid(cost_usd),
            )
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 1.0);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, FACTOR + 0.5);
    let key = world.running_build(costly);

    assert_eq!(world.tick(), []);
    assert_eq!(world.last_event(costly), "spend.stopped");
    world.assert_stopped(costly, &key);
    assert!(!world.shared.lock().running.contains(&costly));
}

#[test]
fn a_restart_stops_and_ends_a_parked_ticket_s_build_instead_of_reserving_it() {
    let world = World::new("recover-parked");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = world.running_build(a);
    world
        .store
        .append_event(
            a,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();

    // yardd restarts: its slots are empty, the row and the job are not.
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    assert!(jobs.find(&key).unwrap().is_some());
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
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert!(jobs.stopped().contains(&key));
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
}

/// yardd restarts with `ticket`'s unfinished check on this host whose stop
/// fails: startup completes, the check keeps its slot and its ticket is
/// unstopped; the next tick stops it, ends it and frees the slot.
fn a_failed_stop_at_restart_is_tried_again_on_the_next_tick(mut world: World, ticket: TicketId) {
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let build = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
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
    assert!(jobs.stopped().is_empty());
    drop(jobs);
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);
    assert!(world.shared.lock().unstopped.values().any(|t| *t == ticket));
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);

    world.tick();
    world.assert_stopped(ticket, &build.key);
    assert!(world.shared.lock().unstopped.is_empty());
}

#[test]
fn a_restart_whose_stop_of_a_stopped_ticket_s_job_fails_carries_on() {
    let world = World::new("recover-stop-fails");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(
            a,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    a_failed_stop_at_restart_is_tried_again_on_the_next_tick(world, a);
}

#[test]
fn a_restart_whose_stop_of_a_job_the_runner_cannot_find_fails_carries_on() {
    let world = World::new("recover-lost-stop-fails");
    let a = world.ticket("a", TicketKind::Task);
    a_failed_stop_at_restart_is_tried_again_on_the_next_tick(world, a);
}

/// A restart reserved a slot for a check whose stop failed; the next
/// reservation (a worker host retries it) stops it, which frees that slot.
#[test]
fn a_retried_reservation_frees_the_slot_a_failed_stop_kept() {
    let world = World::new("recover-retry-frees");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let build = world.store.new_job(run, a, JobKind::Check).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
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
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);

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
    assert!(jobs.stopped().contains(&build.key));
    assert_eq!(world.shared.slots("lane-host").in_use(), 0);
    assert!(world.shared.lock().unstopped.is_empty());
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
}

/// A tick stops again only the job whose stop failed, not the ticket's
/// other jobs, and not while the host's worker has yet to register.
#[test]
fn a_tick_stops_again_only_the_job_whose_stop_failed() {
    let mut world = World::new("unstopped-one-job");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let healthy = world.running_check(a);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let lost = world.store.new_job(run, a, JobKind::Check).unwrap();
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.fail_next_stop();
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
    assert_eq!(world.shared.slots("lane-host").in_use(), 2);
    world.shared.lock().paused = true;
    world.shared.lock().awaiting.insert("lane-host".to_string());

    world.tick();
    assert!(world.lanes.jobs.lock().unwrap().stopped().is_empty());
    assert_eq!(world.shared.slots("lane-host").in_use(), 2);

    world.shared.lock().awaiting.clear();
    world.tick();
    let stopped = world.lanes.jobs.lock().unwrap().stopped();
    assert!(stopped.contains(&lost.key));
    assert!(!stopped.contains(&healthy));
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);
    assert!(world.shared.lock().unstopped.is_empty());
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
}

#[test]
fn the_spend_brake_stops_a_ticket_between_its_jobs() {
    let mut world = World::new("brake-jobs");
    let spent = |id: TicketId, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job_using(
                job.id,
                JobState::Succeeded,
                "log",
                Some(100),
                &paid(cost_usd),
            )
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 1.0);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    // Under the brake at launch; the question pass's $1, the first job, puts
    // it over.
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, FACTOR - 0.5);
    world.lanes.jobs.lock().unwrap().use_usage(paid(1.0));

    assert_eq!(world.tick(), [costly]);
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["cost_usd"], FACTOR + 0.5);
    assert!(events.iter().any(|event| event.name == "questions.done"));
    assert!(!events.iter().any(|event| event.name == "build.done"));
    // The build the conductor recorded is ended as not started, so nothing
    // unfinished is left behind the stop.
    assert_eq!(world.store.unfinished_jobs(costly).unwrap(), []);
    let build = world.store.jobs(costly).unwrap().pop().unwrap();
    assert_eq!(
        (build.kind, build.state),
        (JobKind::Build, Some(JobState::Failed))
    );
    assert!(build.log.unwrap().starts_with("not started"));
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
}

/// t-797, pipeline.md section 2: a reviewer job's token takes, claims and
/// frees a build slot for its own job over the socket, under every `enforce`
/// value; another job's slot is refused it, and its free still lands once
/// the token is revoked.
#[test]
fn a_reviewer_token_takes_claims_and_frees_a_slot_for_its_own_job_only() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("reviewer-slot-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let holder = "run@lane-host";
        world
            .store
            .claim(a, holder, Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(a, "lane-host").unwrap();
        let review = world.store.new_job(run, a, JobKind::Review).unwrap();
        let other = world.store.new_job(run, a, JobKind::Behaviour).unwrap();
        let hash = yard::service::actor::hash("yard_reviewer_slot");
        world
            .store
            .issue_reviewer_token(a, holder, &hash, &review.key)
            .unwrap();
        let token = "yard_reviewer_slot";
        let host = world.config().service.host.clone();
        world.shared.slots(&host).set_cap(3);
        let ask = |args: &[&str]| ask_as(&world, args, own() + 3, Some(token));

        let other_take = ask(&["slot", "take", "--job", &other.key]);
        let error = refusal(other_take);
        assert!(error.contains("another job"), "{enforce}: {error}");

        let Response::Ok(taken) = ask(&["slot", "take", "--job", &review.key]) else {
            panic!("{enforce}: own take refused");
        };
        let key = taken.value["key"].as_str().unwrap().to_string();
        let claimed = ask(&["slot", "claim", &key, "--pid", "1"]);
        assert!(matches!(claimed, Response::Ok(_)), "{enforce}: {claimed:?}");
        // A key of another job is refused its claim and free.
        let foreign = format!("{}.slot.1-1", other.key);
        for verb in ["claim", "free"] {
            let error = refusal(ask(&["slot", verb, &foreign]));
            assert!(error.contains("another job"), "{enforce} {verb}: {error}");
        }
        let freed = ask(&["slot", "free", &key]);
        assert!(matches!(freed, Response::Ok(_)), "{enforce}: {freed:?}");
        assert!(world.shared.slots(&host).number(&key).is_none());

        // Revoked, its free of its own slot still lands.
        let Response::Ok(taken) = ask(&["slot", "take", "--job", &review.key]) else {
            panic!("{enforce}: second take refused");
        };
        let key = taken.value["key"].as_str().unwrap().to_string();
        world
            .store
            .revoke_tokens(
                &yard::store::Revoke::Identity(&format!("reviewer:{a}")),
                "admin",
            )
            .unwrap();
        assert_eq!(refusal(ask(&["ticket", "list"])), "unauthorized");
        let freed = ask(&["slot", "free", &key]);
        assert!(matches!(freed, Response::Ok(_)), "{enforce}: {freed:?}");
        assert!(world.shared.slots(&host).number(&key).is_none());
    }
}

/// D-857-1: a pass waiting on a job its host then lost (the host registered
/// again without it, and yardd ended it as lost) counts toward no failure
/// limit: reboots in a row never park the ticket `pass_failed`.
#[test]
fn a_pass_waiting_on_a_job_its_host_lost_counts_no_failure() {
    // One error would park the ticket.
    let mut world = World::with("lost-no-failure", |text| {
        format!("{text}\n[limits]\npass_errors = 1\n")
    });
    let a = world.ticket("a", TicketKind::Task);
    world.running_build(a);
    for _ in 0..=MAX_ERRORS {
        let (path, clock) = (world.config().database.clone(), world.clock.clone());
        world.lanes.jobs.lock().unwrap().fail_next_wait(move || {
            let store = Store::open(&path, clock).unwrap();
            for job in store.unfinished_jobs(a).unwrap() {
                let none = (None, Usage::default());
                store
                    .end_job_unfenced(&job.key, yard::service::LOST_ON_REGISTER, none)
                    .unwrap();
            }
        });
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    let parked = world.store.events(a).unwrap();
    assert!(
        parked.iter().all(|event| event.name != "parked"),
        "{:?}",
        parked.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    let runs = world.store.jobs(a).unwrap();
    assert!(
        runs.iter()
            .any(|job| job.log.as_deref() == Some(yard::service::LOST_ON_REGISTER))
    );
}

/// worker.md section 6b: a job running when its ticket is blocked is read
/// when it ends, so the ticket waits with no running mark and no stall alert.
#[test]
fn a_ticket_blocked_under_a_build_waits_with_no_running_mark_or_stall() {
    let mut world = World::new("blocked-build");
    let a = world.ticket("a", TicketKind::Task);
    let on = world.ticket("on", TicketKind::Task);
    world.ask(&["ticket", "mark", &on.to_string(), "run"]);
    // The second job a task is sent is its build: the pass that starts it
    // ends before reading it, and the job runs on.
    world.lanes.jobs.lock().unwrap().drop_host_after_waits(1);
    assert_eq!(world.tick(), [a]);
    let under_way = world.store.unfinished_jobs(a).unwrap();
    assert_eq!(under_way.len(), 1);
    assert_eq!(under_way[0].kind, JobKind::Build);
    world.store.block(a, on).unwrap();

    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
    let jobs = world.store.jobs(a).unwrap().len();
    // Past the stall alert's 45 minutes of quiet.
    for _ in 0..2 {
        world.clock.advance(Duration::from_secs(46 * 60));
        assert_eq!(world.tick(), []);
    }

    assert_eq!(world.store.jobs(a).unwrap().len(), jobs);
    assert!(!running_jobs(world.config(), &world.shared).contains(&a));
    let open = world.store.open_conditions().unwrap();
    assert!(
        !open.iter().any(|c| c.name == format!("stall:{a}")),
        "{open:?}"
    );
}
