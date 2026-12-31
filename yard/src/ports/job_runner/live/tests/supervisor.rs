//! The job supervisor: one per job, what a dead one leaves, a lost job's
//! end, and stopping a job.

use super::*;

/// A second supervisor for a job dir another one holds exits at once.
fn second_supervisor_is_refused(setup: &Setup, key: &str) {
    let dir = setup.root.join("state").join(key);
    let marker = setup.root.join("second-ran");
    let status = crate::testing::command(yard_binary())
        .args(["supervise", "--dir"])
        .arg(&dir)
        .args(["--", "/bin/sh", "-c"])
        .arg(format!(": > {}", marker.display()))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(super::super::supervise::LOCKED));
    assert!(!marker.exists());
}

/// Finding 1: the runner dies after `delegate run` started a job and before
/// its id is recorded. A retry finds the job by its key and starts no second.
#[test]
fn a_runner_dying_before_the_job_id_is_recorded_does_not_start_a_second_job() {
    let setup = Setup::new("id-crash");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let job = setup
        .runner()
        .start(key, &setup.spec(JobKind::Build))
        .unwrap();
    // `delegate run` has begun and printed no id; the runner that started it
    // is gone.
    wait_for_file(&setup.bin("run-started"));
    assert!(!setup.root.join(format!("state/{key}/exit")).exists());

    let runner = setup.runner();
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(runner.start(key, &setup.spec(JobKind::Build)).unwrap(), job);
    second_supervisor_is_refused(&setup, key);
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);

    fs::write(setup.bin("release"), "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// Findings 2 and 4: the runner dies after the check was spawned and before
/// anything of it was recorded. A retry starts no second check, and a new
/// runner reports the check's success from the exit file.
#[test]
fn a_check_whose_runner_died_runs_once_and_its_success_is_recovered() {
    let setup = Setup::new("check-recover");
    let mut config = setup.config();
    let (started, ready) = (setup.root.join("started"), setup.root.join("ready"));
    let release = setup.root.join("release");
    config.check = format!(
        "echo x >> {}; : > {}; while [ ! -f {} ] && [ -d {} ]; do sleep 0.01; done",
        started.display(),
        ready.display(),
        release.display(),
        setup.root.display()
    );
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config.clone())
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    wait_for_file(&ready);

    let runner = LiveJobRunner::new(config);
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(runner.start(key, &setup.spec(JobKind::Check)).unwrap(), job);
    second_supervisor_is_refused(&setup, key);
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
    assert!(temp_dir(&setup.root.join("tmp"), key).exists());

    fs::write(&release, "").unwrap();
    let runner = setup.runner();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "0");
    assert_eq!(fs::read_to_string(&started).unwrap(), "x\n");
    assert!(!temp_dir(&setup.root.join("tmp"), key).exists());
}

/// Finding 3: with no runner waiting, the supervisor still kills a check
/// that outlasts its timeout and removes its temp dir.
#[test]
fn a_check_times_out_and_its_temp_dir_goes_with_no_runner_waiting() {
    let setup = Setup::new("check-timeout-alone");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_timeout = Duration::from_millis(200);
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config)
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    // The runner is gone at once; nothing waits on the job.
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);
    assert_eq!(fs::read_to_string(&exit).unwrap(), "timeout");
    assert!(!temp_dir(&setup.root.join("tmp"), key).exists());
    let runner = setup.runner();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
}

/// `wait_gone` blocks while the process runs and returns once it ends.
#[test]
fn wait_gone_returns_only_once_the_process_has_ended() {
    let mut child = crate::testing::command("/bin/sh")
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(!super::super::wait_gone(pid, Duration::from_millis(50)).unwrap());

    drop(child.stdin.take());
    assert!(super::super::wait_gone(pid, wait::bound()).unwrap());
    child.wait().unwrap();
    assert!(super::super::wait_gone(pid, wait::bound()).unwrap());
}

/// A supervisor killed before it recorded an exit leaves a failed job, and
/// `delegate run`, which it started, does not outlive the recovery.
#[test]
fn a_job_whose_supervisor_died_without_an_exit_is_lost() {
    let setup = Setup::new("supervisor-killed");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let run = fs::read_to_string(setup.bin("run-started")).unwrap();
    kill_supervisor(&setup, key);
    assert!(running(&run));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert!(!running(&run));
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "lost");
    assert_eq!(runner.start(key, &setup.spec(JobKind::Build)).unwrap(), job);
    assert_eq!(setup.runs(), 1);
    // D-883-1: its result says it was lost, so yardd counts no failure.
    assert!(runner.recorded_lost(&job));
}

