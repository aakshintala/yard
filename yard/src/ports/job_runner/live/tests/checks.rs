use super::*;

/// move.md section 9: a ticket marked `not-harness:<name>` skips each entry
/// whose `harness` is that name, for every job kind, reviews and verifies
/// included, and the job starts on the entry the pick took. With every
/// entry skipped nothing is chosen, and that is no host's harness gap.
#[test]
fn a_not_harness_mark_skips_that_harnesses_entries_for_every_kind() {
    let setup = Setup::new("not-harness");
    let mut config = setup.config();
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "codex"),
    ];
    for kind in [JobKind::Build, JobKind::Review, JobKind::Verify] {
        config.models.insert((kind, Tier::Normal), list.clone());
    }
    let runner = LiveJobRunner::new(config);
    for kind in [JobKind::Build, JobKind::Review, JobKind::Verify] {
        let mut spec = setup.spec(kind);
        spec.authors.clear();
        assert_eq!(
            runner.pick(&spec).unwrap().chosen.unwrap().model,
            "example/a-1"
        );
        spec.not_harness = vec!["fiber".to_string()];
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen.unwrap().model, "example/b-1", "{kind}");
        assert_eq!(
            pick.skipped,
            [(
                "example/a-1".to_string(),
                "the ticket is marked not-harness:fiber".to_string()
            )]
        );
        assert!(!pick.harness_gap);
        assert_eq!(
            runner.prepare(&spec).unwrap().model.as_deref(),
            Some("example/b-1")
        );
        spec.not_harness = vec!["codex".to_string(), "fiber".to_string()];
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen, None);
        assert_eq!(pick.skipped.len(), 2);
        // The marks leave nothing, and the host refused none: still a gap
        // for a ticket marked for a host (D-164-1).
        assert!(pick.harness_gap);
    }
}

/// A job node's `models` names the step whose list the job walks, in place
/// of the list of its kind.
#[test]
fn a_node_that_names_a_models_list_takes_that_steps_list() {
    let setup = Setup::new("node-models");
    let mut config = setup.config();
    config.models.insert(
        (JobKind::Diagnose, Tier::Normal),
        vec![entry("example/diagnoser", "d")],
    );
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.authors.clear();
    let own = runner.pick(&spec).unwrap().chosen.unwrap().model;
    assert_eq!(own, "example/builder");
    spec.models = Some(JobKind::Diagnose);
    assert_eq!(
        runner.pick(&spec).unwrap().chosen.unwrap().model,
        "example/diagnoser"
    );
}

/// A fix whose build's family has an entry the ticket's marks pass over takes
/// the next entry of another family instead of waiting for the first.
#[test]
fn a_fix_does_not_wait_for_a_build_family_entry_the_marks_pass_over() {
    let setup = Setup::new("not-harness-fix");
    let mut config = setup.config();
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "codex"),
    ];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.authors.clear();
    spec.builder = Some("a".to_string());
    assert_eq!(
        runner.pick(&spec).unwrap().chosen.unwrap().model,
        "example/a-1"
    );
    spec.not_harness = vec!["fiber".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "example/b-1");
    assert!(!pick.harness_gap);
}

