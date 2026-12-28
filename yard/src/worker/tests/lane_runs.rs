//! A ticket's jobs and git run in a worker on the same host as yardd.

use super::*;

/// Two `ended` calls, each with a runner of its own, find a failed check and
/// both start its base run. A `post-checkout` hook makes `git worktree add`
/// slow and logs where it starts and ends. One add runs, and the base run
/// starts only after it ends.
#[test]
fn concurrent_ended_calls_on_a_failed_check_add_the_base_checkout_once_and_run_after_it() {
    let dir = temp_dir("base-once");
    seed_repo(&dir);
    let worker = Arc::new(Worker::new(worker_config(&dir, "127.0.0.1:1", RIGHT)).unwrap());
    let clone = worker.config.clones.join("example/widgets");
    let worktree = worker.config.worktrees.join("example/widgets/t-1");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "yard/t-1",
            worktree.to_str().unwrap(),
            "origin/main",
        ],
    );
    let log = dir.join("order.log");
    let hook = clone.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let text = format!("#!/bin/sh\necho add-start >> {log:?}\nsleep 1\necho add-end >> {log:?}\n");
    fs::write(&hook, text).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let script = dir.join("check.sh");
    let text = format!(
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then echo base >> {log:?}; fi\n\
         echo 'test widgets::a ... FAILED'\nexit 101\n"
    );
    fs::write(&script, text).unwrap();
    let command = format!("sh {script:?}");
    let mut order = check_order(&worktree);
    order.check = Some(CheckOrder {
        builds: None,
        build_threads: None,
        split: None,
        check: command.clone(),
        check_tests: Some(command),
        base_branch: "main".to_string(),
        check_timeout_ms: 60_000,
        check_env: Vec::new(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        passed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
        phase: None,
        failed_first: Vec::new(),
        compare_base: false,
    });

    let key = "t-1-check-1000-1";
    // No connection is live, so the launch is for number 0.
    grant_lease(&worker.config, 3_600);
    let runner = runner_for(&worker.config);
    runner
        .launch_if(key, &order, None, Instant::now(), || true)
        .unwrap();
    wait_until("the check to end", || {
        worker.config.state.join(key).join("exit").exists()
    });
    // Each call finds the failure and starts the base run; the second comes
    // while the first's add is under way.
    let call = |runner: &Arc<runner::Runner>| {
        let runner = runner.clone();
        std::thread::spawn(move || runner.ended(key).map(|ended| ended.map(|e| e.state)))
    };
    let first = call(&runner);
    wait_until("the base checkout to be added", || log.exists());
    let second = call(&runner);
    for ended in [first, second] {
        ended.join().unwrap().unwrap();
    }
    wait_until("the base run to log", || {
        fs::read_to_string(&log).is_ok_and(|text| text.lines().count() >= 3)
    });
    let lines = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines, ["add-start", "add-end", "base"]);
    let _ = fs::remove_dir_all(&dir);
}