/// D-883-1: a job with no `exit` file whose supervisor still runs has not
/// finished: the wait gives nothing yet and `find` still gives its handle,
/// so yardd's pass waits and does not take it as lost.
#[test]
fn a_job_with_no_exit_while_its_supervisor_runs_is_not_finished() {
    let setup = Setup::new("no-exit-running");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    assert!(!setup.job_dir(key).join("exit").exists());
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
    assert_eq!(runner.find(key).unwrap(), Some(job));
    runner.stop(key).unwrap();
}

/// t-456: a job whose supervisor died before it wrote `record.json` takes
/// its usage from the usage lines of its session log, priced at its model,
/// and is recorded under its order's harness. That each runner writes such
/// lines from its recorded stream is `tests/job_cost.rs`.
#[test]
fn a_lost_job_takes_its_usage_from_its_session_log() {
    for (name, model, expected) in [
        ("claude", "claude-sonnet-5-5", 3.4),
        ("fiber", "fiber/codex/gpt-6.1-terra", 1.6),
        ("fiber", "fiber/opencode-go/glm-5.3-flash", 0.26),
    ] {
        let setup = Setup::new("lost-usage");
        setup.record("DONE", "Done.");
        fs::write(setup.bin("hold"), "").unwrap();
        let key = "t-3-build-1-1";
        let runner = setup.runner();
        let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
        wait_for_file(&setup.bin("run-started"));
        kill_supervisor(&setup, key);
        // The order as yardd would write it for a priced model on `name`.
        let dir = setup.job_dir(key);
        let mut order: Order =
            serde_json::from_str(&fs::read_to_string(dir.join(ORDER)).unwrap()).unwrap();
        let picked = order.harness.as_mut().unwrap();
        picked.name = name.to_string();
        picked.model = model.to_string();
        fs::write(dir.join(ORDER), serde_json::to_string(&order).unwrap()).unwrap();
        let line = |input, output| {
            serde_json::json!({"kind": "usage", "at": 1, "input": input, "output": output,
            "cache_read": 1_000_000, "cache_write": 0})
            .to_string()
        };
        fs::write(
            dir.join(builtin::EVENTS),
            format!("{}\n{}\n", line(400_000, 50_000), line(600_000, 50_000)),
        )
        .unwrap();

        assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
        let result = runner.result(&job).unwrap();
        assert_eq!(result.tokens, Some(1_100_000), "{name}");
        let usage = result.usage;
        assert_eq!(usage.harness.as_deref(), Some(name));
        assert_eq!(
            (
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens
            ),
            (Some(1_000_000), Some(100_000), Some(2_000_000))
        );
        if name == "claude" {
            assert_eq!(usage.cost_usd, Some(3.4), "{name}");
        }
        assert!((usage.cost_usd.unwrap() - expected).abs() < 1e-9, "{model}");
        assert_eq!(usage.cost_source(), "estimated");
    }
}

/// t-456: a job that reported no usage has no cost, says so, and still
/// names the runner its order picked.
#[test]
fn a_lost_job_with_no_usage_names_its_runner_and_no_cost() {
    let setup = Setup::new("lost-no-usage");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let _ = fs::remove_file(setup.job_dir(key).join(builtin::EVENTS));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let usage = runner.result(&job).unwrap().usage;
    assert_eq!(usage.harness.as_deref(), Some("claude"));
    assert_eq!(usage.cost_usd, None);
    assert_eq!(usage.cost_source(), "none");
}

/// A model job's supervisor killed before it removed the token file: while
/// the file cannot be removed the job is not recorded ended and is not an
/// error either, only still running; a wait already blocked on it retries
/// the removal by itself, and once it works the job is `lost` and the file
/// is gone.
#[test]
fn a_lost_job_whose_token_file_cannot_be_removed_is_not_recorded_ended() {
    let setup = Setup::new("lost-token-held");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    let ready_token = dir.join("ready-token");
    fs::write(&ready_token, "yard_lane_left").unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(300)).unwrap(),
        None
    );
    assert!(!dir.join("exit").exists());

    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| runner.wait(&job));
        let failed = super::super::builtin::failed_removals(&dir);
        wait_until("a retried removal", || {
            super::super::builtin::failed_removals(&dir) > failed
        });
        // Swap the blocker for the file in one operation: the waiter must
        // never observe a missing token before the file has been installed.
        use std::os::unix::ffi::OsStrExt;
        let token_path = std::ffi::CString::new(token.as_os_str().as_bytes()).unwrap();
        let ready_path = std::ffi::CString::new(ready_token.as_os_str().as_bytes()).unwrap();
        // SAFETY: both paths are valid, NUL-terminated strings for this call.
        let result = unsafe {
            #[cfg(target_os = "macos")]
            {
                libc::renamex_np(token_path.as_ptr(), ready_path.as_ptr(), libc::RENAME_SWAP)
            }
            #[cfg(target_os = "linux")]
            {
                libc::renameat2(
                    libc::AT_FDCWD,
                    token_path.as_ptr(),
                    libc::AT_FDCWD,
                    ready_path.as_ptr(),
                    libc::RENAME_EXCHANGE,
                )
            }
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            // Let the scoped waiter finish even if the exchange failed.
            fs::remove_dir_all(&token).unwrap();
            panic!("could not exchange token and blocker: {error}");
        }
        assert_eq!(waiting.join().unwrap().unwrap(), JobState::Failed);
    });
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    assert!(!token.exists());
}