/// D-164-1: a host that refuses a harness, with the ticket's marks taking
/// the rest, can run no harness entry of the step; an entry left for
/// another reason (a family rule) is no harness gap.
#[test]
fn a_host_refusal_with_the_marks_taking_the_rest_is_a_harness_gap() {
    let setup = Setup::new("harness-gap");
    let mut config = setup.harnessed(&["claude"]);
    // `example/` is served by `claude`, which this host refuses.
    let list = vec![
        entry("example/a-1", "a"),
        harnessed_entry("other/b-1", "b", "fiber"),
    ];
    config.models.insert((JobKind::Review, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors.clear();
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "other/b-1");
    assert!(!pick.harness_gap);
    spec.not_harness = vec!["fiber".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert!(pick.harness_gap);
    // The family rule, not the harness, takes the entry left.
    spec.not_harness.clear();
    spec.authors = vec!["b".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert!(!pick.harness_gap);
}

/// A review skips an entry of the build's family and takes the next; the
/// pick names what it passed over and why.
#[test]
fn a_review_skips_an_entry_of_the_builds_family_and_takes_the_next() {
    let setup = Setup::new("pick-review");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b"), entry("c-1", "c")];
    config.models.insert((JobKind::Review, Tier::Normal), list);
    // The stand-in serves these models too.
    let claude = config.harness.table.get_mut("claude").unwrap();
    claude.models.extend(["a-", "b-", "c-"].map(String::from));
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors = vec!["a".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    let chosen = pick.chosen.unwrap();
    assert_eq!(
        (chosen.model.as_str(), chosen.provider.as_str()),
        ("b-1", "p-b")
    );
    assert_eq!(
        pick.skipped,
        [("a-1".to_string(), "family a wrote the change".to_string())]
    );
    assert_eq!(runner.prepare(&spec).unwrap().model.as_deref(), Some("b-1"));
    // With no author recorded the first entry is taken.
    spec.authors.clear();
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "a-1"
    );
}

/// A fix takes the build's family when it is second on the list, and the
/// first entry when the list has none of it.
#[test]
fn a_fix_takes_the_builds_family_when_it_is_second_on_the_list() {
    let setup = Setup::new("pick-fix");
    let mut config = setup.config();
    let list = vec![entry("b-1", "b"), entry("a-1", "a")];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.builder = Some("a".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "a-1");
    assert_eq!(
        pick.skipped,
        [("b-1".to_string(), "not the build's family a".to_string())]
    );
    spec.builder = Some("z".to_string());
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "b-1"
    );
    spec.builder = None;
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "b-1"
    );
}

/// F-1208, F-1212: the build's family is a preference only while the list
/// has an entry of it that may run. With every entry of it out (or already
/// tried by this job), a fix takes another family's entry that may run.
#[test]
fn a_fix_takes_another_family_when_every_entry_of_the_builds_is_out() {
    let setup = Setup::new("pick-fix-out");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.builder = Some("a".to_string());
    let pick = |spec: &JobSpec| {
        JobRunner::pick(&runner, spec)
            .unwrap()
            .chosen
            .map(|chosen| chosen.model)
    };
    // The build's family has room: it is taken, though it is not alone.
    assert_eq!(pick(&spec).as_deref(), Some("a-1"));
    // Its provider is out: the other family runs.
    spec.quota
        .out
        .insert("p-a".to_string(), "p-a depleted".to_string());
    assert_eq!(pick(&spec).as_deref(), Some("b-1"));
    // The same when its entry failed on a limit in this pass, whatever the
    // reading says.
    spec.quota.out.clear();
    spec.quota.tried.insert("a-1".to_string());
    assert_eq!(pick(&spec).as_deref(), Some("b-1"));
    // Both out: no entry, and each says why.
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let none = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(none.chosen, None);
    assert_eq!(
        none.skipped,
        [
            (
                "a-1".to_string(),
                "a-1 hit its limit on this job".to_string()
            ),
            ("b-1".to_string(), "p-b depleted".to_string()),
        ]
    );
}

/// F-1209, F-1213: an entry this job already hit a limit on is not taken
/// again, though its reading no longer says it is out.
#[test]
fn a_quota_retry_never_takes_an_entry_it_has_tried() {
    let setup = Setup::new("pick-tried");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    config.models.insert((JobKind::Build, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.tried.insert("a-1".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "b-1");
    spec.quota.tried.insert("b-1".to_string());
    assert_eq!(JobRunner::pick(&runner, &spec).unwrap().chosen, None);
}

/// F-1240, F-1243: the retry of a job that never reached a model stays on
/// the entry that job ran on, though its provider has since been marked
/// out and an entry before it has come back; an entry the ticket's marks
/// pass over is not kept.
#[test]
fn a_retry_that_never_reached_a_model_stays_on_its_entry() {
    let setup = Setup::new("pick-same");
    let mut config = setup.config();
    let mut marked = entry("a-1", "a");
    marked.harness = Some("claude".to_string());
    let list = vec![entry("a-0", "a"), marked, entry("b-1", "b")];
    config.models.insert((JobKind::Build, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.same = Some("b-1".to_string());
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "b-1");
    // Its own rules still apply: a mark set since moves it along.
    spec.quota.same = Some("a-1".to_string());
    spec.not_harness = vec!["claude".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "a-0");
}

/// A review or verify job never runs on the family that writes the change.
#[test]
fn a_review_on_the_builder_family_does_not_start() {
    let setup = Setup::new("family");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), builder);
    let runner = LiveJobRunner::new(config);
    let error = runner
        .start("t-3-behaviour-1-1", &setup.spec(JobKind::Behaviour))
        .unwrap_err();
    assert!(error.to_string().contains("wrote the change"), "{error}");
    assert!(!setup.root.join("state/t-3-behaviour-1-1").exists());
}

#[test]
fn stopping_a_running_check_kills_it_and_records_it_stopped() {
    let setup = Setup::new("stop-check");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);

    runner.stop(key).unwrap();

    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "stopped");
    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!setup.root.join("tmp").join(key).exists());
    // Stopping again, or a job never started, changes nothing.
    runner.stop(key).unwrap();
    runner.stop("t-3-check-1-2").unwrap();
}

