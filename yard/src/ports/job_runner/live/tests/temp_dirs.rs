//! A check run's temp dir: each run of a check has its own, under a short
//! name, and its end or stop removes that one alone (t-1442). An activation's
//! too, for its user alone, and gone however the activation ends (t-1691).

use super::*;

const KEY: &str = "t-1434-check-1797972435443-28113";

#[test]
fn every_run_of_a_check_has_its_own_short_temp_dir_name() {
    let root = Path::new("/check-tmp");
    let name = |key: &str| {
        let dir = temp_dir(root, key);
        dir.strip_prefix(root).unwrap().display().to_string()
    };
    assert_eq!(name(KEY), "28113");
    assert_eq!(name(&format!("{KEY}-rerun")), "28113r");
    assert_eq!(name(&format!("{KEY}-base")), "28113b");
    assert_eq!(name(&format!("{KEY}-test")), "28113t");
    assert_eq!(name(&format!("{KEY}-test-rerun")), "28113tr");
    assert_eq!(name(&format!("{KEY}-test-base")), "28113tb");
    // Another check of the same ticket, started in the same millisecond.
    assert_eq!(name("t-1434-check-1797972435443-28114"), "28114");
    // A key with no number still gets a short name of its own.
    let (one, two) = (name("t-1-check-one"), name("t-1-check-two"));
    assert!(one.len() <= 12 && two.len() <= 12, "{one} {two}");
    assert_ne!(one, two);
}

/// A runner whose checks each write `mine` in their temp dir, wait for the
/// release file named like that dir, and pass only if `mine` is still there.
fn held_runner(setup: &Setup) -> LiveJobRunner {
    let mut config = setup.config();
    let root = setup.root.display();
    config.check = format!(
        "echo mine > \"$TMPDIR/mine\"; \
         while [ ! -f {root}/release.${{TMPDIR##*/}} ] && [ -d {root} ]; do sleep 0.01; done; \
         [ -f \"$TMPDIR/mine\" ]"
    );
    LiveJobRunner::new(config)
}

#[test]
fn ending_or_stopping_a_run_removes_its_own_temp_dir_and_no_other() {
    let setup = Setup::new("check-tmp-own");
    let runner = held_runner(&setup);
    let tmp = setup.root.join("tmp");
    let keys = [
        KEY.to_string(),
        format!("{KEY}-rerun"),
        format!("{KEY}-base"),
    ];
    let jobs: Vec<_> = keys
        .iter()
        .map(|key| runner.start(key, &setup.spec(JobKind::Check)).unwrap())
        .collect();
    let dirs: Vec<_> = keys.iter().map(|key| temp_dir(&tmp, key)).collect();
    wait_until("each run to make its temp dir", || {
        dirs.iter().all(|dir| dir.is_dir())
    });
    let left = || dirs.iter().map(|dir| dir.is_dir()).collect::<Vec<_>>();

    // A rerun that ends by itself, and the dir an older runner named by its
    // key.
    let old = old_temp_dir(&tmp, &keys[1]);
    fs::create_dir_all(old.join("left")).unwrap();
    fs::write(setup.root.join("release.28113r"), "").unwrap();
    assert_eq!(runner.wait(&jobs[1]).unwrap(), JobState::Succeeded);
    assert_eq!(left(), [true, false, true]);
    assert!(!old.exists());

    // A stopped base run, with an old dir too.
    let old = old_temp_dir(&tmp, &keys[2]);
    fs::create_dir_all(&old).unwrap();
    runner.stop(&keys[2]).unwrap();
    assert_eq!(left(), [true, false, false]);
    assert!(!old.exists());

    runner.stop(&keys[0]).unwrap();
    assert_eq!(left(), [false, false, false]);
}

