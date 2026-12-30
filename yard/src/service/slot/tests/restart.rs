//! Tests of restart and worker registration restoration. Edit when those behaviors change.

use super::*;

/// After a restart a worker host's holds are restored only when its worker
/// registers; a take before then must not be given a slot (t-922).
#[test]
fn a_take_on_a_host_whose_holds_are_not_yet_restored_gets_no_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let shared = Shared::new(2);
    shared.lock().awaiting.insert(host.clone());
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert!(taken.value.get("slot").is_none(), "{:?}", taken.value);
    assert_eq!(shared.slots(&host).in_use(), 0);
}

/// After a restart the review worker's holds are restored as it registers;
/// a take before then gets no slot (t-922), and one after does.
#[test]
fn a_take_on_the_review_worker_before_it_registers_gets_no_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    let id = ticket(&store, "t", &[]).id;
    let run = store.start_run(id, &host).unwrap();
    let job = store.new_job(run, id, JobKind::Verify).unwrap().key;
    store
        .order_review(&job, &crate::types::CommitSha("a".repeat(40)))
        .unwrap();
    let review = crate::store::REVIEW_WORKER;
    shared.slots(review).set_cap(1);
    let ask = || {
        take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
    };
    let before = ask().unwrap();
    assert!(before.value.get("slot").is_none(), "{:?}", before.value);
    assert_eq!(shared.slots(review).in_use(), 0);
    let _peer = connect(&shared, review);
    assert_eq!(ask().unwrap().value["slot"], 1);
}

/// A kept hold of a slot run, as a restart finds it.
fn kept(store: &Store, host: &str, id: TicketId, key: &str, slot: u32) {
    let far = crate::ports::job_runner::remote::now_ms() + 3_600_000;
    store
        .keep_slot_hold(&SlotHold {
            key: key.to_string(),
            host: host.to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(far),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
}

/// The restore a worker's registration runs: its kept holds reserved,
/// and the host no longer awaited.
fn restore(config: &Config, store: &Store, shared: &Shared, host: &str) {
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    crate::service::reserve_unfinished(store, config, host, shared, &jobs, None, Some(&[]))
        .unwrap();
    shared.lock().awaiting.remove(host);
}

/// Startup recovery must look at the check's execution host, not its lane.
#[test]
fn restart_recovers_a_cross_host_check_on_its_execution_host() {
    for listed in [true, false] {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, "lane-host").unwrap();
        let check = store.new_job(run, id, JobKind::Check).unwrap();
        store.set_job_host(check.id, "check-host").unwrap();
        store.set_job_handle(check.id, &check.key).unwrap();
        let shared = Shared::new(1);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(
            &store,
            &config,
            "lane-host",
            &shared,
            &jobs,
            Some(&[]),
            Some(&[]),
        )
        .unwrap();
        assert!(store.jobs(id).unwrap()[0].ended_at.is_none());
        assert_eq!(shared.slots("lane-host").in_use(), 0);

        let entries = [crate::worker::protocol::JobEntry {
            key: check.key.clone(),
            state: crate::worker::protocol::JobDirState::Running,
            tools: None,
        }];
        let reported: &[crate::worker::protocol::JobEntry] = if listed { &entries } else { &[] };
        crate::service::reserve_unfinished(
            &store,
            &config,
            "check-host",
            &shared,
            &jobs,
            Some(reported),
            Some(&[]),
        )
        .unwrap();
        let recovered = &store.jobs(id).unwrap()[0];
        if listed {
            assert!(recovered.ended_at.is_none());
            assert_eq!(shared.slots("check-host").in_use(), 1);
        } else {
            assert!(recovered.ended_at.is_some());
            assert_eq!(recovered.log.as_deref(), Some(crate::store::LOST_UNREAD));
        }
    }
}

/// A worker's first registration reports a dead supervisor even when no
/// ticket pass is available to collect the job.
#[test]
fn restart_ends_a_job_reported_lost_without_a_waiting_pass() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, key) = lane(&store, &host);
    let shared = Shared::new(1);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let entries = [crate::worker::protocol::JobEntry {
        key: key.clone(),
        state: crate::worker::protocol::JobDirState::Lost,
        tools: None,
    }];
    crate::service::reserve_unfinished(
        &store,
        &config,
        &host,
        &shared,
        &jobs,
        Some(&entries),
        Some(&[]),
    )
    .unwrap();
    let job = store
        .jobs(id)
        .unwrap()
        .into_iter()
        .find(|job| job.key == key)
        .unwrap();
    assert_eq!(job.log.as_deref(), Some(crate::store::LOST_UNREAD));
    assert!(job.ended_at.is_some());
    assert_eq!(jobs.stopped(), [key]);
    assert_eq!(shared.slots(&host).in_use(), 0);
}