/// Once a supervisor is found dead, a token file that cannot be removed is
/// tried again at every poll, not once a [`super::super::LIVENESS`]: only the
/// probe of the supervisor is throttled.
#[test]
fn a_dead_supervisors_token_removal_is_retried_every_poll() {
    let setup = Setup::new("lost-token-polls");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();

    // No clock: the wait runs until the removal has failed `RETRIES` more
    // times, and counts its own asks of the host. A removal tried once a
    // [`super::super::LIVENESS`] would follow an ask each time, so its asks would
    // reach the removals; tried at every poll, only the first poll asks.
    const RETRIES: u64 = 6;
    let first = super::super::builtin::failed_removals(&dir);
    let (state, asks) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let before = super::super::ALIVE_ASKS.with(|asks| asks.get());
            let state = runner.wait(&job);
            (
                state,
                super::super::ALIVE_ASKS.with(|asks| asks.get()) - before,
            )
        });
        wait_until("the removal retried", || {
            super::super::builtin::failed_removals(&dir) >= first + RETRIES
        });
        // Let the wait end: the removal works once the directory is gone.
        fs::remove_dir_all(&token).unwrap();
        fs::write(&token, "yard_lane_left").unwrap();
        waiting.join().unwrap()
    });
    assert_eq!(state.unwrap(), JobState::Failed);
    let tries = super::super::builtin::failed_removals(&dir) - first;
    assert!(
        (asks as u64) < tries,
        "{asks} liveness asks for {tries} removals"
    );
}

/// A token file the supervisor could not remove when its run ended holds
/// the job: each wait tries the removal again and reads the job as still
/// running, not as an error, and the job is taken as ended, with the end the
/// supervisor recorded, only once the file is gone.
#[test]
fn a_token_file_left_at_the_end_is_removed_on_a_later_wait_before_the_job_ends() {
    let setup = Setup::new("token-retry");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    fs::write(setup.bin("release"), "").unwrap();
    wait_for_file(&dir.join("exit"));

    for _ in 0..2 {
        let failed = super::super::builtin::failed_removals(&dir);
        assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
        assert!(super::super::builtin::failed_removals(&dir) > failed);
    }

    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(!token.exists());
}

/// Finding 2: the supervisor of a check is killed mid-check. Recovery kills
/// the check's whole process group, a background child too, before it
/// reports the job failed, and removes the temp dir.
#[test]
fn a_check_whose_supervisor_died_is_killed_before_it_is_reported_failed() {
    let setup = Setup::new("check-supervisor-killed");
    let mut config = setup.config();
    let pids = setup.root.join("pids");
    config.check = format!(
        "sleep 300 & echo \"$$ $!\" > {pids}.tmp && mv {pids}.tmp {pids}; wait",
        pids = pids.display()
    );
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    wait_for_file(&pids);
    let pids = fs::read_to_string(&pids).unwrap();
    let pids: Vec<&str> = pids.split_whitespace().collect();
    kill_supervisor(&setup, key);
    assert!(pids.iter().all(|pid| running(pid)));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    for pid in &pids {
        assert!(!running(pid), "{pid} still runs");
    }
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "lost");
    assert!(!temp_dir(&setup.root.join("tmp"), key).exists());
}