/// Round 3 finding 1: a pass crashed after it started the supervisor and
/// before the supervisor locked. A stop of that job takes the lock itself,
/// so the late supervisor exits LOCKED and never runs the command.
#[test]
fn stopping_a_job_no_supervisor_has_locked_keeps_a_late_one_from_running_it() {
    let setup = Setup::new("stop-unlocked");
    let key = "t-3-check-1-1";
    let runner = setup.runner();
    runner
        .write_inputs(key, &setup.spec(JobKind::Check))
        .unwrap();
    let dir = setup.root.join("state").join(key);
    assert!(!dir.join("lock").exists());

    runner.stop(key).unwrap();

    second_supervisor_is_refused(&setup, key);
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "stopped");
    let job = runner.find(key).unwrap().unwrap();
    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    // Stopping again reads the stopped lock as no supervisor.
    runner.stop(key).unwrap();
}

/// Seen on a real run: a reviewer with findings ends on `DONE_WITH_CONCERNS`,
/// and `delegate` records that as the job's status.
#[test]
fn a_review_that_ends_with_concerns_succeeded() {
    let setup = Setup::new("review-concerns");
    let runner = setup.runner();
    let text = "Found a.rs:1: wrong.\n";
    setup.record("DONE_WITH_CONCERNS", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    for status in ["BLOCKED", "NEEDS_CONTEXT", "ERROR"] {
        let record = serde_json::json!({ "status": status, "result": { "text": text } });
        assert_eq!(
            record_state(JobKind::Review, Some(&record)),
            JobState::Failed,
            "{status}"
        );
    }
}

#[test]
fn a_failed_check_reruns_its_failing_tests_on_the_base_tip_and_names_those_failing_there() {
    let setup = Setup::new("check-base");
    let lane = setup.repo();
    let tip = setup.advance_main();
    // The branch holds main's head: only then is the base run made.
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"args: $*\"\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n\
         echo \"base at $(git rev-parse HEAD)\"\n\
         echo 'test widgets::b ... FAILED'\n\
         else\n\
         echo 'test widgets::a ... FAILED'\n\
         echo 'test widgets::b ... FAILED'\n\
         fi\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    // From its launch until the wait that starts its base run ends, the
    // check says on disk that its tools are still wanted.
    let wait_file = setup.root.join(format!("state/{key}")).join(BASE_WAIT);
    assert!(wait_file.exists());
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!wait_file.exists(), "the wait ended and its file is left");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );

    // The base run took the tests as `--exact` names, on origin/main's tip.
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(
        log.contains("args: -- --exact widgets::a widgets::b"),
        "{log}"
    );
    assert!(log.contains(&format!("base at {tip}")), "{log}");
    // Its worktree is gone, and so is its entry in the clone.
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    let worktrees = run_git(&clone, &["worktree", "list"]);
    assert!(!worktrees.contains("checkout"), "{worktrees}");
}

