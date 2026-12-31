//! Build slots: the starts of base runs and reruns a stop waits for, and the
//! slot checkouts checks run in.

use super::*;

/// Block until a stop is waiting on `start`: it counts itself in under the
/// start's lock before it waits, so this holds no matter how late its thread
/// ran. The bound only fails a test whose stop never waits.
fn wait_until_waited(start: &super::super::Setup) {
    let state = start.state.lock().unwrap();
    let (_state, timeout) = start
        .done
        .wait_timeout_while(state, Duration::from_secs(60), |state| state.waiting == 0)
        .unwrap();
    assert!(!timeout.timed_out(), "no stop waited on the start");
}

/// The stop of a check is made on a runner of its own, not the one whose wait
/// began the base run's start: it must still wait for that start, which may
/// be changing the slot's checkout, before the slot is freed.
#[test]
fn a_stop_on_another_runner_waits_for_the_base_start_the_first_began() {
    let setup = Setup::new("check-base-stop-other-runner");
    let started = LiveJobRunner::new(setup.config());
    let stopper = LiveJobRunner::new(setup.config());
    let base = base_key("t-3-check-1-1");
    // A start in progress, as the first runner's wait registered it.
    let running = Arc::new(super::super::Setup::default());
    super::super::SETUPS
        .lock()
        .unwrap()
        .insert(started.dir(&base), running.clone());
    let (returned, stopped) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        stopper.await_base_start(&base);
        returned.send(()).unwrap();
    });
    // The waiter says it has reached the wait; until then nothing is known.
    wait_until_waited(&running);
    // The start is still going: the stop has not returned.
    assert!(
        stopped.try_recv().is_err(),
        "the stop returned while the base start ran"
    );
    running.finish(Ok(()));
    stopped.recv().unwrap();
    waiter.join().unwrap();
}

/// The stop of a check waits for the start of its rerun that is readying the
/// slot's checkout, as it does for the base run's: the slot is freed only
/// once that start has ended.
#[test]
fn a_stop_waits_for_a_rerun_start_that_is_readying_the_slots_checkout() {
    let setup = Setup::new("check-rerun-stop-waits");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    runner.start(key, &spec).unwrap();
    let rerun_dir = runner.dir(&rerun_key(key));
    // A rerun start in progress, as `start_rerun` registers it.
    let running = Arc::new(super::super::Setup::default());
    super::super::SETUPS
        .lock()
        .unwrap()
        .insert(rerun_dir, running.clone());
    let (returned, stopped) = mpsc::channel();
    let stopper = std::thread::spawn(move || {
        runner.stop(key).unwrap();
        returned.send(()).unwrap();
    });
    wait_until_waited(&running);
    assert!(
        stopped.try_recv().is_err(),
        "the stop returned while the rerun start ran"
    );
    running.finish(Ok(()));
    stopped.recv().unwrap();
    stopper.join().unwrap();
}

/// Two starts of one rerun overlap (the worker's watcher and a result request
/// both wait on the check). The first to end must not finish the entry: the
/// stop waits until the other, which may still be resetting the checkout, has
/// ended too.
#[test]
fn a_stop_waits_for_every_overlapping_rerun_start_not_the_last_registered() {
    let setup = Setup::new("check-rerun-overlap");
    let stopper = LiveJobRunner::new(setup.config());
    let rerun = rerun_key("t-3-check-1-1");
    let dir = stopper.dir(&rerun);
    let first = super::super::RerunStart::register(dir.clone());
    let second = super::super::RerunStart::register(dir.clone());
    let entry = super::super::SETUPS
        .lock()
        .unwrap()
        .get(&dir)
        .cloned()
        .unwrap();
    let (returned, stopped) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        stopper.await_base_start(&rerun);
        returned.send(()).unwrap();
    });
    wait_until_waited(&entry);
    // The later start ends first, as when it sees the tombstone.
    drop(second);
    assert!(
        !entry.state.lock().unwrap().finished,
        "the entry finished while the first start was still running"
    );
    assert!(stopped.try_recv().is_err());
    drop(first);
    stopped.recv().unwrap();
    waiter.join().unwrap();
    assert!(!super::super::SETUPS.lock().unwrap().contains_key(&dir));
}

