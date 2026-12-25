//! Leases on supervisors and what a confined runner lets a job read.

use super::*;

#[test]
fn a_supervisor_whose_lease_is_past_starts_nothing_and_exits_lost() {
    let dir = temp_dir("supervise-lease");
    let job = dir.join("job");
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    fs::write(job.join("findings"), "[]").unwrap();
    let lease = dir.join("lease");
    let ran = dir.join("ran");
    let supervise = |lease_ms: i64| {
        fs::write(&lease, lease_ms.to_string()).unwrap();
        let _ = fs::remove_file(job.join("lock"));
        let _ = fs::remove_file(job.join("exit"));
        let status = crate::testing::command(yard_binary())
            .arg("supervise")
            .arg("--dir")
            .arg(&job)
            .arg("--lease")
            .arg(&lease)
            .arg("--merge-stderr")
            .args(["--", "sh", "-c"])
            .arg(format!("touch {ran:?}"))
            .status()
            .unwrap();
        assert!(status.success());
        fs::read_to_string(job.join("exit")).unwrap()
    };
    assert_eq!(supervise(now_ms() - 1).trim(), "lost");
    assert!(!ran.exists(), "the job started past the lease");
    assert_eq!(supervise(now_ms() + 600_000).trim(), "0");
    assert!(ran.exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A passing check with a lease ends without the hold step meant for model
/// jobs: that step would run `<command[0]> watch <first output line>`, here
/// `sh watch job-1`, which runs a `watch` file in the supervisor's folder.
#[test]
fn a_passing_check_with_a_lease_is_not_held_like_a_model_job() {
    let dir = temp_dir("supervise-check-hold");
    let job = dir.join("job");
    let cwd = dir.join("cwd");
    fs::create_dir_all(&job).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    fs::write(job.join("findings"), "[]").unwrap();
    let lease = dir.join("lease");
    // A lease that never ends: this test does not exercise expiry.
    fs::write(&lease, u128::MAX.to_string()).unwrap();
    let ran = dir.join("watch-ran");
    fs::write(cwd.join("watch"), format!("touch {ran:?}\n")).unwrap();
    let status = crate::testing::command(yard_binary())
        .current_dir(&cwd)
        .arg("supervise")
        .arg("--dir")
        .arg(&job)
        .arg("--lease")
        .arg(&lease)
        .arg("--merge-stderr")
        .args(["--", "/bin/sh", "-c", "echo job-1"])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(job.join("exit")).unwrap().trim(), "0");
    assert!(!ran.exists(), "the hold step ran the watch file");
    let _ = fs::remove_dir_all(&dir);
}

/// The worker restarts while a job runs: the job and the runner live on,
/// and the new worker's `find` gets the running job's handle from the
/// runner, which the worker no longer holds anything of.
#[test]
fn a_worker_restarted_mid_job_finds_the_running_job_through_the_runner() {
    let dir = temp_dir("restart-find");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = "while [ ! -f go ]; do sleep 0.05; done".to_string();
    let key = "t-1-check-1000-1".to_string();
    let launch = Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    };
    let Message::Started { handle, .. } = yardd.call(launch, 1) else {
        panic!("not started")
    };

    // The worker dies mid-job and a new one starts on the same config.
    yardd.drop_connection();
    thread.join().unwrap();
    drop(worker);
    let addr = listener.local_addr().unwrap().to_string();
    let restarted = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = restarted.clone();
    let _again = serve_in_thread(serving);
    let (mut yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    assert!(
        jobs.iter()
            .any(|job| job.key == key && job.state == protocol::JobDirState::Running),
        "{jobs:?}"
    );
    let found = yardd.call(
        Message::Find {
            id: 2,
            key: key.clone(),
        },
        2,
    );
    match found {
        Message::Reply { ok, .. } => assert_eq!(ok, serde_json::json!(handle)),
        other => panic!("{other:?}"),
    }
    fs::write(lane.join("go"), "").unwrap();
    yardd.until("finished", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });
    let _ = fs::remove_dir_all(&dir);
}