#[test]
fn a_failed_test_that_passes_its_rerun_passes_the_check_and_is_named_flaky() {
    let setup = Setup::new("check-rerun-pass");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a", "widgets::b"], &[]);
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    let log = rerun_log(&setup, key);
    assert!(
        log.contains("args: -- --exact widgets::a widgets::b"),
        "{log}"
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

#[test]
fn a_test_that_fails_its_rerun_too_goes_on_alone_to_the_base_run() {
    let setup = Setup::new("check-rerun-again");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a", "widgets::b"], &["widgets::b"]);
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check {
        failed,
        flaky,
        exit,
        ..
    } = runner.result(&job).unwrap().output
    else {
        panic!("expected a check");
    };
    assert_eq!(failed, ["widgets::b"]);
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(exit, "exit 101");
    let base = setup.root.join(format!("state/{key}-base/stdout"));
    let log = fs::read_to_string(base).unwrap();
    assert!(log.contains("args: -- --exact widgets::b\n"), "{log}");
}

#[test]
fn a_check_rerun_whole_that_passes_names_no_test_flaky() {
    // One check names its failed test; the other names none. Neither reran
    // the test by name, so neither has one to call flaky: the conductor
    // records the check itself (D-424-2).
    for script in ["echo 'test widgets::a ... FAILED'; exit 101", "exit 101"] {
        let setup = Setup::new("check-rerun-whole");
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            &format!("echo \"args: $*\"\nif [ ! -e .ran ]; then touch .ran; {script}; fi\n"),
        );
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Succeeded),
            "{script}"
        );
        let JobOutput::Check {
            failed,
            flaky,
            exit,
            ..
        } = runner.result(&job).unwrap().output
        else {
            panic!("expected a check");
        };
        assert!(failed.is_empty() && flaky.is_empty(), "{script}");
        assert_eq!(exit, "exit 101");
        assert!(rerun_log(&setup, key).contains("args: \n"), "{script}");
    }
}

/// A whole rerun that fails names flaky only the first run's failed tests
/// its log shows passing: one it never reached, because an earlier command
/// failed first, may still fail.
#[test]
fn a_rerun_that_fails_early_leaves_the_tests_it_never_ran_failed() {
    let setup = Setup::new("check-rerun-early");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... ok'\n\
         echo 'test widgets::c ... FAILED'; exit 101\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(failed, ["widgets::b", "widgets::c"]);
}

/// A rerun that fails a test the first run did not name leaves it failed
/// beside the first run's own: the base run and the repair deal with both.
#[test]
fn a_rerun_that_fails_a_new_test_besides_the_old_one_names_both() {
    let setup = Setup::new("check-rerun-new");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::a", "widgets::b"]);
}

/// A rerun that stops at an earlier failing command, whose log only names
/// the first run's failed tests in its error text, shows none of them
/// passing: none is a flake, and all stay in the failed list.
#[test]
fn a_rerun_that_names_a_test_without_a_pass_line_shows_no_flake() {
    let setup = Setup::new("check-rerun-named");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101; fi\n\
         echo 'lint: skipped widgets::a and widgets::b'; exit 1\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::a", "widgets::b"]);
}

/// A test whose name only begins or ends another test's name in the rerun's
/// log is not shown to have passed.
#[test]
fn a_rerun_log_naming_a_longer_test_does_not_show_a_shorter_one_ran() {
    let setup = Setup::new("check-rerun-prefix");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::b ... FAILED'; echo 'test widgets::bc ... FAILED'; exit 101; fi\n\
         echo 'test widgets::bc ... FAILED'; exit 101\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::b", "widgets::bc"]);
}

/// A check whose first run and rerun both fail with no test named fails as
/// it did, with its whole rerun on disk.
#[test]
fn a_check_that_fails_its_whole_rerun_too_fails() {
    let setup = Setup::new("check-rerun-whole-fails");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "echo ran; exit 101".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(rerun_log(&setup, key).contains("ran"));
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(failed.is_empty() && flaky.is_empty());
}

/// A branch behind main's head is stale (D-241-1): the conductor merges main
/// in and checks again before any base verdict, so the failed check makes no
/// base run and no checkout, and `check_tests` never runs.
#[test]
fn a_failed_check_on_a_branch_behind_main_makes_no_base_run() {
    let setup = Setup::new("check-base-stale");
    let lane = setup.repo();
    setup.advance_main();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"ran in $(git rev-parse --abbrev-ref HEAD)\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
    let clone = setup.root.join("clones/example/widgets");
    let worktrees = run_git(&clone, &["worktree", "list"]);
    assert!(!worktrees.contains("checkout"), "{worktrees}");
}

