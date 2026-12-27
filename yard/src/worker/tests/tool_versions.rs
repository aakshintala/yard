//! Installing, keeping and removing tools versions, and the token files of ended jobs.

use super::*;

/// A new job whose `current` version directory has gone gets it installed
/// again, or fails naming the version; it never starts on a dangling link.
#[test]
fn a_new_job_whose_current_version_is_gone_gets_it_again_or_fails_naming_it() {
    let dir = temp_dir("tools-current-gone");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());

    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let again = launched(&mut yardd, 1, "t-1-check-1000-1", pinned_check(&lane, "a"));
    assert_eq!(version_of(&again), v1);
    assert!(tools.has(&v1), "the version was not installed again");
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1"]);

    // `current` names v1 as it was named with a `delegate` hash: that
    // version cannot be made again.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let deploys = worker.config.tools.as_ref().unwrap().join(".deploys/1");
    delegate_named(&deploys, &v1);
    match launched(&mut yardd, 2, "t-1-check-1000-2", pinned_check(&lane, "b")) {
        Message::Error { error, .. } => {
            assert!(error.message.contains(&v1), "{error:?}");
            assert!(error.message.contains(TOOLS_GONE_AGAIN), "{error:?}");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !worker.config.state.join("t-1-check-1000-2").exists(),
        "no job dir with a dangling link"
    );
    yardd.drop_connection();
}

/// A job dir that exists (a launch made again) and a job that runs both
/// name a version: when it is gone it is installed again.
#[test]
fn a_version_a_job_dir_names_is_installed_again_when_it_is_gone() {
    let dir = temp_dir("tools-dir-gone");
    let shas = tools_repo(&dir, &[("one", "s"), ("two", "s"), ("three", "s")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    // `current` has moved on, so it cannot stand in for the job's version.
    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    assert_ne!(v1, v2);

    // The launch comes again, as after a reconnect, with the version gone.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let again = launched(&mut yardd, 2, key, pinned_check(&lane, "a"));
    assert!(matches!(again, Message::Started { .. }), "{again:?}");
    assert!(
        tools.has(&v1),
        "a job dir's version was not installed again"
    );

    // A deploy's GC does the same for a running job.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    version_of(&deploy(&mut yardd, &shas[2], 3));
    assert!(
        tools.has(&v1),
        "a running job's version was not installed again"
    );
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &[key]);
    yardd.drop_connection();
}

/// When the last job on an old version ends, with no deploy after it, the
/// version goes.
#[test]
fn a_version_goes_when_the_last_job_on_it_ends() {
    let dir = temp_dir("tools-gc-at-end");
    let shas = tools_repo(
        &dir,
        &[("1", "s"), ("2", "s"), ("3", "s"), ("4", "s"), ("5", "s")],
    );
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    for (n, sha) in shas.iter().enumerate().skip(1) {
        version_of(&deploy(&mut yardd, sha, n as u64 + 1));
    }
    assert!(tools.has(&v1), "a version a job runs is kept");

    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &[key]);
    wait_until("the version to go with its last job", || !tools.has(&v1));
    assert_eq!(tools.versions().len(), 3);
    yardd.drop_connection();
}

/// A check's base run goes on after its check's shell has ended and runs
/// through the check's link: the runner lists it on the check's version, so
/// the GC does not remove that version under it.
#[test]
fn a_base_run_counts_as_a_job_on_its_checks_version() {
    let dir = temp_dir("tools-base-job");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let state = &runner.config.state;
    let check = state.join("t-1-check-1000-1");
    fs::create_dir_all(&check).unwrap();
    std::os::unix::fs::symlink(dir.join("tools/v1"), check.join("tools")).unwrap();
    // The check's shell has ended; its base run has begun.
    fs::write(check.join("exit"), "1").unwrap();
    fs::write(check.join("lock"), "1").unwrap();
    let base = state.join("t-1-check-1000-1-base");
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("lock"), "1").unwrap();
    let jobs = runner.jobs();
    let entry = |key: &str| jobs.iter().find(|job| job.key == key).unwrap();
    assert_eq!(entry("t-1-check-1000-1").state, JobDirState::Ended);
    let base = entry("t-1-check-1000-1-base");
    assert_eq!(base.state, JobDirState::Running);
    assert_eq!(base.tools.as_deref(), Some("v1"));
}