/// Two checks of one ticket, started in the same millisecond, run at once:
/// one that finishes or is stopped leaves the other's dir and its files.
#[test]
fn a_check_that_ends_leaves_the_temp_dir_of_another_running_check() {
    for stopped in [false, true] {
        let setup = Setup::new("check-tmp-two");
        let runner = held_runner(&setup);
        let tmp = setup.root.join("tmp");
        let (one, two) = (KEY, "t-1434-check-1797972435443-28114");
        let first = runner.start(one, &setup.spec(JobKind::Check)).unwrap();
        let second = runner.start(two, &setup.spec(JobKind::Check)).unwrap();
        let (one_dir, two_dir) = (tmp.join("28113"), tmp.join("28114"));
        wait_until("both checks to write in their temp dirs", || {
            one_dir.join("mine").is_file() && two_dir.join("mine").is_file()
        });

        if stopped {
            runner.stop(one).unwrap();
        } else {
            fs::write(setup.root.join("release.28113"), "").unwrap();
            assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
        }
        assert!(!one_dir.exists(), "stopped: {stopped}");
        assert!(two_dir.join("mine").is_file(), "stopped: {stopped}");

        fs::write(setup.root.join("release.28114"), "").unwrap();
        assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
        assert!(!two_dir.exists(), "stopped: {stopped}");
    }
}

/// The spec of activation `id`, whose token is `token`.
pub(super) fn activation(setup: &Setup, id: i64, token: &str) -> JobSpec {
    JobSpec {
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(crate::ports::job_runner::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: token.to_string(),
            compact_window_tokens: 120_000,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    }
}

/// Two activations never share a `TMPDIR`, so a file of one short name in
/// each is its own (t-1691).
#[test]
fn two_activations_get_their_own_tmpdir() {
    let setup = Setup::new("activation-tmpdir");
    let runner = setup.runner();
    setup.record("DONE", "Looked.");
    fs::write(
        setup.bin("claude.pre"),
        "printf '%s' \"${TMPDIR-unset}\" > \"$dir/run-$n.tmpdir\"\n",
    )
    .unwrap();
    for (id, run) in [(9, 1), (10, 2)] {
        let spec = activation(&setup, id, &format!("role-token-for-{run}"));
        let job = runner
            .start(&format!("t-0-activation-1000-{id}"), &spec)
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    }
    let tmpdir = |run: u32| fs::read_to_string(setup.bin(&format!("run-{run}.tmpdir"))).unwrap();
    assert_ne!(tmpdir(1), tmpdir(2), "both activations share one TMPDIR");
}

#[test]
fn an_activations_temp_dir_name_is_short_and_no_checks() {
    let root = Path::new("/check-tmp");
    let name = |key: &str| {
        let dir = activation_temp_dir(root, key);
        dir.strip_prefix(root).unwrap().display().to_string()
    };
    assert_eq!(name("t-0-activation-1797972435443-28113"), "a28113");
    assert_ne!(activation_temp_dir(root, KEY), temp_dir(root, KEY));
    let (one, two) = (name("t-0-activation-one"), name("t-0-activation-two"));
    assert_ne!(one, two);
    let long = name("t-0-activation-1000-9223372036854775807");
    for name in [&one, &two, &long] {
        assert!(name.len() <= 12, "{name}");
    }
}

/// Two roles' activations running at once each write and read back a file of
/// one short name. A file of that name in the parent, as another user's in
/// `/tmp`, and one left in an activation's own dir by an earlier run are not
/// what either reads. The dir is its user's alone, and goes at the end.
#[test]
fn one_file_name_in_two_activations_holds_each_ones_own_text() {
    let setup = Setup::new("activation-tmp-names");
    let runner = setup.runner();
    setup.record("DONE", "Looked.");
    let tmp = setup.root.join("tmp");
    let dirs = [tmp.join("a9"), tmp.join("a10")];
    fs::create_dir_all(&dirs[0]).unwrap();
    fs::write(tmp.join("r2.txt"), "an old log").unwrap();
    fs::write(dirs[0].join("r2.txt"), "an old log").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "me=$dir/act-$YARD_ACTIVATION\n\
         [ -e \"$TMPDIR/r2.txt\" ] && echo stale > \"$me.stale\"\n\
         ls -ld \"$TMPDIR\" | cut -c1-10 > \"$me.mode\"\n\
         printf 'by %s' \"$YARD_ACTIVATION\" > \"$TMPDIR/r2.txt\" && : > \"$me.wrote\"\n\
         while [ ! -f \"$dir/go\" ] && [ -d \"$dir\" ]; do sleep 0.01; done\n\
         cat \"$TMPDIR/r2.txt\" > \"$me.read\"\n",
    )
    .unwrap();
    let start = |id: i64, token: &str| {
        let key = format!("t-0-activation-1000-{id}");
        let job = runner.start(&key, &activation(&setup, id, token)).unwrap();
        wait_for_file(&setup.bin(&format!("act-{id}.wrote")));
        job
    };
    let jobs = [start(9, "surveyor-token"), start(10, "flywheel-token")];
    assert!(dirs.iter().all(|dir| dir.is_dir()));
    fs::write(setup.bin("go"), "").unwrap();
    for job in &jobs {
        assert_eq!(runner.wait(job).unwrap(), JobState::Succeeded);
    }
    let read = |name: &str| fs::read_to_string(setup.bin(name)).unwrap();
    for id in [9, 10] {
        assert_eq!(read(&format!("act-{id}.read")), format!("by {id}"));
        assert_eq!(read(&format!("act-{id}.mode")).trim(), "drwx------");
        assert!(!setup.bin(&format!("act-{id}.stale")).exists(), "{id}");
    }
    assert!(dirs.iter().all(|dir| !dir.exists()));
    assert_eq!(
        fs::read_to_string(tmp.join("r2.txt")).unwrap(),
        "an old log"
    );
}