/// A rerun that blocks on the clone's lock while it readies the slot's
/// checkout is registered as a start for that long, so the stop of its check
/// can wait for it; it is dropped from the registry once the start ends.
#[test]
fn a_rerun_is_registered_as_a_start_while_it_readies_the_slots_checkout() {
    let setup = Setup::new("check-rerun-registered");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "mkdir -p \"$CARGO_TARGET_DIR\"\n\
         if [ ! -e \"$CARGO_TARGET_DIR/ran\" ]; then\n\
         touch \"$CARGO_TARGET_DIR/ran\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n\
         fi\n\
         echo 'test widgets::a ... ok'\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head)),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let rerun_dir = runner.dir(&rerun_key(key));
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    // Held, so the rerun cannot get past readying the checkout.
    let lock_path = setup.root.join("clones/.yard-locks/example/widgets");
    fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.lock().unwrap();
    let waiter = thread::spawn(move || runner.wait(&job));
    let deadline = Instant::now() + wait::bound();
    while !super::super::SETUPS
        .lock()
        .unwrap()
        .contains_key(&rerun_dir)
    {
        assert!(
            Instant::now() < deadline,
            "the rerun start was never registered"
        );
        thread::sleep(Duration::from_millis(10));
    }
    drop(held);
    assert_eq!(waiter.join().unwrap().unwrap(), JobState::Succeeded);
    assert!(
        !super::super::SETUPS
            .lock()
            .unwrap()
            .contains_key(&rerun_dir)
    );
}

/// A base run whose checkout exists but whose supervisor has not locked
/// yet: the stop of its check takes the run, and the supervisor that
/// arrives late is refused and runs nothing.
#[test]
fn a_late_supervisor_for_a_base_run_stopped_after_its_checkout_is_made_runs_nothing() {
    let setup = Setup::new("check-base-stop-late");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane.clone(),
        ..setup.spec(JobKind::Check)
    };
    runner.start(key, &spec).unwrap();
    let base = base_key(key);
    let dir = setup.root.join("state").join(&base);
    let checkout = dir.join("checkout");
    runner.write_base_inputs(&base).unwrap();
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, "refs/remotes/origin/main")
        .unwrap();

    runner.stop(key).unwrap();
    let shell = ["-c".to_string(), "true".to_string()];
    let late = runner
        .base_command(&base, &dir, &checkout, &shell, &runner.check_order())
        .unwrap();
    runner.spawn_supervisor(&dir, late).unwrap();

    assert_eq!(fs::read_to_string(dir.join("lock")).unwrap(), STOPPED);
    assert!(!dir.join("stdout").exists());
    assert!(!checkout.exists());
}

/// A failed start can leave a job dir with no lock. When the ticket's tier has
/// changed by the retry, the cross-family check runs at the tier the job now
/// launches at, not skipped for the dir that already exists.
#[test]
fn a_left_behind_job_dir_is_checked_at_the_tier_it_launches_at() {
    let setup = Setup::new("left-behind");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Review, Tier::Deep), builder);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-review-1-1";
    // The inputs of the first start, which failed before it took the lock.
    runner
        .write_inputs(key, &setup.spec(JobKind::Review))
        .unwrap();
    assert!(runner.find(key).unwrap().is_none());

    let deep = JobSpec {
        models: None,
        head: None,
        token: None,
        tier: Tier::Deep,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        ..setup.spec(JobKind::Review)
    };
    let error = runner.start(key, &deep).unwrap_err();
    assert!(error.to_string().contains("wrote the change"), "{error}");
}

/// A start that failed before its supervisor locked leaves a job dir. The
/// retry may carry other check settings: the recorded order runs, so the
/// settings the worker reads back from it match what ran.
#[test]
fn a_retried_check_start_runs_the_order_a_failed_start_left() {
    let setup = Setup::new("stale-order");
    let key = "t-3-check-1-1";
    let spec = setup.spec(JobKind::Check);
    let mut old = setup.config();
    old.check = "exit 1".to_string();
    LiveJobRunner::new(old).write_inputs(key, &spec).unwrap();
    assert!(setup.runner().find(key).unwrap().is_none());

    let mut new = setup.config();
    new.check = "exit 0".to_string();
    let runner = LiveJobRunner::new(new);
    let order = runner.prepare(&spec).unwrap();
    let job = runner.launch(key, &order).unwrap();

    let text = fs::read_to_string(setup.root.join("state").join(key).join(ORDER)).unwrap();
    let kept: Order = serde_json::from_str(&text).unwrap();
    assert_eq!(kept.check.unwrap().check, "exit 1");
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
}

/// Two runners adding a failed check's base checkout both see it missing;
/// the second to take the clone's lock keeps the first's.
#[test]
fn adding_a_base_worktree_that_is_already_there_keeps_it() {
    let setup = Setup::new("base-twice");
    let lane = setup.repo();
    let runner = setup.runner();
    let checkout = setup.root.join("state/t-3-check-1-1-base/checkout");
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, "refs/remotes/origin/main")
        .unwrap();
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, "refs/remotes/origin/main")
        .unwrap();
    assert!(checkout.exists());
}

