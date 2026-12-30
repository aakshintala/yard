//! Tests of expiry, guard liveness and survivors. Edit when those behaviors change.

use super::*;
use crate::StoreConfig;

/// A guard killed outright leaves its hold claimed, past its end, with no
/// process: the next waiter must get the slot with no yardd restart.
#[test]
fn a_claimed_hold_past_its_end_whose_guard_died_is_given_to_the_next_waiter_without_a_restart() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let ledger = Arc::new(Kept::default());
    shared.keep_holds(ledger.clone());
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    let (id, job) = lane(&store, &host);
    let first = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let key = first.value["key"].as_str().unwrap().to_string();
    // The guard claims with a pid that is not running, then is killed.
    claim(&config, &store, &shared, id, &key, Some(i32::MAX as u32)).unwrap();
    // Its end passes.
    ledger.0.lock().unwrap()[0].until_ms = Some(1);
    let next = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::from_millis(500),
        &mut never(),
    )
    .unwrap();
    assert_eq!(next.value["slot"], 1, "{:?}", next.value);
}

/// Take the one slot, claim it for `guard`, and let its end pass; the
/// ledger, the shared state, and the key.
fn expired_claim(
    guard: i64,
    remote: bool,
) -> (
    Arc<Kept>,
    Arc<Shared>,
    Config,
    Store,
    TicketId,
    String,
    String,
) {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Arc::new(Shared::new(1));
    let ledger = Arc::new(Kept::default());
    if remote {
        ledger.remote();
    }
    shared.keep_holds(ledger.clone());
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    let (id, job) = lane(&store, &host);
    let zero = Duration::ZERO;
    let first = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
    let key = first.value["key"].as_str().unwrap().to_string();
    claim(&config, &store, &shared, id, &key, Some(guard as u32)).unwrap();
    ledger.0.lock().unwrap()[0].until_ms = Some(1);
    (ledger, shared, config, store, id, job, key)
}

/// Assert the waiter gets the slot, as the hold past its deadline was
/// freed and recorded as expired (D-848-1).
fn assert_expired_and_freed(
    (ledger, shared, config, store, id, job, key): (
        Arc<Kept>,
        Arc<Shared>,
        Config,
        Store,
        TicketId,
        String,
        String,
    ),
) {
    let host = config.service.host.clone();
    let next = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::from_millis(500),
        &mut never(),
    )
    .unwrap();
    assert_eq!(next.value["slot"], 1, "{:?}", next.value);
    assert!(shared.slots(&host).number(&key).is_none());
    assert_eq!(*ledger.3.lock().unwrap(), vec![key.clone()]);
    assert!(ledger.0.lock().unwrap().iter().all(|hold| hold.key != key));
}

#[test]
fn a_claimed_hold_past_its_deadline_whose_guard_still_runs_is_freed() {
    // This test process is a running pid.
    let held = expired_claim(i64::from(std::process::id()), false);
    assert_expired_and_freed(held);
}

#[test]
fn a_claimed_hold_past_its_deadline_whose_command_group_survives_is_freed() {
    use std::os::unix::process::CommandExt;
    // A group leader that exits at once leaves a member running in its group.
    let mut leader = crate::testing::command("sh")
        .args(["-c", "sleep 30 &"])
        .process_group(0)
        .spawn()
        .unwrap();
    let group = i64::from(leader.id());
    leader.wait().unwrap();
    let held = expired_claim(group, false);
    assert_expired_and_freed(held);
    // SAFETY: ends the group this test started.
    unsafe { libc::kill(-(group as libc::pid_t), libc::SIGKILL) };
}

#[test]
fn a_claimed_hold_past_its_deadline_on_a_worker_host_is_freed() {
    // yardd cannot ask a worker after its guard; the deadline holds anyway.
    let held = expired_claim(i64::from(std::process::id()), true);
    assert_expired_and_freed(held);
}