/// A local job with a recorded handle and no supervisor is lost, not a
/// launch that never started, even when its result cannot be read.
#[test]
fn restart_ends_a_local_job_whose_supervisor_is_gone() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, key) = lane(&store, &host);
    let id_of_job = store.jobs(id).unwrap()[0].id;
    store.set_job_handle(id_of_job, "missing-handle").unwrap();
    let shared = Shared::new(1);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
        .unwrap();
    let job = store
        .jobs(id)
        .unwrap()
        .into_iter()
        .find(|job| job.key == key)
        .unwrap();
    assert_eq!(job.log.as_deref(), Some(crate::store::LOST_UNREAD));
    assert_eq!(jobs.stopped(), [key]);
}

/// While a deploy is not confirmed a restored store would not know that
/// yardd ended a local job, so none is ended and none launches until it is
/// (docs/design/worker.md, section 9a).
#[test]
fn a_start_in_a_deploy_ends_a_local_job_only_once_it_is_confirmed() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, key) = lane(&store, &host);
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store
        .deploy_step(deploy.id, crate::store::DeployStep::Workers)
        .unwrap();
    let shared = Shared::new(1);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let ended = || store.jobs(id).unwrap()[0].ended_at.is_some();

    crate::service::reserve_at_start(&config, &store, &shared, &|| Ok(&jobs)).unwrap();
    let reserve =
        || crate::service::pass::reserve_confirmed(&config, &store, &shared, &|| Ok(&jobs));
    assert!(!reserve().unwrap());
    assert!(!ended());
    assert_eq!(jobs.stopped(), Vec::<String>::new());
    assert!(shared.lock().awaiting.contains(&host));

    store.confirm_deploy(deploy.id).unwrap();
    assert!(reserve().unwrap());
    assert!(ended(), "{key}");
    assert!(!shared.lock().awaiting.contains(&host));
}

/// t-922: a slot run's command that still runs across a restart keeps
/// its slot. A take before the worker registers waits, and one after is
/// given another free slot, never the running command's.
#[test]
fn a_live_hold_from_before_a_restart_is_not_given_to_another_build() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let live = format!("{job}{MARK}1-1");
    kept(&store, &host, id, &live, 1);
    let shared = Shared::new(2);
    shared.lock().awaiting.insert(host.clone());
    let take_now = |bound| take(&config, &store, &shared, id, &job, bound, &mut never());
    let held = take_now(Duration::ZERO).unwrap();
    assert_eq!(held.value["held"], "restoring", "{:?}", held.value);
    assert_eq!(shared.slots(&host).in_use(), 0);
    restore(&config, &store, &shared, &host);
    assert_eq!(shared.slots(&host).number(&live), Some(1));
    // The fake runner has no job, so the restore ended the first lane's:
    // the next build is another lane's.
    let (next, next_job) = lane(&store, &host);
    let taken = take(
        &config,
        &store,
        &shared,
        next,
        &next_job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(taken.value["slot"], 2, "{:?}", taken.value);
}

/// t-922: holds at the host's cap before a restart keep it at the cap
/// after: a new build waits.
#[test]
fn holds_at_the_cap_before_a_restart_hold_a_new_build_after_it() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    kept(&store, &host, id, &format!("{job}{MARK}1-1"), 1);
    kept(&store, &host, id, &format!("{job}{MARK}1-2"), 2);
    let shared = Shared::new(2);
    shared.lock().awaiting.insert(host.clone());
    let take_now = |bound| take(&config, &store, &shared, id, &job, bound, &mut never());
    assert_eq!(take_now(Duration::ZERO).unwrap().value["held"], "restoring");
    restore(&config, &store, &shared, &host);
    assert_eq!(shared.slots(&host).in_use(), 2);
    let (next, next_job) = lane(&store, &host);
    let held = take(
        &config,
        &store,
        &shared,
        next,
        &next_job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(held.value["held"], "full", "{:?}", held.value);
    assert_eq!(shared.slots(&host).in_use(), 2);
}