/// A stopped activation's temp dir goes, and so does one whose supervisor
/// was killed and removed nothing itself.
#[test]
fn a_stopped_or_dead_activation_leaves_no_temp_dir() {
    for dead in [false, true] {
        let setup = Setup::new("activation-tmp-died");
        let runner = setup.runner();
        setup.record("DONE", "Looked.");
        fs::write(setup.bin("claude.pre"), "echo mine > \"$TMPDIR/mine\"\n").unwrap();
        fs::write(setup.bin("hold"), "").unwrap();
        let key = "t-0-activation-1000-9";
        let job = runner
            .start(key, &activation(&setup, 9, "role-token"))
            .unwrap();
        wait_for_file(&setup.bin("run-started"));
        let dir = setup.root.join("tmp/a9");
        assert!(dir.join("mine").is_file(), "dead: {dead}");
        if dead {
            kill_supervisor(&setup, key);
            assert!(dir.join("mine").is_file());
            assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
        } else {
            runner.stop(key).unwrap();
        }
        assert!(!dir.exists(), "dead: {dead}");
    }
}

/// An activation whose temp dir cannot be made fails and starts no harness:
/// it never falls back to a shared one.
#[test]
fn an_activation_with_no_temp_dir_does_not_run() {
    let setup = Setup::new("activation-tmp-none");
    let runner = setup.runner();
    setup.record("DONE", "Looked.");
    fs::write(setup.root.join("tmp"), "a file, not a dir").unwrap();
    let job = runner
        .start(
            "t-0-activation-1000-9",
            &activation(&setup, 9, "role-token"),
        )
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(setup.runs(), 0);
}