/// A claimed hold within its deadline whose guard and command group are
/// gone, as after a restart, is freed at the next sweep, not recorded as
/// expired (t-848).
#[test]
fn a_claimed_hold_whose_command_is_gone_is_freed_at_the_next_sweep() {
    let (ledger, shared, config, _store, _id, _job, key) =
        expired_claim(i64::from(i32::MAX), false);
    ledger.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
    let host = config.service.host.clone();
    shared.slots(&host).sweep_holds();
    assert!(shared.slots(&host).number(&key).is_none());
    assert_eq!(shared.slots(&host).in_use(), 0);
    assert!(ledger.3.lock().unwrap().is_empty());
    assert!(ledger.0.lock().unwrap().is_empty());
}

/// A claimed hold on a worker host, within its deadline, is put to its
/// worker at each sweep, which names the guards running now; one on a host
/// yardd runs is judged here, and the worker is not asked (t-848).
#[test]
fn a_claimed_hold_on_a_worker_host_is_checked_with_its_worker_at_each_sweep() {
    let (ledger, shared, config, _store, _id, _job, key) = expired_claim(i64::from(i32::MAX), true);
    ledger.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
    let host = config.service.host.clone();
    shared.slots(&host).sweep_holds_now();
    shared.slots(&host).sweep_holds_now();
    assert_eq!(*ledger.6.lock().unwrap(), vec![key.clone(), key.clone()]);
    // Not freed here: the worker's answer frees it.
    assert_eq!(shared.slots(&host).number(&key), Some(1));

    let (here, shared, config, _store, _id, _job, _key) =
        expired_claim(i64::from(std::process::id()), false);
    here.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
    shared.slots(&config.service.host).sweep_holds_now();
    assert!(here.6.lock().unwrap().is_empty());
}

/// A hold whose command is gone while its guard copies files back is kept:
/// freeing it would let the next build prepare the directory the guard
/// reads (t-848).
#[test]
fn a_hold_whose_guard_is_copying_back_is_kept_until_it_is_done() {
    let (ledger, shared, config, _store, _id, _job, key) =
        expired_claim(i64::from(i32::MAX), false);
    ledger.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
    ledger.copying_back(true);
    let host = config.service.host.clone();
    shared.slots(&host).sweep_holds();
    assert_eq!(shared.slots(&host).number(&key), Some(1));
    assert_eq!(ledger.0.lock().unwrap().len(), 1);
    ledger.copying_back(false);
    shared.slots(&host).sweep_holds_now();
    assert!(shared.slots(&host).number(&key).is_none());
    assert!(ledger.0.lock().unwrap().is_empty());
}

/// An expiry that cannot be recorded leaves the hold held and its slot
/// taken, so the next sweep tries again rather than lose the event.
#[test]
fn a_hold_whose_expiry_cannot_be_recorded_stays_held_and_is_retried() {
    let (ledger, shared, config, _store, _id, _job, key) =
        expired_claim(i64::from(i32::MAX), false);
    ledger.refuse_expiry(true);
    let host = config.service.host.clone();
    shared.slots(&host).sweep_holds();
    assert_eq!(shared.slots(&host).number(&key), Some(1));
    assert_eq!(ledger.0.lock().unwrap().len(), 1);
    ledger.refuse_expiry(false);
    shared.slots(&host).sweep_holds_now();
    assert!(shared.slots(&host).number(&key).is_none());
    assert_eq!(*ledger.3.lock().unwrap(), vec![key]);
}