/// Round 4: the supervisor is killed right after it spawns the check, before
/// anything else about the check could be recorded. It was not started by
/// `command`, so it also takes its own session first. Recovery stops what is
/// left in that session, by the pid in `lock` alone, and reports failure.
#[cfg(debug_assertions)]
#[test]
fn a_supervisor_killed_right_after_the_spawn_leaves_nothing_running() {
    use std::os::unix::process::ExitStatusExt;

    let setup = Setup::new("killed-after-spawn");
    let key = "t-3-check-1-1";
    let dir = setup.root.join("state").join(key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "check").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    let status = crate::testing::command(yard_binary())
        .args(["supervise", "--dir"])
        .arg(&dir)
        .args(["--", "/bin/sh", "-c", "sleep 300"])
        .env(super::super::supervise::DIE_AFTER_SPAWN, "1")
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9));

    let lock = fs::read_to_string(dir.join("lock")).unwrap();
    let sid: i32 = lock.split(' ').next().unwrap().parse().unwrap();
    let in_session = || session_members(sid).unwrap();
    assert!(!in_session().is_empty(), "the check should still run");

    let runner = setup.runner();
    let job = JobHandle(key.to_string());
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(in_session(), Vec::<i32>::new());
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    // The result carries it, so the conductor reruns the check.
    let JobOutput::Check { exit, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check's output");
    };
    assert_eq!(exit, "lost");
}

/// Finding 3: a job dir that already exists keeps its inputs. A start with
/// another spec, here after a runner died between writing the inputs and
/// launching the supervisor, only reads them.
#[test]
fn an_existing_job_dirs_inputs_are_never_rewritten() {
    let setup = Setup::new("inputs-kept");
    setup.record("DONE", "Checked it.");
    let key = "t-3-verify-1-1";
    let runner = setup.runner();
    runner
        .write_inputs(key, &setup.spec(JobKind::Verify))
        .unwrap();
    let dir = setup.root.join("state").join(key);
    let prompt = fs::read_to_string(dir.join("prompt.md")).unwrap();

    let mut other = setup.spec(JobKind::Verify);
    other.findings[0].id = FindingId(8);
    other.brief = "Something else.".to_string();
    let job = runner.start(key, &other).unwrap();
    assert_eq!(fs::read_to_string(dir.join("findings")).unwrap(), "[7]");
    assert_eq!(fs::read_to_string(dir.join("prompt.md")).unwrap(), prompt);
    assert_eq!(fs::read_to_string(dir.join("kind")).unwrap(), "verify");
    // The job runs with the inputs first written.
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    // No temp dir is left beside the job dirs.
    let left: Vec<_> = fs::read_dir(setup.root.join("state")).unwrap().collect();
    assert_eq!(left.len(), 1);
}

/// Finding 3: a supervisor started on a job dir without its inputs refuses
/// to run, and takes no lock.
#[test]
fn a_supervisor_refuses_a_job_dir_without_its_inputs() {
    let setup = Setup::new("inputs-missing");
    let dir = setup.root.join("state/t-3-build-1-1");
    let marker = setup.root.join("ran");
    for inputs in [
        &[][..],
        &["kind", "findings"][..],
        &["kind", "prompt.md"][..],
    ] {
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for name in inputs {
            let text = if *name == "kind" { "build" } else { "[]" };
            fs::write(dir.join(name), text).unwrap();
        }
        let status = crate::testing::command(yard_binary())
            .args(["supervise", "--dir"])
            .arg(&dir)
            .args(["--", "/bin/sh", "-c"])
            .arg(format!(": > {}", marker.display()))
            .status()
            .unwrap();
        assert_eq!(
            status.code(),
            Some(super::super::supervise::BROKEN),
            "{inputs:?}"
        );
        assert!(!marker.exists());
        assert!(!dir.join("lock").exists());
    }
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
    assert!(!temp_dir(&setup.root.join("tmp"), key).exists());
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

/// A runner that ends a dead supervisor's check names the cgroup it could
/// not remove in the check's log.
#[test]
fn a_recovered_check_logs_a_cgroup_it_could_not_remove() {
    let setup = Setup::new("kept-cgroup");
    let key = "t-3-check-1-1";
    let dir = setup.root.join("state").join(key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "check").unwrap();
    let base = setup.root.join("cg");
    fs::create_dir_all(&base).unwrap();
    super::super::CheckCgroup::fake(&base, dir.as_os_str());
    // A file in it, so it cannot be removed.
    for made in fs::read_dir(&base).unwrap() {
        fs::write(made.unwrap().path().join("kept"), "").unwrap();
    }

    // No supervisor holds the job, as when one died and left no session.
    setup.runner().end(key, "", "lost", "lost").unwrap();

    let log = fs::read_to_string(dir.join("stdout")).unwrap();
    assert!(log.contains("could not remove the cgroups"), "{log:?}");
    let kept = fs::read_dir(&base).unwrap().next().unwrap().unwrap().path();
    assert!(log.contains(kept.to_str().unwrap()), "{log:?}");
}