/// The runner launches a check with a lane token: the base run it starts
/// gets the same token, and the job dir has none.
#[test]
fn a_base_run_started_by_a_waiting_runner_gets_the_token_its_check_was_launched_with() {
    let dir = temp_dir("base-token");
    seed_repo(&dir);
    let worker = Arc::new(Worker::new(worker_config(&dir, "127.0.0.1:1", RIGHT)).unwrap());
    let clone = worker.config.clones.join("example/widgets");
    let worktree = worker.config.worktrees.join("example/widgets/t-1");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "yard/t-1",
            worktree.to_str().unwrap(),
            "origin/main",
        ],
    );
    // A checkout hook shows the environment the base run's `git worktree
    // add` runs in.
    let hook = clone.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let seen = dir.join("base-hook-env.txt");
    fs::write(&hook, format!("#!/bin/sh\nenv >> {seen:?}\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let script = dir.join("check.sh");
    let text = "echo \"token=$YARD_TOKEN\"\necho 'test widgets::a ... FAILED'\nexit 101\n";
    fs::write(&script, text).unwrap();
    let command = format!("sh {script:?}");
    let mut order = check_order(&worktree);
    order.check = Some(CheckOrder {
        builds: None,
        build_threads: None,
        split: None,
        check: command.clone(),
        check_tests: Some(command),
        base_branch: "main".to_string(),
        check_timeout_ms: 60_000,
        check_env: Vec::new(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        passed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
        phase: None,
        failed_first: Vec::new(),
        compare_base: false,
    });
    order.token = Some(crate::ports::job_runner::LaneToken(
        "yard_lane_w".to_string(),
    ));

    let key = "t-1-check-1000-1";
    grant_lease(&worker.config, 3_600);
    let runner = runner_for(&worker.config);
    runner
        .launch_if(key, &order, None, Instant::now(), || true)
        .unwrap();
    wait_until("the check to end", || {
        worker.config.state.join(key).join("exit").exists()
    });
    runner.ended(key).unwrap();
    let base = worker.config.state.join(format!("{key}-base"));
    wait_until("the base run to end", || base.join("exit").exists());
    for run in [key.to_string(), format!("{key}-base")] {
        let log = fs::read_to_string(worker.config.state.join(run).join("stdout")).unwrap();
        assert!(log.contains("token=yard_lane_w"), "{log}");
        let order = fs::read_to_string(worker.config.state.join(key).join("order.json")).unwrap();
        assert!(!order.contains("yard_lane_w"), "{order}");
    }
    // The base checkout's git ran as the lane too, not with no token.
    let hook_env = String::from_utf8_lossy(&fs::read(&seen).unwrap()).into_owned();
    assert!(
        hook_env
            .lines()
            .any(|line| line == "YARD_TOKEN=yard_lane_w"),
        "{hook_env}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A `yard set` of a model list lands between two jobs of one pass run by
/// the real dispatcher: the job started before it keeps the model its
/// `job.model_picked` recorded, and the next launch picks the new list.
#[test]
fn a_set_model_list_is_the_next_jobs_through_the_dispatcher_and_not_the_running_ones() {
    use crate::ports::job_runner::FreshJobs;
    use crate::service::{Ports, run_pass};
    let lane = Lane::new("set-next", "test -f widget.txt");
    let held = EndsItself {
        jobs: &lane.jobs,
        store: &lane.store,
        ticket: lane.ticket,
        spacing: &lane.spacing,
    };
    let launches = std::cell::Cell::new(0);
    let fresh = crate::settings::fresh(&lane.config, &lane.store, |now, launch| {
        // The second launch of the pass follows a `yard set` made while the
        // first job ran.
        launches.set(launches.get() + 1);
        // A set value re-parses the file's text, which does not carry the
        // paths this lane's config was given after its load.
        let mut now = now.clone();
        now.jobs.briefs = lane.config.jobs.briefs.clone();
        now.harness = lane.config.harness.clone();
        let now = &now;
        let runner = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: lane.shared.workers.clone(),
            host: "lane-host".to_string(),
            policy: crate::cli::live_ports(
                now,
                &yard_binary(),
                Some("example/widgets"),
                &Default::default(),
            )
            .unwrap()
            .jobs,
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        launch(&EndsItself {
            jobs: &runner,
            store: &lane.store,
            ticket: lane.ticket,
            spacing: &lane.spacing,
        });
        true
    });
    let before = std::cell::Cell::new(false);
    let setting = |launch: crate::settings::Launch<'_>| {
        if launches.get() == 1 && !before.replace(true) {
            crate::settings::set(
                &lane.config,
                &lane.store,
                "models.build",
                Some("[\"model-a-large\"]"),
                "flywheel",
                "claude weekly at 9%",
            )
            .unwrap();
        }
        fresh(launch)
    };
    let jobs = FreshJobs {
        held: &held,
        fresh: &setting,
    };
    let ports = Ports {
        store: &lane.store,
        code_host: &lane.code_host,
        jobs: &jobs,
        git: &lane.git,
    };
    let _ = run_pass(ports, &lane.config, &lane.shared, "lane-host", lane.ticket);
    let picked: Vec<String> = lane
        .events()
        .into_iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| event.payload["model"].as_str().unwrap().to_string())
        .collect();
    assert!(picked.len() >= 2, "{:?}", lane.names());
    assert_eq!(picked[0], "model-a", "the first job kept its own");
    assert_eq!(picked[1], "model-a-large", "the next job took the list");
}

#[test]
fn a_ticket_runs_from_claim_to_push_with_its_jobs_and_git_in_the_worker() {
    let lane = Lane::new("e2e", "test -f widget.txt");
    // What follows the push is GitHub's, which this test does not script.
    lane.pass();

    let names = lane.names();
    let through = names.iter().position(|name| name == "push.done");
    let expected = [
        "placed",
        "claim.done",
        "questions.start_head",
        "job.model_picked",
        "wip.saved",
        "questions.done",
        "build.baseline",
        "build.start_state",
        "job.model_picked",
        "wip.saved",
        "build.done",
        "job.started",
        "check.started",
        "wip.saved",
        "check.done",
        // The reviews run before the push: the fake's two reviews find the
        // widget plain, the fix mends it, check runs again, verify closes it.
        "job.model_picked",
        "job.ended",
        "review.done",
        "job.model_picked",
        "job.ended",
        "review.done",
        "job.model_picked",
        "wip.saved",
        "fix.done",
        "check.done",
        "job.model_picked",
        "job.ended",
        "verify.done",
        "push.done",
    ];
    assert_eq!(
        through.map(|end| &names[..=end]),
        Some(&expected.map(String::from)[..]),
        "{names:?}"
    );
    // The worktree is under the worker's root, which yard.toml does not name,
    // and the push reached the remote.
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    assert!(
        worktree.starts_with(lane.dir.join("worker/worktrees")),
        "{worktree:?}"
    );
    assert!(!lane.config.clones.exists() && !lane.config.worktrees.exists());
    let pushed = lane.payload("push.done")["commit"]
        .as_str()
        .unwrap()
        .to_string();
    let remote = lane.dir.join("remote.git");
    let has = |what: &str| {
        crate::testing::command("git")
            .arg("-C")
            .arg(&remote)
            .args(["cat-file", "-e", what])
            .status()
            .unwrap()
            .success()
    };
    assert!(has(&pushed), "the pushed commit is not on the remote");
    // The fake GitHub merges, and the cleanup ran in the worker too: the
    // worktree and the branch are gone and the ticket is tombstoned.
    assert!(
        names.contains(&"after_merge.branch_deleted".to_string()),
        "{names:?}"
    );
    assert!(
        !has("refs/heads/yard/t-1"),
        "the branch is still on the remote"
    );
    assert!(!worktree.exists(), "{worktree:?}");
    assert!(lane.state.join("closed/t-1").exists());
    // The jobs ran in the worker's state dir; yardd holds only copies of
    // their files.
    let ran: Vec<String> = fs::read_dir(&lane.state)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    let check = ran.iter().find(|key| key.contains("-check-"));
    let check = check.unwrap_or_else(|| panic!("{ran:?}"));
    assert!(lane.state.join(check).join("lock").exists());
    let copy = lane.config.jobs.state.join(check);
    assert!(copy.join("stdout").exists());
    assert!(!copy.join("lock").exists());
}

#[test]
fn a_sighting_reopened_ticket_can_reclaim_its_worktree_on_the_same_worker() {
    use crate::store::TicketState;

    let lane = Lane::new("reopened-worktree", "test -f widget.txt");
    lane.pass();
    assert_eq!(
        lane.store.ticket(lane.ticket).unwrap().state,
        TicketState::Closed
    );
    assert!(lane.state.join("closed/t-1").exists());
    let worktree = PathBuf::from(
        lane.payload("claim.done")["worktree"]["path"]
            .as_str()
            .unwrap(),
    );
    assert!(!worktree.exists());
    assert!(
        lane.store
            .reopen_sighted(lane.ticket, "widgets::flaky", lane.ticket)
            .unwrap()
    );
    assert_eq!(
        lane.store.ticket(lane.ticket).unwrap().state,
        TicketState::Open
    );
    lane.store
        .place_ticket(lane.ticket, "fix", "role", "D-1-1", |_| Ok(()))
        .unwrap();
    // Run the conductor's claim, rather than calling the git port directly:
    // the next fix must get a new worktree after the merged close.
    lane.pass();
    let events = lane.events();
    let reopened = events
        .iter()
        .rposition(|event| event.name == "ticket.reopened")
        .unwrap();
    let after = &events[reopened + 1..];
    let claim = after.iter().find(|event| event.name == "claim.done");
    let claim = claim.unwrap_or_else(|| panic!("no new claim: {:?}", lane.names()));
    assert_eq!(
        claim.payload["worktree"]["path"].as_str(),
        worktree.to_str()
    );
    assert!(
        after.iter().any(|event| event.name == "fix.done"),
        "the reopened ticket did not reach its fix: {:?}",
        lane.names()
    );
}

#[test]
fn a_verify_after_a_fix_reads_the_fix_report_from_yardds_copy() {
    let lane = Lane::new("verify", "test -f widget.txt");
    lane.pass();
    let names = lane.names();
    assert!(names.contains(&"verify.done".to_string()), "{names:?}");

    // The fix's report is a file on yardd's side, not the worker's.
    let fixed = lane.payload("fix.done");
    let report = PathBuf::from(fixed["report"].as_str().unwrap());
    assert!(report.starts_with(&lane.config.jobs.state), "{report:?}");
    assert!(!report.starts_with(&lane.state), "{report:?}");
    let text = fs::read_to_string(&report).unwrap();
    assert!(
        text.contains("the fix report says plain is the spec"),
        "{text}"
    );
    // The verify's prompt carries the fix's claims, from its form, not that
    // report's text: this runner's jobs cannot end through the tool, so
    // there are none.
    let worktree = lane.payload("claim.done")["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .unwrap();
    let prompt = fs::read_to_string(worktree.parent().unwrap().join("verify-prompt.md")).unwrap();
    assert!(
        prompt.contains("## Fix report")
            && prompt.contains("(the fix recorded no claims)")
            && !prompt.contains("the fix report says plain is the spec"),
        "{prompt}"
    );
}

#[test]
fn a_park_after_a_failed_check_names_a_file_on_yardds_side_with_the_checks_output() {
    let lane = Lane::new("park", "echo the check said no; false");
    lane.pass();
    let names = lane.names();
    assert!(names.contains(&"check.failed".to_string()), "{names:?}");
    let parked = lane.payload("parked");
    assert_eq!(parked["reason"], "job_failed", "{parked}");
    let logs: Vec<PathBuf> = parked["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|log| PathBuf::from(log.as_str().unwrap()))
        .collect();
    // Match the job key, not the whole path: run under a yard check, the
    // temp dir is itself named for a check job.
    let check = logs.iter().find(|log| {
        log.strip_prefix(&lane.config.jobs.state)
            .is_ok_and(|key| key.to_string_lossy().contains("-check-"))
    });
    let check = check.unwrap_or_else(|| panic!("{logs:?}"));
    assert!(check.starts_with(&lane.config.jobs.state), "{check:?}");
    assert_eq!(check.file_name().unwrap(), "stdout");
    let output = fs::read_to_string(check).unwrap();
    assert!(output.contains("the check said no"), "{output}");
}

/// t-1032: a check that exited, but whose base run cannot be set up, still
/// ends in yardd, and the ticket's pass moves past it: the job is no longer
/// running, `check.failed` is recorded, and the ticket parks with the check's
/// output, as for any failed check. Before the fix the worker only logged
/// the error, yardd was never told, and the pass never got past the check.
#[test]
fn a_check_whose_base_run_cannot_start_ends_and_the_pass_parks_the_ticket() {
    // The check fails a named test and deletes the base's ref in the clone,
    // so the base run that follows its exit cannot be made.
    let check = "echo 'test widgets::a ... FAILED'; \
                 git update-ref -d refs/remotes/origin/main; \
                 git update-ref -d refs/heads/main; exit 101";
    let lane = Lane::open_tests(
        "base-fails",
        check,
        None,
        Some("true"),
        FAKE_CLAUDE,
        false,
        None,
    );
    lane.pass();
    let names = lane.names();
    assert!(names.contains(&"check.failed".to_string()), "{names:?}");
    assert!(!names.contains(&"check.done".to_string()), "{names:?}");
    let parked = lane.payload("parked");
    assert_eq!(parked["reason"], "job_failed", "{parked}");
    // No job of the ticket is left running in yardd's store.
    let open = lane.store.unfinished_jobs(lane.ticket).unwrap();
    assert!(open.is_empty(), "{open:?}");
    // The park names the check's output, which holds the diagnostic.
    let log = parked["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|log| PathBuf::from(log.as_str().unwrap()))
        .find(|log| {
            log.strip_prefix(&lane.config.jobs.state)
                .is_ok_and(|key| key.to_string_lossy().contains("-check-"))
        })
        .unwrap_or_else(|| panic!("{parked}"));
    let output = fs::read_to_string(&log).unwrap();
    assert!(output.contains("waiting on it after failed"), "{output}");
    // And the worker holds no base-wait file for it.
    let waiting = fs::read_dir(&lane.state)
        .unwrap()
        .flatten()
        .filter(|job| job.path().join("base-wait").exists())
        .count();
    assert_eq!(waiting, 0);
}

/// A worker's check whose first failure passes the rerun, which fails a test
/// the first run passed: `check.failed` names the rerun's test, and its log
/// is yardd's copy of the rerun's, which says that test failed (t-1386).
#[test]
fn a_check_failed_by_its_rerun_alone_records_the_reruns_log_on_yardds_side() {
    let ran = crate::testing::temp_path("rerun-log-ran");
    let _ = fs::remove_file(&ran);
    // The rerun passes `a` and fails `b`; the base run after it passes.
    let tests = format!(
        "if [ -e '{ran}' ]; then echo 'test widgets::b ... ok'; exit 0; fi; touch '{ran}'; \
         echo 'test widgets::a ... ok'; echo 'test widgets::b ... FAILED'; exit 101; :",
        ran = ran.display()
    );
    let lane = Lane::open_tests(
        "rerun-log",
        "echo 'test widgets::b ... ok'; echo 'test widgets::a ... FAILED'; exit 101",
        None,
        Some(&tests),
        FAKE_CLAUDE,
        false,
        None,
    );
    lane.pass();
    let failed = lane.payload("check.failed");
    assert_eq!(
        failed["tests"],
        serde_json::json!(["widgets::b"]),
        "{failed}"
    );
    let log = PathBuf::from(failed["log"].as_str().unwrap());
    assert!(log.starts_with(&lane.config.jobs.state), "{log:?}");
    assert!(log.ends_with("rerun/stdout"), "{log:?}");
    let output = fs::read_to_string(&log).unwrap();
    assert!(output.contains("test widgets::b ... FAILED"), "{output}");
    let _ = fs::remove_file(&ran);
}

/// The same check when its base run cannot start: the end the worker reports
/// for it names the rerun's log too, with the error added there (t-1386).
#[test]
fn a_check_failed_by_its_rerun_whose_base_run_cannot_start_keeps_the_reruns_log() {
    let lane = Lane::open_tests(
        "rerun-log-no-base",
        "echo 'test widgets::b ... ok'; echo 'test widgets::a ... FAILED'; exit 101",
        None,
        Some(
            "echo 'test widgets::a ... ok'; echo 'test widgets::b ... FAILED'; \
             git update-ref -d refs/remotes/origin/main; \
             git update-ref -d refs/heads/main; exit 101; :",
        ),
        FAKE_CLAUDE,
        false,
        None,
    );
    lane.pass();
    let failed = lane.payload("check.failed");
    assert_eq!(
        failed["tests"],
        serde_json::json!(["widgets::b"]),
        "{failed}"
    );
    let log = PathBuf::from(failed["log"].as_str().unwrap());
    assert!(log.ends_with("rerun/stdout"), "{log:?}");
    let output = fs::read_to_string(&log).unwrap();
    assert!(output.contains("test widgets::b ... FAILED"), "{output}");
    assert!(output.contains("waiting on it after failed"), "{output}");
}