/// t-920: the worker restarts while a check, a fix and a questions job run:
/// each is still running under its supervisor, found by key, and each ends
/// through the new worker's `finished`. None is left `running` with no way to
/// end.
#[test]
fn a_worker_restarted_with_a_check_a_fix_and_a_questions_job_running_keeps_all_three() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("restart-kinds");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    // A harness that waits for `go`, then answers as a finished session.
    let program = dir.join("harness.sh");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\ncat >/dev/null\nwhile [ ! -f {go:?} ]; do sleep 0.05; done\n\
             printf '%s\\n' '{{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s\",\"result\":\"ok\"}}'\n",
            go = lane.join("go")
        ),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let mut keys = Vec::new();
    for (n, (kind, name)) in [
        (JobKind::Check, "check"),
        (JobKind::Fix, "fix"),
        (JobKind::Questions, "questions"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut order = check_order(&lane);
        order.kind = kind;
        if kind == JobKind::Check {
            order.check.as_mut().unwrap().check =
                "while [ ! -f go ]; do sleep 0.05; done".to_string();
        } else {
            order.check = None;
            order.prompt = Some("Do the work.".to_string());
            order.model = Some("m".to_string());
            order.harness = Some(crate::ports::job_runner::live::HarnessOrder {
                name: "claude".to_string(),
                program: program.display().to_string(),
                model: "m".to_string(),
                effort: None,
                idle_secs: 60,
                tool_idle_secs: 60,
                session_log: Default::default(),
                carries_env: true,
            });
        }
        let key = format!("t-1-{}-1000-{}", name, n + 1);
        let launch = Message::Launch {
            id: n as u64 + 1,
            key: key.clone(),
            order: Box::new(order),
            token: None,
        };
        match yardd.call(launch, n as u64 + 1) {
            Message::Started { .. } => {}
            other => panic!("{key} did not start: {other:?}"),
        }
        keys.push(key);
    }
    yardd.drop_connection();
    thread.join().unwrap();
    drop(worker);
    let addr = listener.local_addr().unwrap().to_string();
    let restarted = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let _again = serve_in_thread(restarted.clone());
    let (mut yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    for key in &keys {
        assert!(
            jobs.iter()
                .any(|job| &job.key == key && job.state == protocol::JobDirState::Running),
            "{key}: {jobs:?}"
        );
    }
    // Each is found by key through its runner, so a pass over it waits on
    // it rather than erroring or launching it again. The check is still
    // waiting for `go` here: `call` drops lines that are not its reply, so a
    // `finished` sent during these calls would be lost.
    for (n, key) in keys.iter().enumerate() {
        let id = 10 + n as u64;
        match yardd.call(
            Message::Find {
                id,
                key: key.clone(),
            },
            id,
        ) {
            Message::Reply { ok, .. } => {
                assert!(!ok.is_null(), "{key}: the restarted worker lost the job")
            }
            other => panic!("{other:?}"),
        }
    }
    // The check ends on its own through the new worker. A model job is held
    // for its session's end after the harness answers, so it stays found.
    fs::write(lane.join("go"), "").unwrap();
    yardd.until("finished", |line| match line {
        Message::Finished { key: got, .. } if *got == keys[0] => Some(()),
        _ => None,
    });
    let _ = fs::remove_dir_all(&dir);
}

/// `yard runner --confined` refuses to start where it can read the token or
/// write the lease, and starts once it can do neither.
#[test]
fn a_confined_runner_starts_only_with_the_token_unreadable_and_the_lease_unwritable() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: root reads and writes every file");
        return;
    }
    let dir = temp_dir("confined-permissions");
    let mut config = worker_config(&dir, "unused", RIGHT);
    let leases = dir.join("leases");
    fs::create_dir_all(&leases).unwrap();
    config.lease = Some(leases.join("lease"));
    fs::write(config.lease(), "0").unwrap();
    let found = runner::unconfined(&config);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found[0].contains("token"), "{found:?}");

    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    mode(&config.token_file, 0o000).unwrap();
    mode(&config.lease(), 0o444).unwrap();
    mode(&leases, 0o555).unwrap();
    assert_eq!(runner::unconfined(&config), Vec::<String>::new());

    // A lease and parent that do not exist yet, under a directory the lane
    // can write: the lane could make both, so it is not confined.
    let mut missing = config.clone();
    missing.lease = Some(dir.join("absent/lease"));
    let found = runner::unconfined(&missing);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains(&dir.display().to_string()), "{found:?}");
    // Under one it cannot write, it is.
    missing.lease = Some(leases.join("absent/lease"));
    assert_eq!(runner::unconfined(&missing), Vec::<String>::new());

    // The command refuses with the reason before it binds anything.
    let file = dir.join("worker.toml");
    mode(&config.token_file, 0o600).unwrap();
    fs::write(
        &file,
        format!(
            "yardd = \"unused\"\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\n\
             worktrees = {:?}\nrunner = {:?}\nlease = {:?}\n",
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
            dir.join("runner.sock"),
            config.lease(),
        ),
    )
    .unwrap();
    let args = ["runner", "--confined", "--config", file.to_str().unwrap()];
    let error = runner::cli(args.map(std::ffi::OsString::from)).unwrap_err();
    assert!(matches!(error, WorkerError::Unconfined(_)), "{error}");
    assert!(error.to_string().contains("token"), "{error}");
    assert!(!dir.join("runner.sock").exists());
    mode(&leases, 0o755).unwrap();
    let _ = fs::remove_dir_all(&dir);
}