#[test]
fn a_failed_check_that_names_no_test_reports_none_and_runs_no_base() {
    let setup = Setup::new("check-build-error");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "echo 'error[E0425]: cannot find value'; exit 101".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

#[test]
fn a_base_run_is_killed_at_the_base_timeout_and_names_nothing_failing_there() {
    let setup = Setup::new("check-base-timeout");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.base_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!base.join("checkout").exists());
}

#[test]
fn a_base_run_gets_the_base_timeout_not_the_check_timeout() {
    let setup = Setup::new("check-base-longer");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 3; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_timeout = Duration::from_secs(1);
    config.base_timeout = Duration::from_secs(30);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

#[test]
fn a_check_launched_from_an_order_is_killed_at_the_orders_check_timeout() {
    let (setup, key, output) =
        run_check_under_order_timeouts("order-check-timeout", "sleep 30 & wait\n", 1_000, 30_000);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    assert!(matches!(output, JobOutput::Check { .. }));
}

#[test]
fn a_base_run_from_an_order_is_killed_at_the_orders_base_timeout() {
    let (setup, key, output) = run_check_under_order_timeouts(
        "order-base-timeout",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
        30_000,
        1_000,
    );
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            test_report: None,
        }
    );
}

#[test]
fn an_order_carries_its_repos_timeouts_to_the_runner() {
    let setup = Setup::new("order-timeouts");
    let order = CheckOrder {
        builds: Some(5),
        build_threads: None,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "develop".to_string(),
        check_timeout_ms: 5_400_000,
        check_env: Vec::new(),
        base_timeout_ms: Some(600_000),
        failed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
    };
    let runner = LiveJobRunner::new(setup.config().with_check(&order));
    assert_eq!(runner.check_order(), order);
    // An older order without a base timeout takes the check's.
    let older = CheckOrder {
        base_timeout_ms: None,
        ..order
    };
    let runner = LiveJobRunner::new(setup.config().with_check(&older));
    assert_eq!(runner.check_order().base_timeout_ms, Some(5_400_000));
}

#[test]
fn stopping_a_check_during_its_base_run_stops_that_run_and_removes_its_worktree() {
    let setup = Setup::new("check-base-stop");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    // The check fails and its base run starts, and runs on.
    let base = setup.root.join(format!("state/{key}-base"));
    wait_until("the base run to start", || {
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
        base.join("lock").exists()
    });

    runner.stop(key).unwrap();
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
}