/// A take that waits on a host being restored is given its slot once
/// the worker registers, within its wait.
#[test]
fn a_waiting_take_gets_its_slot_once_the_hosts_holds_are_restored() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let shared = Shared::new(2);
    shared.lock().awaiting.insert(host.clone());
    let bound = Duration::from_secs(20);
    let taken = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            shared.lock().awaiting.remove(&host);
        });
        take(&config, &store, &shared, id, &job, bound, &mut never()).unwrap()
    });
    assert_eq!(taken.value["slot"], 1, "{:?}", taken.value);
}

#[test]
fn a_slot_runs_hold_comes_back_after_a_restart_with_its_number() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    // yardd took slot 2 for a slot run, and died with it running.
    let key = format!("{job}{MARK}1-1");
    let hold = |key: &str, slot: u32, until_ms: Option<i64>| SlotHold {
        key: key.to_string(),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms,
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    let far = crate::ports::job_runner::remote::now_ms() + 3_600_000;
    store.keep_slot_hold(&hold(&key, 2, Some(far))).unwrap();
    // A hold whose guard must have ended it long ago is dropped.
    let old = format!("{job}{MARK}0-9");
    store.keep_slot_hold(&hold(&old, 1, Some(1))).unwrap();
    let shared = Shared::new(2);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
        .unwrap();
    let slots = shared.slots(&host);
    assert_eq!(slots.number(&key), Some(2));
    assert_eq!(slots.number(&old), None);
    assert_eq!(store.slot_holds(&host).unwrap().len(), 1);
    // Claimed before the restart: it comes back claimed.
    assert!(!slots.is_unclaimed(&key));
    // The next build is not given the restarted command's slot.
    let need = Need::of(&config, "example/widgets", id);
    assert_eq!(slots.take("next", Duration::ZERO, &need), Ok(1));
    assert!(slots.take("later", Duration::ZERO, &need).is_err());
}

/// A build that started just before yardd restarted still holds its
/// slot: on a host that reads its CPU pressure the next build waits out
/// the rest of the 30 seconds since that start, not a fresh 30 or none
/// (repos.md, Amendment 2026-12-12). A start before the migration, with
/// no time kept, spaces nothing.
#[test]
fn a_restart_keeps_the_spacing_after_the_build_that_started_last() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, clock) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let key = format!("{job}{MARK}1-1");
    store
        .keep_slot_hold(&SlotHold {
            key: key.clone(),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    assert!(store.latest_slot_start(&host).unwrap().is_some());
    clock.advance(Duration::from_secs(12));
    let shared = Shared::new(4);
    let slots = shared.slots(&host);
    slots.set_clock(clock.clone());
    slots.set_gauges(Some(crate::gauges::Gauges {
        cpu_pressure: Some(5),
        ..Default::default()
    }));
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
        .unwrap();
    assert_eq!(slots.number(&key), Some(1));
    let need = Need::of(&config, "example/widgets", id);
    assert_eq!(
        slots.take("next", Duration::ZERO, &need),
        Err(crate::service::gate::HeldBack::Spacing { left_secs: 18 })
    );
}

/// A guard running at a restart that has not claimed its slot leaves the
/// hold unclaimed: nothing else starts beside it, and the 30 seconds
/// between build starts run from the guard's real claim, ten seconds
/// later here (repos.md section 5).
#[test]
fn a_restart_leaves_a_running_guards_unclaimed_hold_and_spaces_from_its_claim() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, clock) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let key = format!("{job}{MARK}1-1");
    store
        .keep_slot_hold(&SlotHold {
            key: key.clone(),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: Some(crate::ports::job_runner::remote::now_ms() + 50_000),
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    let shared = Shared::new(4);
    let slots = shared.slots(&host);
    slots.set_clock(clock.clone());
    slots.set_gauges(Some(crate::gauges::Gauges {
        cpu_pressure: Some(5),
        ..Default::default()
    }));
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let found = [key.clone()];
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&found))
        .unwrap();
    assert!(slots.is_unclaimed(&key));
    let need = Need::of(&config, "example/widgets", id);
    let held = crate::service::gate::HeldBack::Spacing { left_secs: 30 };
    assert_eq!(slots.take("next", Duration::ZERO, &need), Err(held.clone()));
    clock.advance(Duration::from_secs(10));
    assert_eq!(slots.claim(&key, Some(7)), Ok(true));
    assert_eq!(slots.take("next", Duration::ZERO, &need), Err(held));
    clock.advance(Duration::from_secs(29));
    assert!(slots.take("next", Duration::ZERO, &need).is_err());
    clock.advance(Duration::from_secs(1));
    assert_eq!(slots.take("next", Duration::ZERO, &need), Ok(2));
}