/// The command's one-line output.
pub(super) fn line_of(program: &str, args: &[&str]) -> String {
    let output = crate::testing::command(program).args(args).output();
    String::from_utf8_lossy(&output.unwrap().stdout)
        .trim()
        .to_string()
}

/// On a box set up as worker.md section 7 says, a job a worker launches runs
/// in the runner's process as the lane user, and the kernel refuses it the
/// worker's token file and the worker's `/proc/<pid>/environ`. This starts
/// the real `yard runner --confined` as the lane user and the real `yard
/// worker` as the test's own user, sends a `launch` for a check that probes
/// both through a fake yardd, and reads what the probe wrote.
///
/// It needs two users: set `YARD_TEST_LANE_USER` to a lane user other than
/// the one running the test, with passwordless `sudo -n -u <lane user> -g
/// <the test user's group>` (the group is what lets the worker reach the
/// runner's socket, as `Group=yard-worker` does in the unit) and a Linux
/// `/proc`. Without the variable it says so and passes: a test that is not
/// root cannot make a second user.
#[test]
fn a_job_launched_through_the_worker_and_runner_cannot_read_the_workers_token_or_environment() {
    let Some(lane_user) = crate::testing::opt_in("YARD_TEST_LANE_USER") else {
        eprintln!("skipped: set YARD_TEST_LANE_USER to a second user on a Linux box");
        return;
    };
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let me = line_of("id", &["-un"]);
    let group = line_of("id", &["-gn"]);
    assert_ne!(lane_user, me, "the lane user must not be the test's own");
    let dir = shared_temp_dir("kernel");
    mode(&dir, 0o755).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    // The worker's alone: the token file, and the directory of its lease.
    mode(&config.token_file, 0o600).unwrap();
    let leases = dir.join("leases");
    fs::create_dir_all(&leases).unwrap();
    mode(&leases, 0o755).unwrap();
    config.lease = Some(leases.join("lease"));
    // The runner's user makes its state in these, and runs the supervisor
    // from a copy of the binary it can reach.
    let lane = dir.join("lane");
    for path in [
        &lane,
        &config.state,
        &config.check_tmp,
        &config.clones,
        &config.worktrees,
    ] {
        fs::create_dir_all(path).unwrap();
        mode(path, 0o777).unwrap();
    }
    let yard = dir.join("yard");
    fs::copy(yard_binary(), &yard).unwrap();
    mode(&yard, 0o755).unwrap();
    config.yard = yard.clone();
    let file = dir.join("worker.toml");
    fs::write(
        &file,
        format!(
            "yardd = {:?}\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\n\
             worktrees = {:?}\nrunner = {:?}\nlease = {:?}\n",
            config.yardd,
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
            config.runner,
            config.lease(),
        ),
    )
    .unwrap();
    mode(&file, 0o644).unwrap();
    // A worker starts only with a git identity to commit as, and a test's
    // child reads no config of the host's.
    let identity = dir.join("gitconfig");
    fs::write(
        &identity,
        "[user]\n\tname = yard test\n\temail = test@example.invalid\n",
    )
    .unwrap();

    // The runner, as the lane user in the test user's group; then the worker.
    let mut started = Started(Vec::new());
    let runner = crate::testing::command("sudo")
        .args(["-n", "-u", &lane_user, "-g", &group])
        .arg(&yard)
        .args(["runner", "--confined", "--config"])
        .arg(&file)
        .spawn()
        .unwrap();
    started.0.push(runner);
    wait_until("the runner's socket", || config.runner.exists());
    let worker = crate::testing::command(&yard)
        .args(["worker", "--config"])
        .arg(&file)
        .env("GIT_CONFIG_GLOBAL", &identity)
        // Something in the worker's environment only it may read.
        .env("YARD_PROBE_SECRET", RIGHT)
        .spawn()
        .unwrap();
    let worker_pid = worker.id();
    started.0.push(worker);
    let (mut yardd, _) = accept_with(&listener, 7200, Vec::new());

    // The probe: who the job is, and whether it reads what is the worker's.
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = format!(
        "{{ id -un; cat {:?}; echo token=$?; cat /proc/{worker_pid}/environ; echo environ=$?; }} \
         > probe.out 2> probe.err; true",
        config.token_file
    );
    let key = "t-1-check-1000-1".to_string();
    let launch = Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    };
    let reply = yardd.call(launch, 1);
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    yardd.until("finished", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });

    let out = fs::read_to_string(lane.join("probe.out")).unwrap();
    let err = fs::read_to_string(lane.join("probe.err")).unwrap();
    assert_eq!(out.lines().next(), Some(lane_user.as_str()), "{out}{err}");
    assert!(out.contains("token=1"), "{out}{err}");
    assert!(out.contains("environ=1"), "{out}{err}");
    assert!(
        !out.contains(RIGHT),
        "the job read the worker's secret: {out}"
    );
    assert!(err.contains("Permission denied"), "{err}");
    drop(started);
    // What the runner's user made is its own to remove.
    let _ = crate::testing::command("sudo")
        .args(["-n", "-u", &lane_user, "rm", "-rf"])
        .args([&lane, &config.state, &config.check_tmp])
        .status();
    let _ = fs::remove_dir_all(&dir);
}