/// A model job on a host whose `worker.toml` has no `[skills]` reads its
/// harness's live skills dir: its record says so. A check has no harness, and
/// a host that lists its harnesses names only the ones with no variable.
#[test]
fn a_host_with_no_skills_table_reports_its_model_jobs_skills_unpinned() {
    let dir = temp_dir("tools-skills-unpinned");
    let state = |config: &WorkerConfig, key: &str, kind: &str| {
        let job = config.state.join(key);
        fs::create_dir_all(&job).unwrap();
        fs::write(job.join("kind"), kind).unwrap();
        std::os::unix::fs::symlink(dir.join("tools/v1"), job.join("tools")).unwrap();
    };
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    state(&config, "t-1-build-1000-1", "build");
    state(&config, "t-1-check-1000-1", "check");
    let unpinned = |config: &WorkerConfig, key: &str| {
        runner::Runner::new(config.clone())
            .job_tools(key)
            .unwrap()
            .unpinned
    };
    assert_eq!(
        unpinned(&config, "t-1-build-1000-1"),
        [runner::NO_SKILLS_TABLE]
    );
    assert!(unpinned(&config, "t-1-check-1000-1").is_empty());
    config
        .skills
        .insert("one".to_string(), "ONE_DIR".to_string());
    config.skills.insert("two".to_string(), String::new());
    assert_eq!(unpinned(&config, "t-1-build-1000-1"), ["two"]);
}

/// A model job whose `exit` is written has ended, whatever its lock says:
/// its supervisor held the harness itself and holds nothing after. The
/// worker's `fail` leaves it as it ended.
#[test]
fn a_model_job_with_its_exit_written_has_ended_and_fail_leaves_it() {
    use crate::ports::job_runner::live::process_start;
    let dir = temp_dir("tools-fail-model-ended");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let state = &runner.config.state;
    let at = state.join("t-1-build-1000-1");
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("exit"), "0").unwrap();
    let me = std::process::id();
    fs::write(
        at.join("lock"),
        format!("{me} {}", process_start(me).unwrap()),
    )
    .unwrap();
    let entry = runner
        .jobs()
        .into_iter()
        .find(|j| j.key == "t-1-build-1000-1")
        .unwrap();
    assert_eq!(entry.state, JobDirState::Ended);
    let note = "tools version v1 is gone and could not be installed again";
    runner.fail("t-1-build-1000-1", note).unwrap();
    assert!(!at.join("timeout").exists());
    assert!(!at.join("stderr").exists());
}