#[test]
fn a_check_with_a_separator_in_an_earlier_command_reruns_its_failing_tests_on_the_base() {
    let setup = Setup::new("check-base-chained");
    let lane = setup.repo();
    let tip = setup.advance_main();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    let script = setup.script(
        "check.sh",
        "echo \"args: $*\"\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n\
         echo \"base at $(git rev-parse HEAD)\"\n\
         fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    // An earlier command with its own `--`, as `cargo fmt -- --check && cargo test`.
    config.check = format!("echo 'fmt -- --check' && {script} -- --nocapture");
    config.check_tests = Some(format!("{script} -- --exact"));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    // The base run gets the names after check_tests' own arguments, on the tip.
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(log.contains("args: -- --exact widgets::a"), "{log}");
    assert!(log.contains(&format!("base at {tip}")), "{log}");
}

#[test]
fn a_failed_check_with_no_check_tests_makes_no_base_run_and_names_none_failing_there() {
    let setup = Setup::new("check-no-tests");
    let lane = setup.repo();
    let mut config = setup.config();
    let script = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check = format!("echo 'fmt -- --check' && {script} -- --nocapture");
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

/// A restart after `check_tests` was unset finds a base run the old config
/// started. It is stopped and its checkout removed, not left running.
#[test]
fn a_base_run_left_running_when_check_tests_is_unset_is_stopped_on_wait() {
    let setup = Setup::new("check-base-unset");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config.clone());
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let base = setup.root.join(format!("state/{key}-base"));
    wait_until("the base run to start", || {
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
        base.join("lock").exists()
    });

    // The restarted runner has `check_tests` unset.
    config.check_tests = None;
    let restarted = LiveJobRunner::new(config);
    assert_eq!(
        restarted.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
}

/// A check killed at its timeout runs its failed tests and the ones still
/// running at the kill on the base (contracts.md): a pass there leaves both
/// the branch's.
#[test]
fn a_timed_out_check_runs_its_failed_and_still_running_tests_on_the_base() {
    let setup = Setup::new("check-timeout-base");
    let lane = setup.repo();
    let mut config = setup.config();
    let names = setup.root.join("base-names");
    config.check = setup.script(
        "check.sh",
        &format!(
            "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then echo \"$@\" > {}; exit 0; fi\n\
             echo 'test widgets::a ... FAILED'\n\
             echo 'test widgets::b has been running for over 60 seconds'\n\
             sleep 30 & wait\n",
            names.display()
        ),
    );
    config.check_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "timeout");
    assert_eq!(
        fs::read_to_string(&names).unwrap().trim(),
        "widgets::a widgets::b"
    );
    assert!(!setup.root.join(format!("state/{key}-rerun")).exists());
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "timeout".to_string(),
            flaky: Vec::new(),
            running: vec!["widgets::b".to_string()],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

/// A base run killed at its own timeout fails the tests it names as still
/// running there: they are the tests failing on main.
#[test]
fn a_base_run_killed_at_its_timeout_fails_the_tests_still_running_there() {
    let setup = Setup::new("check-timeout-base-hangs");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        ("", "timeout"),
        (
            "test widgets::b has been running for over 60 seconds\n",
            "timeout",
        ),
    );
    assert_eq!(
        result_of_ended_check(&setup, key),
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "timeout".to_string(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            flaky: Vec::new(),
            test_report: None,
        }
    );
}

/// The tests a base run killed at its timeout names are the base's whether
/// or not the branch's log named them: one the branch's log lacks is kept.
#[test]
fn a_base_run_killed_at_its_timeout_keeps_the_tests_it_names_the_branch_did_not() {
    let setup = Setup::new("check-timeout-base-other");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        (
            "test widgets::a ... FAILED\n\
             test widgets::b has been running for over 60 seconds\n",
            "timeout",
        ),
        (
            "test widgets::a ... FAILED\n\
             test widgets::c has been running for over 60 seconds\n",
            "timeout",
        ),
    );
    assert_eq!(
        result_of_ended_check(&setup, key),
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string(), "widgets::c".to_string()],
            exit: "timeout".to_string(),
            running: vec!["widgets::b".to_string()],
            base_timed_out: true,
            token_lost: false,
            flaky: Vec::new(),
            test_report: None,
        }
    );
}

/// A test that warned it had run over 60 seconds and then finished is not
/// still running at the kill.
#[test]
fn a_test_that_warned_and_then_finished_is_not_listed_as_running() {
    let setup = Setup::new("check-timeout-finished");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        (
            "test widgets::a has been running for over 60 seconds\n\
             test widgets::b has been running for over 60 seconds\n\
             test widgets::a ... ok\n",
            "timeout",
        ),
        ("", "exit 0"),
    );
    let JobOutput::Check { running, .. } = result_of_ended_check(&setup, key) else {
        panic!("expected a check");
    };
    assert_eq!(running, ["widgets::b"]);
}