/// A check that left an untracked directory with a repository of its own in
/// the slot's checkout does not show it to the next check.
#[test]
fn a_slot_checkout_is_cleaned_of_an_untracked_nested_repository() {
    let setup = Setup::new("slot-nested-repo");
    let lane = setup.repo();
    let runner = setup.runner();
    let checkout = setup.root.join("state/t-3-check-1-1-base/checkout");
    let rev = "refs/remotes/origin/main";
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, rev)
        .unwrap();
    let nested = checkout.join("vendor/inner");
    fs::create_dir_all(&nested).unwrap();
    run_git(&nested, &["init", "--quiet"]);
    fs::write(nested.join("left"), "x").unwrap();
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, rev)
        .unwrap();
    assert!(!checkout.join("vendor").exists());
}

/// A check given a slot runs in that slot's own checkout at the commit it
/// checks, with `{slot_dir}` filled; a later check in the same slot runs in
/// the same path. What a check left in the checkout, a new file and a
/// changed tracked one, is gone for the next, and the slot's build
/// directory, outside the checkout, is kept.
#[test]
fn a_check_runs_in_its_slots_checkout_which_is_cleaned_and_keeps_its_build_directory() {
    let setup = Setup::new("slot-checkout");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "pwd\n\
         git rev-parse HEAD\n\
         echo \"target $CARGO_TARGET_DIR\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         if ! git diff --quiet; then echo 'saw a change'; fi\n\
         if [ -e \"$CARGO_TARGET_DIR/built\" ]; then echo 'build kept'; fi\n\
         mkdir -p \"$CARGO_TARGET_DIR\" && touch \"$CARGO_TARGET_DIR/built\"\n\
         echo left > left.txt\n\
         echo changed >> lib.rs\n",
    );
    let runner = LiveJobRunner::new(config);
    let check = |key: &str, slot: u32| {
        let spec = JobSpec {
            models: None,
            head: Some(CommitSha(head.clone())),
            worktree: lane.clone(),
            slot: Some(slot),
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
        without_unread_note(&log).to_string()
    };
    let worktrees = setup.root.join("worktrees");
    let first = check("t-3-check-1-1", 1);
    let second = check("t-3-check-2-1", 2);
    let again = check("t-3-check-3-1", 1);
    let slot = |n: u32| worktrees.join(format!(".slots/example/widgets/{n}"));
    let target = |n: u32| worktrees.join(format!(".cache/example/widgets/slot-{n}/target"));
    let first: Vec<&str> = first.lines().collect();
    assert_eq!(Path::new(first[0]), fs::canonicalize(slot(1)).unwrap());
    assert_eq!(first[1], head);
    assert_eq!(first[2], format!("target {}", target(1).display()));
    assert_eq!(first.len(), 3, "{first:?}");
    let second: Vec<&str> = second.lines().collect();
    assert_eq!(Path::new(second[0]), fs::canonicalize(slot(2)).unwrap());
    let again: Vec<&str> = again.lines().collect();
    assert_eq!(again[0], first[0]);
    assert_eq!(again[1..], [head.as_str(), first[2], "build kept"]);
    // The lane's own worktree is left as it was.
    assert!(!lane.join("left.txt").exists());
}

