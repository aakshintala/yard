//! A check run's temp dir: each run of a check has its own, under a short
//! name, and its end or stop removes that one alone (t-1442).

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
        let spec = JobSpec {
            kind: JobKind::Activation,
            brief: "The brief.\n".to_string(),
            activation: Some(crate::ports::job_runner::ActivationJob {
                outputs: None,
                id,
                model: "example/role:high".to_string(),
                timeout_ms: 60_000,
                token: format!("role-token-for-{run}"),
                compact_window_tokens: 120_000,
                prompt_cache: None,
                auto_mode_settings: None,
                owner_messages: Vec::new(),
            }),
            ..setup.spec(JobKind::Activation)
        };
        let job = runner
            .start(&format!("t-0-activation-1000-{id}"), &spec)
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    }
    let tmpdir = |run: u32| fs::read_to_string(setup.bin(&format!("run-{run}.tmpdir"))).unwrap();
    assert_ne!(tmpdir(1), tmpdir(2), "both activations share one TMPDIR");
}