/// A restart finds a split check in its test half: it holds its test
/// slot again, with what it was promised, and no build slot, so no other
/// check takes its checkout. One whose build passed and waits for tests
/// holds neither, and asks for a test slot with its repo's needs.
#[test]
fn a_restart_keeps_a_surviving_test_half_in_its_test_slot() {
    let mut config = config(Path::new("/tmp/yard-none"));
    let (store, _clock) = store();
    let host = config.service.host.clone();
    let id = ticket(&store, "t", &[]).id;
    let repo = store.ticket(id).unwrap().repo;
    config.repos.get_mut(&repo).unwrap().test_mem_gb = 6;
    let run = store.start_run(id, &host).unwrap();
    let testing = store.new_job(run, id, JobKind::Check).unwrap().key;
    let shared = Shared::new(2);
    let slots = shared.slots(&host);
    slots.set_test_caps(1, None);
    slots.set_gauges(Some(crate::gauges::Gauges {
        memory: Some(crate::gauges::Memory {
            total_mb: 30_000,
            avail_mb: 12_000,
        }),
        min_avail_mem_pct: 10,
        ..Default::default()
    }));
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    jobs.know(&testing);
    jobs.test_half("job-1", 1);
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
        .unwrap();
    assert_eq!(slots.test_number(&testing), Some(1));
    assert_eq!(slots.number(&testing), None, "no build slot is held");
    // The test slot is taken: no other check is given its checkout.
    let other = Need::of(&config, &repo, id);
    let none = |_: &crate::service::gate::HeldBack| {};
    assert_eq!(
        slots.take_test("other", &other, Duration::ZERO, &none),
        Err(crate::service::gate::HeldBack::TestsFull { cap: 1 })
    );
    // Its promise counts against a build that would otherwise fit.
    let build = Need {
        mem_mb: 6_000,
        ..Need::default()
    };
    let held = slots.take("build", Duration::ZERO, &build);
    assert!(
        matches!(held, Err(crate::service::gate::HeldBack::Memory { .. })),
        "{held:?}"
    );

    // A check whose build passed and waits for a test slot asks with its
    // repo's needs, not with nothing.
    let waiting = store.new_job(run, id, JobKind::Check).unwrap().key;
    let shared = Shared::new(2);
    let slots = shared.slots(&host);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    jobs.know(&waiting);
    jobs.awaits_tests("job-1");
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
        .unwrap();
    assert_eq!(slots.number(&waiting), None);
    let (key, need) = slots.split_of(&crate::ports::job_runner::JobHandle("job-1".into()));
    assert_eq!((key, need.test_mem_mb), (waiting, 6_000));
}