/// Two checks that run at once, in slots 1 and 2, run in two different
/// checkouts, and a check that later reuses slot 1 runs in slot 1's, not slot
/// 2's. The directories are those the checks' commands saw, read from what
/// they printed.
#[test]
fn two_checks_at_once_run_in_their_slots_own_checkouts() {
    let setup = Setup::new("slot-concurrent");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let up = setup.root.join("up");
    let go = setup.root.join("go");
    fs::create_dir_all(&up).unwrap();
    let mut config = setup.config();
    // Each check says it runs, then waits to be let go: while one waits the
    // other is already running.
    config.check = setup.script(
        "check.sh",
        &format!(
            "pwd\ntouch {up}/$$\nwhile [ ! -e {go} ]; do sleep 0.02; done\n",
            up = up.display(),
            go = go.display()
        ),
    );
    let runner = LiveJobRunner::new(config);
    let start = |key: &str, slot: u32| {
        let spec = JobSpec {
            head: Some(CommitSha(head.clone())),
            worktree: lane.clone(),
            slot: Some(slot),
            ..setup.spec(JobKind::Check)
        };
        runner.start(key, &spec).unwrap()
    };
    let cwd = |job: &JobHandle| {
        assert_eq!(
            runner.wait_for(job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        let log = fs::read_to_string(runner.result(job).unwrap().log).unwrap();
        PathBuf::from(log.lines().next().expect("the check printed its directory"))
    };
    let first = start("t-3-check-1-1", 1);
    let second = start("t-3-check-2-1", 2);
    wait_until("both checks run at once", || {
        fs::read_dir(&up).unwrap().count() == 2
    });
    fs::write(&go, "").unwrap();
    let (first, second) = (cwd(&first), cwd(&second));
    let again = cwd(&start("t-3-check-3-1", 1));

    let slot = |n: u32| {
        fs::canonicalize(
            setup
                .root
                .join(format!("worktrees/.slots/example/widgets/{n}")),
        )
    };
    assert_ne!(first, second, "both checks ran in one checkout");
    assert_eq!(first, slot(1).unwrap());
    assert_eq!(second, slot(2).unwrap());
    assert_eq!(
        again, first,
        "the reused slot ran in another slot's checkout"
    );
    assert_ne!(again, second);
}

/// A failed check's base run uses the same slot's checkout, at the base
/// branch's tip, and the check's own changes there are gone.
#[test]
fn a_failed_checks_base_run_uses_the_same_slot() {
    let setup = Setup::new("slot-base");
    let lane = setup.repo();
    let tip = setup.advance_main();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"at $(pwd) $(git rev-parse HEAD)\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         echo left > left.txt\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head.clone())),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let checkout = fs::canonicalize(setup.root.join("worktrees/.slots/example/widgets/2")).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(
        log.contains(&format!("at {} {head}", checkout.display())),
        "{log}"
    );
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(
        log.contains(&format!("at {} {tip}", checkout.display())),
        "{log}"
    );
    assert!(!log.contains("saw left.txt"), "{log}");
}

/// A failed check's rerun runs in the slot's checkout too, made ready again
/// at the commit the check tested, with `{slot_dir}` filled: not in the
/// lane's worktree at its later head, and not in a literal `{slot_dir}`.
#[test]
fn a_failed_checks_rerun_uses_the_same_slot_at_the_commit_it_checked() {
    let setup = Setup::new("slot-rerun");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    // The lane moves on after the commit to check was named.
    run_git(
        &lane,
        &["commit", "--quiet", "--allow-empty", "-m", "later"],
    );
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "echo \"at $(pwd) $(git rev-parse HEAD) $CARGO_TARGET_DIR\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         echo left > left.txt\n\
         mkdir -p \"$CARGO_TARGET_DIR\"\n\
         if [ ! -e \"$CARGO_TARGET_DIR/ran\" ]; then\n\
         touch \"$CARGO_TARGET_DIR/ran\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n\
         fi\n\
         echo 'test widgets::a ... ok'\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head.clone())),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let worktrees = setup.root.join("worktrees");
    let checkout = fs::canonicalize(worktrees.join(".slots/example/widgets/2")).unwrap();
    let target = worktrees.join(".cache/example/widgets/slot-2/target");
    let log = rerun_log(&setup, key);
    assert!(
        log.contains(&format!(
            "at {} {head} {}",
            checkout.display(),
            target.display()
        )),
        "{log}"
    );
    assert!(!log.contains("saw left.txt"), "{log}");
    assert!(!log.contains("{slot_dir}"), "{log}");
}

/// A check whose checkout cannot be made ready, here because the commit
/// it names does not exist, fails to start and runs nothing.
#[test]
fn a_check_whose_slot_checkout_cannot_be_readied_runs_no_check() {
    let setup = Setup::new("slot-bad-head");
    let lane = setup.repo();
    let mut config = setup.config();
    let ran = setup.root.join("ran");
    config.check = format!("touch {}", ran.display());
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha("0".repeat(40))),
        worktree: lane,
        slot: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert!(runner.start("t-3-check-1-1", &spec).is_err());
    assert!(!ran.exists());
}

/// The conductor's check names no command group: its supervisor is what
/// keeps the slot's directory while it runs, past the runner's own use.
#[test]
fn a_running_checks_supervisor_keeps_its_slot_directory_from_the_sweep() {
    let setup = Setup::new("check-slot-kept");
    let lane = setup.repo();
    let head = setup::run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head)),
        token: None,
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let key = "t-3-check-1-1";
    runner.start(key, &spec).unwrap();
    let cache = setup.root.join("worktrees/.cache/example/widgets");
    let dir = cache.join("slot-2");
    let old = std::time::SystemTime::now() - Duration::from_secs(4 * 24 * 60 * 60);
    for name in ["slot-2", "slot-2.used", "slot-2.group"] {
        fs::File::open(cache.join(name))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
    }
    let worktrees = setup.root.join("worktrees");
    let removed = crate::ports::job_runner::slots::sweep_set_aside(&worktrees);
    runner.stop(key).unwrap();
    assert!(removed.is_empty(), "{removed:?}");
    assert!(dir.exists());
}