/// The base run's start waits on the clone lock, which the test holds. The
/// call that finds the failure returns at once, and the start finishes on
/// the next call after the lock is released.
#[test]
fn a_base_run_that_waits_on_the_clone_lock_does_not_hold_the_wait_past_its_timeout() {
    let setup = Setup::new("check-base-lease");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check_tests = Some(config.check.clone());
    let reader = LiveJobRunner::new(config.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);

    // The clone lock `lock_clone` takes: `.yard-locks` under the clones root.
    let lock_path = setup.root.join("clones/.yard-locks/example/widgets");
    fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.lock().unwrap();

    // The first call runs on its own thread, so a call that blocks fails the
    // test rather than hanging it.
    let (answers, first) = mpsc::channel();
    let (done_tx, last) = mpsc::channel();
    let waiter = thread::spawn(move || {
        answers.send(runner.wait_for(&job, Duration::ZERO)).unwrap();
        done_tx.send(runner.wait(&job)).unwrap();
    });
    let first = first.recv_timeout(wait::bound());
    drop(held);
    assert_eq!(
        first
            .expect("the wait blocked on the base's clone lock")
            .unwrap(),
        None
    );
    assert_eq!(
        last.recv_timeout(wait::bound())
            .expect("the base run never ended")
            .unwrap(),
        JobState::Failed
    );
    waiter.join().unwrap();

    assert_eq!(
        reader.result(&JobHandle(key.to_string())).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

/// A stop that comes before a base run's start claims the run: the start
/// that follows leaves no checkout and runs nothing.
#[test]
fn a_base_run_started_after_its_check_was_stopped_never_runs() {
    let setup = Setup::new("check-base-stop-first");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_tests = Some(config.check.clone());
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

    runner.stop(key).unwrap();
    runner
        .start_base(key, &base_key(key), &["widgets::a".to_string()])
        .unwrap();

    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("lock")).unwrap(), STOPPED);
    assert!(!base.join("stdout").exists());
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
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

#[test]
fn a_repair_brief_names_the_failed_tests_and_quotes_the_last_200_lines_of_the_check() {
    let setup = Setup::new("repair");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let lines: Vec<String> = (1..=250).map(|n| format!("line {n}")).collect();
    fs::write(&log, lines.join("\n")).unwrap();
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let runner = setup.runner();
    runner.start("t-3-build-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-build-1-1/prompt.md")).unwrap();
    assert!(prompt.contains("## The local check failed"));
    assert!(prompt.contains("- `widgets::holds_three`\n"));
    assert!(prompt.contains("line 51\n") && prompt.contains("line 250"));
    assert!(!prompt.contains("line 50\n"));
    assert!(prompt.contains(&format!("`{}`", log.display())));
    // The section follows the ticket, inside the build brief.
    assert!(prompt.find("## The local check failed") > prompt.find("## Ticket"));
    assert!(!prompt.contains("{{"));
}

/// The brief of a check killed at its timeout names the failed tests and
/// the ones still running at the kill; one that names neither says it was
/// killed, with the log's tail.
#[test]
fn a_repair_brief_for_a_timed_out_check_names_the_failed_and_the_still_running_tests() {
    let setup = Setup::new("repair-timeout");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(
        &log,
        "test worker::b has been running for over 60 seconds\n",
    )
    .unwrap();
    let prompt = |key: &str, tests: &[&str], running: &[&str]| {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: names(tests),
                log: log.display().to_string(),
                running: Some(names(running)),
            }),
            ..setup.spec(JobKind::Build)
        };
        setup.runner().start(key, &spec).unwrap();
        fs::read_to_string(setup.root.join(format!("state/{key}/prompt.md"))).unwrap()
    };
    let named = prompt("t-3-build-1-1", &["worker::a"], &["worker::b"]);
    assert!(named.contains("- `worker::a`\n"), "{named}");
    assert!(
        named.contains(
            "- `worker::b`: still running when the check was killed at check_timeout_secs\n"
        ),
        "{named}"
    );
    let failed_only = prompt("t-3-build-1-3", &["worker::a"], &[]);
    assert!(failed_only.contains("- `worker::a`\n"), "{failed_only}");
    assert!(
        failed_only.contains(
            "- the check was killed at check_timeout_secs, and its log names no test as still running\n"
        ),
        "{failed_only}"
    );
    let none = prompt("t-3-build-1-2", &[], &[]);
    assert!(
        none.contains("the check was killed at check_timeout_secs"),
        "{none}"
    );
    assert!(none.contains("has been running for over 60 seconds"));
}