/// The first claim of a guard a restart found running checks the CPU
/// guard as any first claim does: past the ceiling it is refused.
#[test]
fn a_recovered_guards_first_claim_is_refused_past_the_cpu_ceiling() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _clock) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let key = format!("{job}{MARK}1-1");
    store
        .keep_slot_hold(&SlotHold {
            key: key.clone(),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: Some(crate::ports::job_runner::remote::now_ms() + 50_000),
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    let shared = Shared::new(4);
    let slots = shared.slots(&host);
    slots.set_gauges(Some(crate::gauges::Gauges {
        cpu_pressure: Some(80),
        max_cpu_pressure: Some(40),
        ..Default::default()
    }));
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let found = [key.clone()];
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&found))
        .unwrap();
    let refused = slots.claim(&key, Some(7)).unwrap_err();
    assert!(refused.contains("CPU"), "{refused}");
    // The slot stays held for the guard, which claims once the host is
    // back within the ceiling.
    assert_eq!(slots.number(&key), Some(1));
    slots.set_gauges(Some(crate::gauges::Gauges {
        cpu_pressure: Some(20),
        max_cpu_pressure: Some(40),
        ..Default::default()
    }));
    assert_eq!(slots.claim(&key, Some(7)), Ok(true));
}

/// A hold taken before a restart and not yet claimed by its guard keeps
/// its deadline, so a guard that died is given up on as before; one past
/// its deadline, or past its end with its guard gone, is dropped, and one
/// past its end whose guard still runs is kept with its end.
#[test]
fn a_restart_restores_an_unclaimed_hold_with_its_deadline_and_keeps_a_running_guards() {
    let root = crate::testing::TempDir::new("slot", "restart-restores");
    let config = config(&root);
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let now = crate::ports::job_runner::remote::now_ms();
    let hold = |tag: &str, slot: u32| SlotHold {
        key: format!("{job}{MARK}{tag}"),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(now + 3_600_000),
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    let unclaimed = SlotHold {
        claim_by_ms: Some(now + 30_000),
        ..hold("unclaimed", 1)
    };
    let overdue = SlotHold {
        claim_by_ms: Some(now - 1),
        ..hold("overdue", 2)
    };
    // Past its end: its guard file names a command that runs (below).
    let running = SlotHold {
        until_ms: Some(1),
        guard_pid: Some(i64::from(std::process::id())),
        started_ms: None,
        ..hold("running", 3)
    };
    let gone = SlotHold {
        until_ms: Some(1),
        guard_pid: Some(i64::from(i32::MAX)),
        started_ms: None,
        ..hold("gone", 4)
    };
    // The command whose guard file says it runs: a leader in its group.
    let mut command = crate::testing::command("sleep");
    command.arg("300");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut command = command.spawn().unwrap();
    let command_pid = command.id();
    slots::mark_guard(
        &config.worktrees,
        &running.key,
        &[std::process::id(), command_pid],
    )
    .unwrap();
    // The command's group lives on after its leader is gone, and nothing
    // recorded its leader: it is not the command (D-848-4).
    let mut leader = crate::testing::command("sh");
    leader.args(["-c", "sleep 300 &"]);
    std::os::unix::process::CommandExt::process_group(&mut leader, 0);
    let mut leader = leader.spawn().unwrap();
    let leader_pid = libc::pid_t::try_from(leader.id()).unwrap();
    leader.wait().unwrap();
    let group = SlotHold {
        until_ms: Some(1),
        guard_pid: Some(i64::from(leader_pid)),
        started_ms: None,
        ..hold("group", 5)
    };
    for held in [&unclaimed, &overdue, &running, &gone, &group] {
        store.keep_slot_hold(held).unwrap();
    }
    let shared = Shared::new(8);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
        .unwrap();
    let slots = shared.slots(&host);
    assert_eq!(slots.number(&unclaimed.key), Some(1));
    assert!(slots.is_unclaimed(&unclaimed.key));
    assert_eq!(slots.number(&overdue.key), None);
    assert_eq!(slots.number(&running.key), Some(3));
    assert!(!slots.is_unclaimed(&running.key));
    assert_eq!(slots.number(&gone.key), None);
    assert_eq!(slots.number(&group.key), None);
    let left: Vec<String> = store
        .slot_holds(&host)
        .unwrap()
        .into_iter()
        .map(|held| held.key)
        .collect();
    assert_eq!(left, [unclaimed.key.clone(), running.key.clone()]);
    // The hold past its end with nothing running is recorded as expired,
    // naming the job, as the gate's sweep records one; the overdue
    // unclaimed one is only dropped.
    let expired: Vec<_> = store
        .events(id)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "slot.expired")
        .collect();
    assert_eq!(expired.len(), 2, "{expired:?}");
    assert_eq!(expired[0].payload["job"], job.as_str());
    assert_eq!(expired[0].payload["slot"], 4);
    assert_eq!(expired[1].payload["slot"], 5);
    // The group nothing recorded a leader for still has a member: its
    // host expired it at the restart, naming the survivor, and was not
    // left to drop it unseen (D-848-5).
    assert!(
        expired[1].payload["survivors"]
            .as_array()
            .is_some_and(|pids| !pids.is_empty()),
        "{:?}",
        expired[1].payload
    );
    // The running guard's hold is kept with its end, for the first tick
    // to expire: a restart never moves a deadline on (t-848).
    let kept = store.slot_holds(&host).unwrap().remove(1);
    assert_eq!(kept.until_ms, Some(1));
    // Once its command is gone, so is the hold.
    command.kill().unwrap();
    command.wait().unwrap();
    // SAFETY: kill takes plain integers; a negative pid names the group.
    while unsafe { libc::kill(-leader_pid, libc::SIGKILL) } == 0 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let again = Shared::new(8);
    crate::service::reserve_unfinished(&store, &config, &host, &again, &jobs, None, Some(&[]))
        .unwrap();
    assert_eq!(again.slots(&host).number(&running.key), None);
}