/// A successful exit stays successful when cleanup retries cross its deadline.
#[test]
fn a_completed_activation_keeps_success_when_cleanup_crosses_its_deadline() {
    let setup = Setup::new("activation-cleanup-deadline");
    let runner = setup.runner();
    setup.record("DONE", "Looked.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-0-activation-1000-9";
    let job = runner
        .start(key, &activation(&setup, 9, "role-token"))
        .unwrap();
    wait_for_file(&setup.bin("run-started"));
    let dir = setup.root.join("tmp/a9");
    let aside = setup.root.join("aside");
    fs::rename(&dir, &aside).unwrap();
    fs::write(&dir, "not a directory").unwrap();
    fs::write(setup.bin("release"), "").unwrap();
    let job_dir = setup.job_dir(key);
    wait_for_file(&job_dir.join("exit"));
    assert_eq!(
        fs::read_to_string(job_dir.join("exit")).unwrap().trim(),
        "0"
    );
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
    assert!(!job_dir.join(TIMED_OUT).exists());
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(job_dir.join("lock"))
        .unwrap();
    lock.set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    let begun = std::time::Instant::now();
    let blocked = runner.wait_for(&job, Duration::from_millis(300));
    let elapsed = begun.elapsed();
    assert_eq!(blocked.as_ref().unwrap(), &None);
    assert!(
        elapsed >= Duration::from_millis(200),
        "cleanup wait returned too early: {elapsed:?}"
    );
    assert!(dir.is_file(), "cleanup must still be blocked: {blocked:?}");
    assert_eq!(
        fs::read_to_string(job_dir.join("exit")).unwrap().trim(),
        "0"
    );
    let timed_out = job_dir.join(TIMED_OUT).exists();
    fs::remove_file(&dir).unwrap();
    fs::rename(&aside, &dir).unwrap();
    assert_eq!(
        runner.wait(&job).unwrap(),
        JobState::Succeeded,
        "poll while blocked: {blocked:?}; timeout marker: {timed_out}"
    );
    assert!(!job_dir.join(TIMED_OUT).exists());
}

/// A temp dir that cannot be removed holds the activation, however it ended:
/// it reads as still running and a stop of it fails, each trying the removal
/// again, until the dir is gone. Then it ends as it did end. A plain file in
/// the dir's place is what stops the removal: a file mode stops no root, and
/// CI runs these tests as root too.
#[test]
fn an_activation_whose_temp_dir_cannot_be_removed_has_not_ended() {
    for how in ["ended", "stopped", "dead"] {
        let setup = Setup::new("activation-tmp-kept");
        let runner = setup.runner();
        setup.record("DONE", "Looked.");
        fs::write(setup.bin("claude.pre"), "echo mine > \"$TMPDIR/mine\"\n").unwrap();
        fs::write(setup.bin("hold"), "").unwrap();
        let key = "t-0-activation-1000-9";
        let spec = activation(&setup, 9, "role-token");
        let job = runner.start(key, &spec).unwrap();
        wait_for_file(&setup.bin("run-started"));
        let dir = setup.root.join("tmp/a9");
        let exit = setup.job_dir(key).join("exit");
        let aside = setup.root.join("aside");
        fs::rename(&dir, &aside).unwrap();
        fs::write(&dir, "no dir, so its removal as a tree fails").unwrap();
        match how {
            "ended" => {
                fs::write(setup.bin("release"), "").unwrap();
                wait_for_file(&exit);
            }
            "stopped" => assert!(runner.stop(key).is_err()),
            _ => kill_supervisor(&setup, key),
        }
        for _ in 0..2 {
            let state = runner.wait_for(&job, Duration::from_millis(300)).unwrap();
            assert_eq!(state, None, "{how}");
            assert!(dir.is_file(), "{how}");
        }
        assert!(runner.stop(key).is_err(), "{how}");
        assert_eq!(exit.exists(), how != "dead", "{how}");

        fs::remove_file(&dir).unwrap();
        fs::rename(&aside, &dir).unwrap();
        assert!(dir.join("mine").is_file(), "{how}");
        let state = match how {
            "ended" => JobState::Succeeded,
            _ => JobState::Failed,
        };
        // A runner started since, as after a restart, ends it too.
        assert_eq!(setup.runner().wait(&job).unwrap(), state, "{how}");
        assert!(!dir.exists(), "{how}");
    }
}