/// A running model job the worker fails, because its tools version is gone,
/// has the reason in the log its result is read from as soon as its end can
/// be seen: the stop lets the job's own watcher read the end and send
/// `ended`, and the worker keeps that first result.
#[test]
fn a_failed_model_job_names_its_reason_before_its_stop_lets_its_end_be_read() {
    use crate::ports::job_runner::live::process_start;
    use std::io::{BufRead, Write};
    let dir = temp_dir("tools-fail-model-order");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    // The job's `ctl` socket must fit a socket address, which a check's
    // deep temp dir does not, so its state is a short dir under /tmp.
    struct Short(PathBuf);
    impl Drop for Short {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let short = Short(PathBuf::from(format!("/tmp/yfo-{}", std::process::id())));
    let _ = fs::remove_dir_all(&short.0);
    config.state = short.0.join("s");
    let runner = Arc::new(runner::Runner::new(config));
    let key = "t-1-build-1000-1";
    let at = runner.config.state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("findings"), "[]").unwrap();
    let me = std::process::id();
    fs::write(
        at.join("lock"),
        format!("{me} {}", process_start(me).unwrap()),
    )
    .unwrap();
    // The job's supervisor: asked to stop, it stops its harness and writes
    // `exit`, and the watcher reads the end before the stop returns.
    let ctl =
        std::os::unix::net::UnixListener::bind(at.join(crate::ports::job_runner::builtin::CTL))
            .unwrap();
    let supervisor = std::thread::spawn({
        let (runner, at) = (runner.clone(), at.clone());
        move || {
            let (stream, _) = ctl.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "stop");
            fs::write(at.join("exit"), "0").unwrap();
            let ended = runner.ended(key).unwrap().expect("the job has ended");
            let log = fs::read_to_string(at.join(&ended.log)).unwrap_or_default();
            writeln!(&stream, "stopping").unwrap();
            log
        }
    });
    let note = "tools version v1 is gone and could not be installed again";
    runner.fail(key, note).unwrap();
    let log = supervisor.join().unwrap();
    assert!(
        log.contains(note),
        "the end was read without the reason: {log:?}"
    );
}

/// A model job dir with its `exit` written and a token file that cannot be
/// removed: `token` is a dir holding a file. `release` puts a plain token
/// file in its place, which can be.
fn ended_with_held_token(state: &Path, key: &str) -> (PathBuf, impl Fn()) {
    let at = state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("exit"), "0").unwrap();
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    let release = move || {
        fs::remove_dir_all(&token).unwrap();
        fs::write(&token, "yard_lane_left").unwrap();
    };
    (at, release)
}

/// Worker discovery does not list a job ended while its token file is left:
/// each look tries the removal again, and the job is `ended` once it works.
#[test]
fn a_job_with_its_token_file_left_is_not_listed_ended_until_it_is_removed() {
    let dir = temp_dir("token-held-discovery");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&runner.config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let listed = || {
        runner
            .jobs()
            .into_iter()
            .find(|j| j.key == key)
            .unwrap()
            .state
    };
    for _ in 0..2 {
        assert_eq!(runner::dir_state(&at), JobDirState::Running);
        assert_eq!(listed(), JobDirState::Running);
    }
    release();
    assert_eq!(listed(), JobDirState::Ended);
    assert!(!token.exists());
    let _ = fs::remove_dir_all(&dir);
}

/// The worker's `fail` on an ended job whose token file cannot be removed
/// is an error naming the file, and leaves the job as it ended; a later
/// `fail` removes it.
#[test]
fn fail_on_an_ended_job_retries_its_token_file_removal() {
    let dir = temp_dir("token-held-fail");
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&runner.config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let note = "the worker gave up on it";
    for _ in 0..2 {
        let Err(error) = runner.fail(key, note) else {
            panic!("fail removed a token file it could not")
        };
        let error = error.to_string();
        assert!(error.contains(&token.display().to_string()), "{error}");
    }
    release();
    runner.fail(key, note).unwrap();
    assert!(!token.exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");
    assert!(!at.join("timeout").exists());
    assert!(!at.join("stderr").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that starts with an ended job whose token file was left waits
/// on it, and keeps trying the removal until it works.
#[test]
fn a_runner_started_after_a_job_left_its_token_file_removes_it() {
    let dir = temp_dir("token-held-restart");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let _runner = runner_for(&config);
    // The runner's own listing is the first failed removal; the wait on the
    // job is the second, and its retry the third.
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 3
    });
    assert!(token.join("held").exists());
    release();
    wait_until("the token file's removal", || !token.exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");
    let _ = fs::remove_dir_all(&dir);
}

/// While a job's token file cannot be removed the runner answers a `result`
/// with no end, not an error, so the conductor's wait goes on; and when
/// another consumer removes the file first, the runner's wait still sends
/// `finished` at once, not at the conductor's next poll.
#[test]
fn a_job_holding_its_token_file_has_no_result_yet_and_finishes_when_another_consumer_removes_it() {
    let dir = temp_dir("token-held-result");
    let key = "t-1-build-1000-1";
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        let _ = ended_with_held_token(&worker.config.state, key);
    });
    let at = worker.config.state.join(key);
    let runner = runner_for(&worker.config);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 3
    });
    assert!(runner.ended(key).unwrap().is_none());
    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    // The listing a worker makes is the other consumer.
    assert_eq!(runner::dir_state(&at), JobDirState::Ended);
    yardd.until("the job's end", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });
    assert!(!token.exists());
    assert!(runner.ended(key).unwrap().is_some());
    yardd.drop_connection();
}