/// On a worker host the guard runs on the worker's machine, so yardd
/// cannot ask after it: the worker names the guards it finds running, and
/// a hold past its end is kept for one of them and dropped for none,
/// unless it recorded its command's group: that one is kept for the
/// gate's sweep to expire on the worker.
#[test]
fn a_restart_keeps_a_worker_hosts_hold_whose_guard_still_runs() {
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "\n[github]\n",
            "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"keys/far.token\"\n\n[github]\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let config = Config::parse(&text, &crate::testing::temp_path("slot-config")).unwrap();
    let host = "far-host".to_string();
    assert!(config.remote(&host));
    let (store, _) = store();
    let (id, job) = lane(&store, &host);
    let hold = |tag: &str, slot: u32, guard_pid: Option<i64>| SlotHold {
        key: format!("{job}{MARK}{tag}"),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(1),
        claim_by_ms: None,
        guard_pid,
        started_ms: None,
    };
    let running = hold("running", 1, Some(i64::from(std::process::id())));
    let gone = hold("gone", 2, None);
    // A command group is recorded but its guard is not named: what is
    // left of it, if anything, is the worker's to set aside, so the hold
    // stays, with its end, for the gate's sweep to expire on the worker
    // (D-848-5).
    let legacy = hold("legacy", 3, Some(4_000_000));
    for held in [&running, &gone, &legacy] {
        store.keep_slot_hold(held).unwrap();
    }
    let shared = Shared::new(8);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let reported = [running.key.clone()];
    crate::service::reserve_unfinished(
        &store,
        &config,
        &host,
        &shared,
        &jobs,
        Some(&[]),
        Some(&reported),
    )
    .unwrap();
    let slots = shared.slots(&host);
    assert_eq!(slots.number(&gone.key), None);
    assert_eq!(slots.number(&running.key), Some(1));
    assert_eq!(slots.number(&legacy.key), Some(3));
    let kept = store.slot_holds(&host).unwrap();
    let kept_legacy = kept.iter().find(|held| held.key == legacy.key).unwrap();
    assert_eq!(
        kept_legacy.until_ms,
        Some(1),
        "a restart moved a deadline on"
    );
    let expired = store
        .events(id)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "slot.expired" && event.payload["key"] == legacy.key)
        .count();
    assert_eq!(expired, 0, "expired without asking the worker");
}

