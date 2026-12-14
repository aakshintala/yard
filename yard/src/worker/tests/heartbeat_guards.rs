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