/// The test above skips without `YARD_TEST_LANE_USER`, so a plain `cargo
/// test` passes it untried: Linux CI must run it by name with the lane user
/// set, or CI goes green without it.
#[test]
fn linux_ci_runs_the_two_user_worker_test_with_a_lane_user() {
    assert_linux_ci_runs_with_a_lane_user(
        "worker::tests::confined::\
         a_job_launched_through_the_worker_and_runner_cannot_read_the_workers_token_or_environment",
    );
}

/// Linux CI's workflow runs the lib test `name` by itself, with the lane user
/// handed to it through `env`: `sudo` there keeps none of the caller's
/// variables, with `-E` or without.
pub(super) fn assert_linux_ci_runs_with_a_lane_user(name: &str) {
    let workflow = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows/yard.yml");
    let workflow = fs::read_to_string(&workflow).unwrap();
    // Only a shell command counts, not a comment: join continued lines and
    // drop comment lines.
    let joined = workflow.replace("\\\n", " ");
    let commands: Vec<&str> = joined
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .collect();
    for command in &commands {
        assert!(
            !command.contains("sudo -E")
                && !command
                    .split_once("sudo ")
                    .is_some_and(|(before, _)| before.contains("YARD_TEST_")),
            "a variable for a test is lost at `sudo`: {command}"
        );
    }
    let ran = commands.iter().any(|command| {
        command.starts_with("sudo -u \"$me\" env ")
            && command.contains(name)
            && command.contains("--exact")
            && command.contains(" YARD_TEST_LANE_USER=yard-test-lane ")
    });
    assert!(
        ran,
        "no uncommented command runs {name} with --exact and the lane user"
    );
}