/// A hold whose guard is found running is kept as claimed, with no
/// deadline to give it back at: a guard stuck before its claim for longer
/// than any deadline still has its slot. The same for a hold not yet past
/// its deadline, which a restart just before it would otherwise hand a
/// fresh one. A hold with no guard found is dropped past its deadline and
/// keeps its own before it.
#[test]
fn a_restart_keeps_an_unclaimed_hold_whose_guard_runs_as_claimed() {
    let config = config(Path::new("/tmp/yard-none"));
    let host = config.service.host.clone();
    let (store, _) = store();
    let (id, job) = lane(&store, &host);
    let now = crate::ports::job_runner::remote::now_ms();
    let hold = |tag: &str, slot: u32, claim_by_ms: i64| SlotHold {
        key: format!("{job}{MARK}{tag}"),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(i64::MAX),
        claim_by_ms: Some(claim_by_ms),
        guard_pid: None,
        started_ms: None,
    };
    let overdue = hold("overdue", 1, 1);
    let soon = hold("soon", 2, now + 5_000);
    let gone = hold("gone", 3, 1);
    let waiting = hold("waiting", 4, now + 30_000);
    for held in [&overdue, &soon, &gone, &waiting] {
        store.keep_slot_hold(held).unwrap();
    }
    let shared = Shared::new(8);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let found = [overdue.key.clone(), soon.key.clone()];
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&found))
        .unwrap();
    let slots = shared.slots(&host);
    assert_eq!(slots.number(&gone.key), None);
    for running in [&overdue, &soon] {
        assert_eq!(slots.number(&running.key), Some(running.slot));
        assert!(slots.is_unclaimed(&running.key), "{}", running.key);
    }
    assert!(slots.is_unclaimed(&waiting.key));
    let kept = store.slot_holds(&host).unwrap();
    let claim_by = |key: &str| {
        kept.iter()
            .find(|hold| hold.key == key)
            .map(|hold| hold.claim_by_ms)
    };
    // A guard found running has not claimed yet: its hold stays
    // unclaimed, the overdue one with a fresh deadline.
    assert!(claim_by(&overdue.key).flatten().is_some_and(|by| by > now));
    assert_eq!(claim_by(&soon.key), Some(Some(now + 5_000)));
    assert_eq!(claim_by(&gone.key), None);
    assert!(claim_by(&waiting.key).flatten().is_some());
    // The guard that gets to its claim later still finds its slot.
    assert_eq!(slots.claim(&overdue.key, Some(7)), Ok(true));
}

/// A worker that does not report its guards cannot say which run: no hold
/// of its host is dropped for want of one.
#[test]
fn a_restart_drops_no_hold_when_the_guards_cannot_be_told() {
    let config = config(Path::new("/tmp/yard-none"));
    let host = config.service.host.clone();
    let (store, _) = store();
    let (id, job) = lane(&store, &host);
    let hold = |tag: &str, slot: u32, until_ms: Option<i64>, claim_by_ms: Option<i64>| SlotHold {
        key: format!("{job}{MARK}{tag}"),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms,
        claim_by_ms,
        guard_pid: None,
        started_ms: None,
    };
    let ended = hold("ended", 1, Some(1), None);
    let unclaimed = hold("unclaimed", 2, Some(i64::MAX), Some(1));
    for held in [&ended, &unclaimed] {
        store.keep_slot_hold(held).unwrap();
    }
    let shared = Shared::new(8);
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, None).unwrap();
    let slots = shared.slots(&host);
    assert_eq!(slots.number(&ended.key), Some(1));
    assert_eq!(slots.number(&unclaimed.key), Some(2));
}

