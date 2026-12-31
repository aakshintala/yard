//! t-772: the guards a worker's heartbeat names, which yardd frees a dead
//! build hold by (repos.md, The command), read as `register`'s are: from the
//! runner, afresh at each heartbeat.

use super::*;

/// A worker over a runner whose worktrees root is not its own, as one the
/// worker cannot read is to it, heartbeating every 50 ms, and its fake yardd
/// past the register. `prepare` runs before the worker connects, with the
/// runner's worktrees root.
fn beating(dir: &Path, prepare: impl FnOnce(&Path)) -> (Arc<Worker>, PathBuf, FakeYardd) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut theirs = worker_config(dir, &addr, RIGHT);
    theirs.worktrees = dir.join("runner/worktrees");
    prepare(&theirs.worktrees);
    runner_for(&theirs);
    let mut worker = Worker::new(worker_config(dir, &addr, RIGHT)).unwrap();
    assert_ne!(worker.config.worktrees, theirs.worktrees);
    worker.heartbeat = Duration::from_millis(50);
    let worker = Arc::new(worker);
    serve_in_thread(worker.clone());
    let (yardd, _) = accept_with(&listener, 7200, Vec::new());
    (worker, theirs.worktrees, yardd)
}

/// A heartbeat names the guards the runner finds running when it goes, not
/// the ones the register named: a guard that starts after the register is
/// named, one the runner finds dead is not, and a guard file under the
/// worker's own root, which the runner does not read, is not.
#[test]
fn a_heartbeat_names_the_guards_the_runner_finds_running_now() {
    let dir = temp_dir("heartbeat-guards");
    let mark = crate::ports::job_runner::slots::mark_guard;
    let (worker, theirs, mut yardd) = beating(&dir, |worktrees| {
        mark(worktrees, "job.slot.1-1", &[std::process::id()]).unwrap();
    });
    // A pid past any real one stands for a guard that was killed.
    mark(&theirs, "job.slot.1-2", &[999_999_999]).unwrap();
    mark(
        &worker.config.worktrees,
        "job.slot.1-9",
        &[std::process::id()],
    )
    .unwrap();
    // Started after the register.
    mark(&theirs, "job.slot.1-3", &[std::process::id()]).unwrap();
    let guards = yardd.until("a heartbeat naming the new guard", |line| match line {
        Message::Heartbeat {
            guards: Some(guards),
            ..
        } if guards.contains(&"job.slot.1-3".to_string()) => Some(guards),
        _ => None,
    });
    assert!(guards.contains(&"job.slot.1-1".to_string()), "{guards:?}");
    assert!(!guards.contains(&"job.slot.1-2".to_string()), "{guards:?}");
    assert!(!guards.contains(&"job.slot.1-9".to_string()), "{guards:?}");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A guard that lives on after its command's group is empty is not named
/// (D-848-4): yardd frees its hold at the next tick. One copying the build
/// back is, and a command that runs is, whatever its guard.
#[test]
fn a_heartbeat_does_not_name_a_live_guard_whose_command_is_over() {
    use crate::ports::job_runner::slots::{mark_guard, mark_guard_copying};
    use std::os::unix::process::CommandExt;
    let dir = temp_dir("heartbeat-guards-command");
    let me = std::process::id();
    // A group id past any real one is a command that has exited.
    let gone = i32::MAX as u32;
    let mut command = crate::testing::command("sh")
        .args(["-c", "exec cat > /dev/null"])
        .stdin(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = command.id();
    let (_worker, theirs, mut yardd) = beating(&dir, |_| {});
    mark_guard(&theirs, "job.slot.1-1", &[me, gone]).unwrap();
    mark_guard_copying(&theirs, "job.slot.1-2", &[me, gone]).unwrap();
    mark_guard(&theirs, "job.slot.1-3", &[999_999_999, group]).unwrap();
    let guards = yardd.until(
        "a heartbeat naming the command's guard",
        |line| match line {
            Message::Heartbeat {
                guards: Some(guards),
                ..
            } if guards.contains(&"job.slot.1-3".to_string()) => Some(guards),
            _ => None,
        },
    );
    assert!(!guards.contains(&"job.slot.1-1".to_string()), "{guards:?}");
    assert!(guards.contains(&"job.slot.1-2".to_string()), "{guards:?}");
    drop(command.stdin.take());
    command.wait().unwrap();
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that cannot say which guards run is not one with none: its
/// heartbeats name no guards (`None`, not an empty list), so yardd drops no
/// hold on them.
#[test]
fn a_heartbeat_names_no_guards_when_the_runner_cannot_say() {
    let dir = temp_dir("heartbeat-guards-unknown");
    let (_worker, _theirs, mut yardd) = beating(&dir, |worktrees| {
        // `.guards` is a file: listing it fails.
        fs::create_dir_all(worktrees).unwrap();
        fs::write(worktrees.join(".guards"), "").unwrap();
    });
    // The first heartbeat goes as the connection opens, and a later one too.
    for seq in [1, 3] {
        let guards = yardd.until("a heartbeat", |line| match line {
            Message::Heartbeat {
                seq: got, guards, ..
            } if got >= seq => Some(guards),
            _ => None,
        });
        assert_eq!(guards, None);
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// yardd's `expire` call (t-848, D-848-1) kills the command's group on the
/// runner's host and, with a survivor it cannot remove, sets the slot's
/// directory aside and names the survivor in the reply. A worker host's hold
/// is expired by this call, not by dropping the row.
#[test]
fn an_expire_call_sets_aside_a_survivors_directory_on_the_runner() {
    use crate::ports::job_runner::slots::{self as slots, Expired, SlotPaths};
    use std::os::unix::process::CommandExt;
    let dir = temp_dir("expire-call");
    let (_worker, theirs, mut yardd) = beating(&dir, |_| {});
    let mut paths = SlotPaths::new(&theirs, Path::new("example/widgets"), 1);
    paths.make(None).unwrap();
    fs::write(paths.slot_dir.join("old"), "built").unwrap();
    // A zombie in its own group: it stays in the group, and no signal
    // removes it, until the test reaps it.
    let mut survivor = crate::testing::command("true")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = survivor.id();
    slots::mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
    let reply = yardd.call(
        Message::Cache {
            id: 1,
            call: protocol::CacheCall::Expire {
                repo: "example/widgets".to_string(),
                slot: 1,
                group: Some(group),
                job: "t-1-build-1".to_string(),
                started_ms: None,
            },
        },
        1,
    );
    let Message::Reply { ok, .. } = reply else {
        panic!("{reply:?}");
    };
    let left: Expired = serde_json::from_value(ok).unwrap();
    let aside = paths
        .cache
        .join(format!("slot-1.expired-t-1-build-1-{group}"));
    assert_eq!(left.set_aside, Some(aside.clone()));
    assert!(left.survivors.contains(&i64::from(group)), "{left:?}");
    assert!(aside.join("old").exists());
    assert!(!paths.slot_dir.exists());
    survivor.wait().unwrap();
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// yardd's hourly `sweep` call (t-3246) removes, on the runner's host, a slot
/// directory over its cap, and not one its list of holds names.
#[test]
fn a_sweep_call_removes_an_over_cap_directory_on_the_runner() {
    let dir = temp_dir("sweep-call");
    let (_worker, theirs, mut yardd) = beating(&dir, |_| {});
    let cache = theirs.join(".cache/example/widgets");
    for slot in ["slot-1", "slot-2"] {
        fs::create_dir_all(cache.join(slot)).unwrap();
        fs::write(cache.join(slot).join("artifact"), "built").unwrap();
    }
    let reply = yardd.call(
        Message::Cache {
            id: 1,
            call: protocol::CacheCall::Sweep {
                caps: [("example/widgets".to_string(), 0)].into(),
                held: vec![("example/widgets".to_string(), 2)],
            },
        },
        1,
    );
    assert!(matches!(reply, Message::Reply { .. }), "{reply:?}");
    assert!(!cache.join("slot-1").exists());
    assert!(cache.join("slot-2").exists());
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// yardd's `settle` call before it stops a rented machine reaches the runner,
/// which stops the sccache server through the wrapper it has on record, then
/// flushes the disk.
#[test]
fn a_settle_call_stops_the_build_daemon_and_flushes_the_disk() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("settle-call");
    let (worker, _theirs, mut yardd) = beating(&dir, |_| {});
    let (wrapper, asked) = (dir.join("sccache"), dir.join("asked"));
    let script = format!("#!/bin/sh\necho \"$1\" >> {}\n", asked.display());
    fs::write(&wrapper, script).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let state = &worker.config.state;
    fs::create_dir_all(state).unwrap();
    let kept = format!("{}\n", wrapper.display());
    fs::write(state.join("sccache-wrappers"), kept).unwrap();
    let call = protocol::CacheCall::Settle;
    let reply = yardd.call(Message::Cache { id: 1, call }, 1);
    assert!(matches!(reply, Message::Reply { .. }), "{reply:?}");
    assert_eq!(fs::read_to_string(&asked).unwrap(), "--stop-server\n");
    assert!(state.join("flushed").exists(), "the disk was not flushed");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}