/// The same end, with the worker not yet the live connection when the runner
/// reports it (the window `connected_with` leaves on a loaded host, held open
/// here with `stop_hold`): yardd was told at `register` that the job was
/// running, so its `finished` must still reach yardd.
#[test]
fn a_job_that_ends_while_its_worker_is_still_registering_is_still_finished_to_yardd() {
    let dir = temp_dir("token-held-registering");
    let key = "t-1-build-1000-1";
    let (hold, held) = std::sync::mpsc::channel();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        *worker.stop_hold.lock().unwrap() = Some(held);
        let _ = ended_with_held_token(&worker.config.state, key);
    });
    let at = worker.config.state.join(key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 3
    });
    fs::remove_dir_all(&token).unwrap();
    assert_eq!(runner::dir_state(&at), JobDirState::Ended);
    wait_until("the runner's end to reach the worker", || {
        worker.lock_finished().keys.contains_key(key)
    });
    // The worker becomes the live connection; its first `capacity` follows.
    hold.send(()).unwrap();
    let finished_first = yardd.until(
        "the job's end or the worker's capacity",
        |line| match line {
            Message::Finished { key: got, .. } if got == key => Some(true),
            Message::Capacity { .. } => Some(false),
            _ => None,
        },
    );
    assert!(finished_first, "the worker dropped the job's `finished`");
    yardd.drop_connection();
}