/// A worker host's ended hold is kept while its guards are unknown; the
/// worker's register then names none running:
/// the hold must go, as a reload on a host yardd runs drops it.
#[test]
fn a_hold_kept_before_the_worker_registered_is_dropped_when_it_registers_with_no_guards() {
    let config = config(Path::new("/tmp/yard-none"));
    let host = config.service.host.clone();
    let (store, _) = store();
    let (id, job) = lane(&store, &host);
    let ended = SlotHold {
        key: format!("{job}{MARK}ended"),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(1),
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    store.keep_slot_hold(&ended).unwrap();
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let first = Shared::new(8);
    crate::service::reserve_unfinished(&store, &config, &host, &first, &jobs, None, None).unwrap();
    assert_eq!(first.slots(&host).number(&ended.key), Some(1));
    let registered = Shared::new(8);
    crate::service::reserve_unfinished(
        &store,
        &config,
        &host,
        &registered,
        &jobs,
        Some(&[]),
        Some(&[]),
    )
    .unwrap();
    assert_eq!(registered.slots(&host).number(&ended.key), None);
    assert!(store.slot_holds(&host).unwrap().is_empty());
}

/// The same ended hold, kept while the guards are unknown, is kept again
/// when the worker's register names its guard running, with its end
/// unchanged: the next sweep expires it (t-848).
#[test]
fn a_hold_kept_before_the_worker_registered_stays_when_it_registers_with_its_guard() {
    let config = config(Path::new("/tmp/yard-none"));
    let host = config.service.host.clone();
    let (store, _) = store();
    let (id, job) = lane(&store, &host);
    let ended = SlotHold {
        key: format!("{job}{MARK}ended"),
        host: host.clone(),
        ticket: Some(id.0),
        repo: "example/widgets".to_string(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(1),
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    store.keep_slot_hold(&ended).unwrap();
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let first = Shared::new(8);
    crate::service::reserve_unfinished(&store, &config, &host, &first, &jobs, None, None).unwrap();
    assert_eq!(store.slot_holds(&host).unwrap()[0].until_ms, Some(1));
    let registered = Shared::new(8);
    let running = [ended.key.clone()];
    crate::service::reserve_unfinished(
        &store,
        &config,
        &host,
        &registered,
        &jobs,
        Some(&[]),
        Some(&running),
    )
    .unwrap();
    assert_eq!(registered.slots(&host).number(&ended.key), Some(1));
    let kept = store.slot_holds(&host).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].until_ms, Some(1), "a restart moved a deadline on");
}

/// t-1230: a split check asking for a test slot while the host's holds
/// are not restored is held with `restoring` and launches no tests; once
/// the restore is done it gets the slot.
#[test]
fn a_split_checks_tests_wait_for_the_restore_then_get_a_test_slot() {
    use crate::service::gate::HeldBack;
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let id = ticket(&store, "t", &[]).id;
    let repo = store.ticket(id).unwrap().repo;
    let shared = Shared::new(1);
    let slots = shared.slots(&host);
    slots.set_test_caps(1, None);
    slots.set_restoring(true);
    let need = Need::of(&config, &repo, id);
    let none = |_: &HeldBack| {};
    assert_eq!(
        slots.take_test("split", &need, Duration::ZERO, &none),
        Err(HeldBack::Test {
            why: Box::new(HeldBack::Restoring)
        })
    );
    assert_eq!(slots.test_number("split"), None, "no test slot is held");
    slots.set_restoring(false);
    assert_eq!(
        slots.take_test("split", &need, Duration::ZERO, &none),
        Ok(1)
    );
}

/// t-1230: a check the gate starts on a worker host before the worker's
/// holds are restored takes a slot a running `yard slot run` still holds,
/// so the host runs more builds than its cap once they are restored.
#[test]
fn a_check_started_before_the_hosts_holds_are_restored_does_not_pass_the_cap() {
    use crate::service::gate::{Gated, Starts};
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    kept(&store, &host, id, &format!("{job}{MARK}1-1"), 1);
    let shared = Shared::new(1);
    shared.lock().awaiting.insert(host.clone());
    store.claim(id, "run@h", Duration::from_secs(3600)).unwrap();
    let runner = crate::ports::job_runner::fake::FakeJobRunner::new();
    let slots = shared.slots(&host);
    let starts = Starts::default();
    let gate = Gated {
        jobs: &runner,
        slots: &slots,
        review_slots: None,
        starts: &starts,
        apply_caps: &|| Ok(()),
        clear: &|| {},
        need: &|_| Need::default(),
        store: &store,
        holder: "run@h",
        lease: Duration::from_secs(3600),
        queue: Duration::ZERO,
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
        ticket: id,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: std::path::PathBuf::from("w"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: crate::types::Tier::Normal,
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
    let started = crate::ports::job_runner::JobRunner::start(&gate, "check-1", &spec);
    restore(&config, &store, &shared, &host);
    assert!(
        slots.in_use() <= 1,
        "cap 1, {} holders after the restore; the check start was {started:?}",
        slots.in_use()
    );
}