#[test]
fn a_fix_job_sent_a_conflicted_merge_gets_the_merge_brief_with_main_and_the_files() {
    let setup = Setup::new("merge");
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/lib.rs".to_string(), "README.md".to_string()],
        }),
        ..setup.spec(JobKind::Fix)
    };
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    let runner = LiveJobRunner::new(config);
    runner.start("t-3-fix-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-fix-1-1/prompt.md")).unwrap();
    assert!(
        prompt.contains("# Finish the merge of main into t-3"),
        "{prompt}"
    );
    assert!(prompt.contains("(abc123)"));
    assert!(prompt.contains("- `src/lib.rs`\n- `README.md`\n"));
    assert!(!prompt.contains("Fix review findings"));
    assert!(!prompt.contains("{{"));
}

#[test]
fn the_review_of_a_merge_resolution_gets_the_merge_review_brief_with_its_section() {
    let setup = Setup::new("review-merge");
    let section =
        "This branch (t-3): Widget\n\n- `src/lib.rs`: main moves\n\n```diff\n+{{brief}}\n```";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        merge_review: Some(section.to_string()),
        ..setup.spec(JobKind::Review)
    };
    let runner = LiveJobRunner::new(setup.config());
    runner.start("t-3-review-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-review-1-1/prompt.md")).unwrap();
    assert!(
        prompt.contains("# Review the merge of main into t-3"),
        "{prompt}"
    );
    assert!(prompt.contains("this is how a conflict with the base branch was resolved"));
    // The section as given: a placeholder quoted in its diff is left alone.
    assert!(prompt.contains(section), "{prompt}");
    assert!(prompt.contains("yard job end"));
}

/// The form the merge review brief shows must be one `yard job end` takes:
/// a reviewer who copies it records its finding instead of being refused.
#[test]
fn the_merge_review_brief_example_is_a_form_job_end_takes() {
    let brief = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review-merge.md"),
    )
    .unwrap();
    assert!(brief.contains("`spec_gap`") && brief.contains("`UNDECIDED:`"));
    let example = brief
        .split("```json\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .unwrap();
    let form: serde_json::Value = serde_json::from_str(example).unwrap();
    let findings = crate::store::reviewer_forms::review_findings(&form).unwrap();
    assert_eq!(findings.len(), 1);
}

/// The log a repair brief quotes comes from the store, where a worker's
/// `finished` put it: `yardd` reads it only inside its own job dirs, so a
/// worker cannot have a key or the store read back to it in a prompt.
#[test]
fn a_repair_brief_never_quotes_a_log_outside_the_job_dirs() {
    let setup = Setup::new("repair-outside");
    let secret = setup.root.join("app-key.pem");
    fs::write(&secret, "SECRET\n").unwrap();
    let jobs = setup.root.join("state/t-3-check-1-1");
    fs::create_dir_all(&jobs).unwrap();
    let link = jobs.join("stdout");
    std::os::unix::fs::symlink(&secret, &link).unwrap();
    let dotted = jobs.join("../../app-key.pem");
    let runner = setup.runner();
    for (n, log) in [&secret, &link, &dotted].into_iter().enumerate() {
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: vec!["widgets::holds_three".to_string()],
                log: log.display().to_string(),
                running: None,
            }),
            ..setup.spec(JobKind::Build)
        };
        let order = runner.prepare(&spec).unwrap();
        let prompt = order.prompt.unwrap();
        assert!(!prompt.contains("SECRET"), "{log:?}: {prompt}");
        assert!(prompt.contains("outside yard's job dirs"), "{n}: {prompt}");
        assert!(prompt.contains("- `widgets::holds_three`\n"));
    }
}

/// `result` replaces `text` with a new file rather than truncating the old
/// one, so a reader that opened it, or a worker's `fetch` of it, never sees
/// it empty or cut short.
#[test]
fn a_second_result_replaces_text_whole_and_leaves_the_first_readable() {
    use std::os::unix::fs::MetadataExt;
    let setup = Setup::new("text-whole");
    setup.record("DONE", "Built.");
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = runner.result(&job).unwrap().log;
    let first = fs::metadata(&log).unwrap().ino();
    let mut open = fs::File::open(&log).unwrap();
    assert_eq!(runner.result(&job).unwrap().log, log);
    assert_ne!(fs::metadata(&log).unwrap().ino(), first);
    let mut text = String::new();
    std::io::Read::read_to_string(&mut open, &mut text).unwrap();
    assert!(text.starts_with("Built."), "{text}");
}