/// A runner that starts with a job whose supervisor was killed before it
/// wrote `exit`, and whose token file cannot be removed, does not give the
/// job up: its wait tries again, and once the file goes it records the job
/// `lost` and sends `finished`.
#[test]
fn a_runner_retries_the_token_file_of_a_lost_job_with_no_exit() {
    let dir = temp_dir("token-held-lost");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1000-1";
    let at = config.state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "build").unwrap();
    fs::write(at.join("lock"), format!("{} {NO_START}", dead_pid())).unwrap();
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    assert_eq!(runner::dir_state(&at), JobDirState::Lost);
    let _runner = runner_for(&config);
    // Only the runner's wait removes a lost job's token file: two failures
    // are its first try and its retry.
    wait_until("the runner's retry of the removal", || {
        crate::ports::job_runner::builtin::failed_removals(&at) >= 2
    });
    assert!(!at.join("exit").exists());
    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    wait_until("the lost job's exit", || at.join("exit").exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap().trim(), "lost");
    assert!(!token.exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A job that holds its token file past its `exit` is listed running, so
/// the tools GC at a deploy counts it, and fails it when its version is
/// gone for good: that `fail` cannot remove the file and is an error the
/// worker logs, not a stop of the GC. The next deploy's GC finds the removal
/// works and the job ended, its `exit` as written.
#[test]
fn a_deploys_gc_retries_the_token_file_of_a_job_it_could_not_fail() {
    let dir = temp_dir("tools-gone-token-held");
    let shas = tools_repo(&dir, &[("one", "s1"), ("two", "s2"), ("three", "s3")]);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-build-1000-1";
    let (at, release) = ended_with_held_token(&worker.config.state, key);
    let token = at.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    std::os::unix::fs::symlink(tools.dir(&v1), at.join("tools")).unwrap();
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    delegate_named(&at.join("tools"), &v1);

    // Its listing and then the `fail` the GC sends each fail to remove it.
    deploy(&mut yardd, &shas[1], 2);
    assert!(crate::ports::job_runner::builtin::failed_removals(&at) >= 2);
    assert!(token.join("held").exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");

    release();
    deploy(&mut yardd, &shas[2], 3);
    assert!(!token.exists());
    assert_eq!(fs::read_to_string(at.join("exit")).unwrap(), "0");
    assert!(!at.join("stderr").exists());
    yardd.drop_connection();
}

/// A check whose shell has ended is still being waited on: that wait starts
/// its base run, which runs through the check's link. Between the shell's
/// `exit` and the base run's dir, no entry names the version, so the GC would
/// take it. The check's `base-wait` file holds it on disk, so a runner that
/// restarts in that window, with no thread waiting yet, still counts it, and
/// its `watch_unfinished` waits on the check again.
#[test]
fn a_check_being_waited_on_keeps_its_version_between_its_exit_and_its_base_run() {
    let dir = temp_dir("tools-check-base-window");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let state = &config.state;
    let key = "t-1-check-1000-1";
    let check = state.join(key);
    fs::create_dir_all(&check).unwrap();
    fs::write(check.join("kind"), "check").unwrap();
    std::os::unix::fs::symlink(dir.join("tools/v1"), check.join("tools")).unwrap();
    fs::write(check.join("exit"), "1").unwrap();
    fs::write(check.join("lock"), "1").unwrap();
    fs::write(check.join(crate::ports::job_runner::live::BASE_WAIT), "").unwrap();
    let entry = |runner: &runner::Runner| {
        runner
            .jobs()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap()
    };
    // A runner started after the check's shell ended: nothing waits on the
    // check in memory, and it still counts, on its version.
    let restarted = runner::Runner::new(config.clone());
    assert!(restarted.lock_watching().is_empty());
    let waiting = entry(&restarted);
    assert_eq!(waiting.state, JobDirState::Running);
    assert_eq!(waiting.tools.as_deref(), Some("v1"));
    // The wait is over (the base run started and ended, or none was due):
    // the check has ended, and so does its claim on the version.
    fs::remove_file(check.join(crate::ports::job_runner::live::BASE_WAIT)).unwrap();
    assert_eq!(entry(&restarted).state, JobDirState::Ended);
    // A check from before the file, waited on in memory, still counts.
    restarted.lock_watching().insert(key.to_string());
    assert_eq!(entry(&restarted).state, JobDirState::Running);
}

/// A check launched before the `base-wait` file existed, whose shell ended
/// shortly before the runner started and whose base run has no dir yet, is
/// given the file at start, so it is waited on and keeps its version; one
/// whose exit is old, one that passed and one with a base run are not.
#[test]
fn a_runner_started_in_an_old_checks_base_window_keeps_its_version() {
    use crate::ports::job_runner::live::BASE_WAIT;
    let dir = temp_dir("tools-check-unmarked");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let state = &config.state;
    let make = |key: &str, exit: &str| {
        let check = state.join(key);
        fs::create_dir_all(&check).unwrap();
        fs::write(check.join("kind"), "check").unwrap();
        std::os::unix::fs::symlink(dir.join("tools/v1"), check.join("tools")).unwrap();
        fs::write(check.join("exit"), exit).unwrap();
        fs::write(check.join("lock"), "1").unwrap();
        check
    };
    let fresh = make("t-1-check-1000-1", "1");
    let passed = make("t-1-check-1000-2", "0");
    let based = make("t-1-check-1000-3", "1");
    fs::create_dir_all(state.join("t-1-check-1000-3-base")).unwrap();
    let old = make("t-1-check-1000-4", "1");
    let long_ago = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(old.join("exit"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    let runner = runner::Runner::new(config.clone());
    let state_of = |key: &str| {
        runner
            .jobs()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap()
            .state
    };
    assert_eq!(state_of("t-1-check-1000-1"), JobDirState::Ended);
    runner.adopt_unmarked_checks();
    assert!(fresh.join(BASE_WAIT).exists());
    assert_eq!(state_of("t-1-check-1000-1"), JobDirState::Running);
    for other in [&passed, &based, &old] {
        assert!(!other.join(BASE_WAIT).exists(), "{}", other.display());
    }
}

/// A host set to pin that has no `current` (removed after the worker
/// registered holding one) starts no new job: it waits for a deploy, and
/// the error says which host, as yardd's own check does. It starts no job
/// dir.
#[test]
fn a_new_pinned_job_on_a_host_with_no_current_waits_for_a_deploy() {
    let dir = temp_dir("tools-no-current");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    // `current` is removed; the version directory is still there.
    fs::remove_file(worker.config.tools.as_ref().unwrap().join("current")).unwrap();
    assert!(tools.has(&v1) && tools.current().is_none());

    let key = "t-1-check-1000-1";
    match launched(&mut yardd, 1, key, pinned_check(&lane, "a")) {
        Message::Error { error, .. } => {
            assert_eq!(error.kind, "no_tools", "{error:?}");
            assert!(
                matches!(
                    error.into_port("job_runner"),
                    PortError::NoTools { host } if host == "lane-host"
                ),
                "the wait names the host"
            );
        }
        other => panic!("started unpinned: {other:?}"),
    }
    assert!(!worker.config.state.join(key).exists(), "no job dir");
    yardd.drop_connection();
}

/// A harness the job's order names that `worker.toml`'s `[skills]` leaves out
/// reads its live skills dir: the job's record says so, as it does for one
/// listed with no variable.
#[test]
fn a_harness_left_out_of_the_skills_table_is_recorded_unpinned() {
    let dir = temp_dir("tools-skills-omitted");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-build-1000-1";
    let job = config.state.join(key);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "build").unwrap();
    std::os::unix::fs::symlink(dir.join("tools/v1"), job.join("tools")).unwrap();
    let mut order = check_order(&dir);
    order.kind = JobKind::Build;
    order.harness = Some(crate::ports::job_runner::live::HarnessOrder {
        name: "omitted".to_string(),
        program: "p".to_string(),
        model: "m".to_string(),
        effort: None,
        idle_secs: 1,
        tool_idle_secs: 1,
        session_log: Default::default(),
        carries_env: true,
    });
    fs::write(
        job.join("order.json"),
        serde_json::to_string(&order).unwrap(),
    )
    .unwrap();
    config
        .skills
        .insert("listed".to_string(), "LISTED_DIR".to_string());
    let unpinned = |config: &WorkerConfig| {
        runner::Runner::new(config.clone())
            .job_tools(key)
            .unwrap()
            .unpinned
    };
    assert_eq!(unpinned(&config), ["omitted"]);
    // Listed with a variable: pinned.
    config
        .skills
        .insert("omitted".to_string(), "OMITTED_DIR".to_string());
    assert!(unpinned(&config).is_empty());
    // Listed with none: unpinned, once.
    config.skills.insert("omitted".to_string(), String::new());
    assert_eq!(unpinned(&config), ["omitted"]);
}

/// A launch picking a version holds the gate the GC takes exclusively from
/// its list of jobs to its removals, so a version found unused is not taken
/// by a job started meanwhile.
#[test]
fn a_launch_in_flight_holds_the_gate_the_gc_needs() {
    let dir = temp_dir("tools-gate");
    let shas = tools_repo(&dir, &[("one", "s")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    version_of(&deploy(&mut yardd, &shas[0], 1));
    // The ticket's lock is held, so the launch waits in the runner.
    let held = ticket_lock(&worker.config.state, "t-1").unwrap();
    held.lock().unwrap();
    yardd.send(&Message::Launch {
        id: 1,
        key: "t-1-check-1000-1".to_string(),
        order: Box::new(pinned_check(&lane, "a")),
        token: None,
    });
    wait_until("the launch to hold the gate", || {
        worker.tools_gate.try_write().is_err()
    });
    held.unlock().unwrap();
    yardd.until("the launch's reply", |line| match line {
        Message::Started { id: 1, .. } | Message::Error { id: 1, .. } => Some(()),
        _ => None,
    });
    assert!(worker.tools_gate.try_write().is_ok(), "the gate is let go");
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1"]);
    yardd.drop_connection();
}

/// The tools a job runs with are what its link names, which `yardd` asks
/// for when it found a job it never recorded them of.
#[test]
fn tools_of_names_the_version_a_job_runs_with() {
    let dir = temp_dir("tools-of");
    let shas = tools_repo(&dir, &[("one", "s")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (_worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    launched(&mut yardd, 1, "t-1-check-1000-1", pinned_check(&lane, "a"));
    let mut plain = pinned_check(&lane, "b");
    plain.pin_tools = false;
    launched(&mut yardd, 2, "t-1-check-1000-2", plain);
    let ask = |yardd: &mut FakeYardd, id: u64, key: &str| {
        let call = Message::ToolsOf {
            id,
            key: key.to_string(),
        };
        match yardd.call(call, id) {
            Message::Reply { ok, .. } => ok,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        ask(&mut yardd, 3, "t-1-check-1000-1"),
        serde_json::json!({"version": v1})
    );
    assert_eq!(
        ask(&mut yardd, 4, "t-1-check-1000-2"),
        serde_json::Value::Null
    );
    fs::write(lane.join("a.go"), "").unwrap();
    fs::write(lane.join("b.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1", "t-1-check-1000-2"]);
    yardd.drop_connection();
}

/// A launch tells the worker whether `yardd` has `[tools]`, and a job found
/// again has its tools version asked of the worker that holds it.
#[test]
fn a_launch_says_whether_yardd_has_tools_and_tools_of_asks_the_worker() {
    use crate::ports::job_runner::JobSpec;
    use crate::ports::job_runner::remote::Connection;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    let (pinned, orders) = mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch { id, key, order, .. } => {
                    pinned.send(order.pin_tools).unwrap();
                    Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                Message::ToolsOf { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::json!({"version": "0123456789ab-89abcdef", "unpinned": ["h"]}),
                },
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote-pin");
    let runner = RemoteJobRunner {
        workers: workers.clone(),
        host: "lane-host".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        head: None,
        builds: None,
        token: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: dir.to_path_buf(),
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
        not_harness: Vec::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    runner.start("t-1-check-1000-1", &spec).unwrap();
    assert!(
        !orders.recv().unwrap(),
        "no [tools]: the order pins nothing"
    );
    workers.set_pinning(true);
    runner.start("t-1-check-1000-2", &spec).unwrap();
    assert!(orders.recv().unwrap(), "[tools] set: the order pins");
    let tools = runner.tools(&JobHandle("t-1-check-1000-2".to_string()));
    assert_eq!(
        tools,
        Some(protocol::JobTools {
            version: "0123456789ab-89abcdef".to_string(),
            unpinned: vec!["h".to_string()],
        })
    );
}

/// A tools root that is a link, to a dir the runner's user can write, fails
/// a split worker's start too.
#[test]
fn a_tools_root_that_is_a_link_to_a_writable_dir_fails_a_split_workers_start() {
    let dir = temp_dir("tools-writable-link");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    let real = dir.join("real-tools");
    fs::create_dir_all(&real).unwrap();
    let link = dir.join("tools");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    config.tools = Some(link);
    let worker = Worker::new(config).unwrap();
    worker.pretend_split.store(true, Ordering::SeqCst);
    let worker = Arc::new(worker);
    match worker.run() {
        Err(WorkerError::ToolsWritable(path)) => {
            assert_eq!(path, fs::canonicalize(&real).unwrap());
        }
        other => panic!("{other:?}"),
    }
}