fn hold_of(config: &Config, tag: &str, guard: Option<i64>) -> SlotHold {
    SlotHold {
        key: format!("t-1-build-1{MARK}{tag}"),
        host: config.service.host.clone(),
        ticket: Some(1),
        repo: "example/widgets".to_string(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(i64::MAX),
        claim_by_ms: None,
        guard_pid: guard,
        started_ms: Some(1),
    }
}

/// A hold an earlier release extended past its command's start plus the
/// check timeout and the kill grace is past its deadline all the same
/// (t-848): the deadline is rebuilt from the recorded start.
#[test]
fn a_hold_extended_past_its_start_and_timeout_is_past_its_deadline() {
    let config = config(Path::new("/tmp/yard-none"));
    let hold = hold_of(&config, "x", None);
    let limit =
        i64::try_from((config.check_timeout() + crate::service::gate::HOLD_GRACE).as_millis())
            .unwrap();
    assert!(!deadline_passed(&config, &hold, 5, 1 + limit));
    assert!(deadline_passed(&config, &hold, 5, 1 + limit + 1));
    // One whose command has not started has only its `until_ms`.
    let unstarted = SlotHold {
        started_ms: None,
        ..hold.clone()
    };
    assert!(!deadline_passed(&config, &unstarted, 5, i64::MAX));
    let ended = SlotHold {
        until_ms: Some(4),
        ..hold
    };
    assert!(deadline_passed(&config, &ended, 5, 1));
}

/// Before its command starts, its live guard keeps a hold; with the guard
/// gone too it is not running (t-848).
#[test]
fn a_hold_is_running_while_its_guard_file_names_a_live_guard() {
    let root = crate::testing::TempDir::new("slot", "build-runs");
    let config = config(&root);
    // The command's group is the pid the claim recorded, and is gone.
    let hold = hold_of(&config, "x", Some(i64::from(i32::MAX)));
    assert!(!build_runs(&config, &hold));
    slots::mark_guard(&root, &hold.key, &[std::process::id()]).unwrap();
    assert!(build_runs(&config, &hold));
    slots::unmark_guard(&root, &hold.key);
    assert!(!build_runs(&config, &hold));
}

/// A guard hung after its command and copy-back are over (its guard file
/// is removed), even one whose command line names the hold, is not
/// evidence the build runs: the hold is released at the next tick rather
/// than at its deadline (t-848).
#[test]
fn a_hung_guard_whose_command_and_copy_back_are_over_does_not_keep_the_hold() {
    let root = crate::testing::TempDir::new("slot", "hung-guard");
    let config = config(&root);
    let hold = hold_of(&config, "x", Some(i64::from(i32::MAX)));
    let mut hung = crate::testing::command("sh")
        .args(["-c", "sleep 30", "yard", "slot-guard", &hold.key])
        .spawn()
        .unwrap();
    assert!(!build_runs(&config, &hold));
    assert!(!guard_runs(&config, &hold.host, &hold));
    let _ = hung.kill();
    let _ = hung.wait();
}

/// The command is the hold's liveness, never its guard (D-848-4): a
/// guard hung after its command exited, its file still there, does not
/// keep the hold, so the next tick frees it; one copying the build back
/// does, and a command whose group is alive does, whatever its guard.
#[test]
fn a_hung_guard_with_a_marked_file_and_an_exited_command_does_not_keep_the_hold() {
    use std::os::unix::process::CommandExt;
    let root = crate::testing::TempDir::new("slot", "hung-marked");
    let config = config(&root);
    let me = std::process::id();
    let mut command = crate::testing::command("sh")
        .args(["-c", "exec cat > /dev/null"])
        .stdin(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = command.id();
    let hold = hold_of(&config, "x", Some(i64::from(group)));
    // The guard (this process) lives; the command runs.
    slots::mark_guard(&root, &hold.key, &[me, group]).unwrap();
    assert!(build_runs(&config, &hold));
    assert!(guard_runs(&config, &hold.host, &hold));
    // The guard is dead and the command runs on.
    slots::mark_guard(&root, &hold.key, &[999_999_999, group]).unwrap();
    assert!(build_runs(&config, &hold));
    // The command exits; its hung guard is alive, marked, not copying.
    slots::mark_guard(&root, &hold.key, &[me, group]).unwrap();
    drop(command.stdin.take());
    command.wait().unwrap();
    assert!(!build_runs(&config, &hold));
    assert!(!guard_runs(&config, &hold.host, &hold));
    // Copying back, it keeps the hold.
    slots::mark_guard_copying(&root, &hold.key, &[me, group]).unwrap();
    assert!(build_runs(&config, &hold));
}

/// A hold whose command started but whose guard file is gone (a file
/// removed, or a hold of an earlier release) is not kept by whatever
/// process now has the pid the claim recorded: a recycled pid is no
/// evidence the command runs, so the next tick frees it (D-848-4). One
/// whose command has not started is in its claim window, which the
/// recorded pid covers.
#[test]
fn a_started_hold_without_a_guard_file_is_not_kept_by_a_recycled_pid() {
    let root = crate::testing::TempDir::new("slot", "recycled");
    let config = config(&root);
    // This process stands for the unrelated holder of the recycled pid.
    let started = hold_of(&config, "x", Some(i64::from(std::process::id())));
    assert!(started.started_ms.is_some());
    assert!(!build_runs(&config, &started));
    assert!(!guard_runs(&config, &started.host, &started));
    let claiming = SlotHold {
        started_ms: None,
        ..started
    };
    // The guard writes its file before it claims: a pid alone is no
    // evidence either (D-848-5).
    assert!(!build_runs(&config, &claiming));
}

/// At its deadline a survivor that cannot be killed (here a zombie, whose
/// parent has not waited for it) leaves the slot's directory set aside
/// with its pid named, the next build gets a fresh one, and the old one
/// goes once the survivor is reaped (D-848-1).
#[test]
fn a_survivor_at_the_deadline_has_the_directory_set_aside_and_then_removed() {
    use std::os::unix::process::CommandExt;
    let root = crate::testing::TempDir::new("slot", "expire-survivor");
    let config = config(&root);
    let mut paths = slots::SlotPaths::new(&root, Path::new("example/widgets"), 1);
    paths.make(None).unwrap();
    std::fs::write(paths.slot_dir.join("old"), "built").unwrap();
    let mut leader = crate::testing::command("true")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = leader.id();
    slots::mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
    // Exited, not yet waited for: still in its group, and SIGKILL-proof.
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let state = crate::testing::command("ps")
            .args(["-o", "stat=", "-p", &group.to_string()])
            .output()
            .unwrap();
        if String::from_utf8_lossy(&state.stdout)
            .trim()
            .starts_with('Z')
        {
            break;
        }
        assert!(std::time::Instant::now() < limit, "the leader never exited");
        std::thread::sleep(Duration::from_millis(10));
    }
    let hold = hold_of(&config, "x", Some(i64::from(group)));

    let left = expire_here(&config, &hold);
    let aside = paths
        .cache
        .join(format!("slot-1.expired-t-1-build-1-{group}"));
    assert_eq!(left.as_ref().unwrap().set_aside, Some(aside.clone()));
    assert!(
        left.as_ref().unwrap().survivors.contains(&i64::from(group)),
        "{left:?}"
    );
    assert!(aside.join("old").exists());
    // The next build starts cold in a fresh directory.
    paths.make(None).unwrap();
    assert!(!paths.slot_dir.join("old").exists());
    assert!(slots::sweep_set_aside(&root).is_empty());

    leader.wait().unwrap();
    assert_eq!(slots::sweep_set_aside(&root), vec![aside.clone()]);
    assert!(!aside.exists());
    assert!(paths.slot_dir.is_dir());
}

/// Wait until the process `pid` has exited and is not yet waited for.
fn wait_for_zombie(pid: u32) {
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let state = crate::testing::command("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        if String::from_utf8_lossy(&state.stdout)
            .trim()
            .starts_with('Z')
        {
            return;
        }
        assert!(std::time::Instant::now() < limit, "{pid} never exited");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The whole path, through the gate's sweep and the ledger yardd runs
/// on: a held slot past its deadline with a surviving process is freed,
/// `slot.expired` names the host, slot, job, survivors and set-aside
/// path, the coordinator gets an alert, the next build starts in a fresh
/// directory, and the old one goes when the survivor exits (D-848-1).
#[test]
fn a_held_slot_past_its_deadline_with_a_survivor_is_expired_end_to_end() {
    use std::os::unix::process::CommandExt;
    let root = crate::testing::TempDir::new("slot", "expire-e2e");
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), &root).unwrap();
    config.worktrees = root.join("worktrees");
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let shared = crate::service::started(&config, &store, Vec::new()).unwrap();
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    let (id, job) = lane(&store, &host);
    let zero = Duration::ZERO;
    let first = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
    let key = first.value["key"].as_str().unwrap().to_string();
    let (repo, slot) = (
        first.value["repo"].as_str().unwrap().to_string(),
        first.value["slot"].as_u64().unwrap() as u32,
    );
    // The command: its group's leader has exited but is not waited for,
    // so it stays a survivor SIGKILL cannot remove.
    let mut leader = crate::testing::command("true")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = leader.id();
    claim(&config, &store, &shared, id, &key, Some(group)).unwrap();
    let mut paths = slots::SlotPaths::new(&config.worktrees, Path::new(&repo), slot);
    paths.make(None).unwrap();
    std::fs::write(paths.slot_dir.join("old"), "built").unwrap();
    slots::mark_group(&paths.slot_dir, group, &job).unwrap();
    wait_for_zombie(group);
    store.extend_slot_hold(&key, 1).unwrap();

    shared.slots(&host).sweep_holds_now();

    assert_eq!(shared.slots(&host).number(&key), None);
    assert!(store.slot_holds(&host).unwrap().is_empty());
    let aside = paths
        .cache
        .join(format!("slot-{slot}.expired-{job}-{group}"));
    let events: Vec<_> = store
        .events(id)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "slot.expired")
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    let payload = &events[0].payload;
    assert_eq!(payload["host"], host.as_str());
    assert_eq!(payload["slot"], slot);
    assert_eq!(payload["job"], job.as_str());
    assert_eq!(payload["survivors"], json!([group]));
    assert_eq!(payload["set_aside"], aside.display().to_string());
    let alert = store
        .posts_since(crate::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .rfind(|post| post.kind == crate::store::PostKind::Alert)
        .expect("an alert to the coordinator");
    let whole = format!(
        "{}\n{}",
        alert.body,
        alert.detail.clone().unwrap_or_default()
    );
    assert!(whole.contains(&host), "{whole}");
    assert!(whole.contains(&group.to_string()), "{whole}");
    // The next build gets the slot, in a fresh directory.
    let (next_id, next_job) = lane(&store, &host);
    let next = take(
        &config,
        &store,
        &shared,
        next_id,
        &next_job,
        zero,
        &mut never(),
    )
    .unwrap();
    assert_eq!(next.value["slot"], slot);
    paths.make(None).unwrap();
    assert!(!paths.slot_dir.join("old").exists());
    assert!(aside.join("old").exists());
    // The survivor exits: the set-aside directory goes.
    leader.wait().unwrap();
    assert_eq!(
        slots::sweep_set_aside(&config.worktrees),
        vec![aside.clone()]
    );
    assert!(!aside.exists());
}

/// At its deadline a hold on a host yardd runs has its command's
/// process group killed; with none left, no directory is set aside
/// (t-848).
#[test]
fn expiring_a_hold_here_kills_its_command_group() {
    use std::os::unix::process::CommandExt;
    let root = crate::testing::TempDir::new("slot", "expire-kill");
    let config = config(&root);
    let child = crate::testing::command("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = i64::from(child.id());
    let child_group = child.id();
    let started = crate::ports::job_runner::remote::now_ms();
    // Reap it as its guard would, so the killed sleeper leaves no zombie.
    let reaped = std::thread::spawn(move || {
        let mut child = child;
        child.wait()
    });
    let hold = SlotHold {
        key: format!("t-1-build-1{MARK}x"),
        host: config.service.host.clone(),
        ticket: Some(1),
        repo: "example/widgets".to_string(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: Some(1),
        claim_by_ms: None,
        guard_pid: Some(group),
        started_ms: Some(started),
    };
    // The guard recorded the leader's identity when the command started;
    // without it nothing is signalled (D-848-4).
    let paths = slots::SlotPaths::new(&config.worktrees, Path::new(&hold.repo), hold.slot);
    std::fs::create_dir_all(&paths.cache).unwrap();
    slots::mark_group(&paths.slot_dir, child_group, hold.job()).unwrap();
    let expired = expire_here(&config, &hold);
    let status = reaped.join().unwrap().unwrap();
    assert!(!status.success(), "the sleeper ran to its end");
    assert!(
        expired.as_ref().unwrap().survivors.is_empty(),
        "{expired:?}"
    );
    assert_eq!(expired.as_ref().unwrap().set_aside, None);
}
