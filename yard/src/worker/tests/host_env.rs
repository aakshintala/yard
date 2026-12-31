//! The host's check env, disk and memory readings.

use super::*;

/// repos.md section 5: `worker.toml`'s `check_env` is appended after the
/// repo's, so a small host can lower a build's threads for itself.
#[test]
fn the_hosts_check_env_is_appended_to_the_repos() {
    let dir = temp_dir("host-check-env");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.check_env = vec!["CARGO_BUILD_JOBS".to_string(), "CI".to_string()];
    let runner = runner::Runner::new(config);
    let mut order = check_order(&dir);
    order.check.as_mut().unwrap().check_env = vec!["CI".to_string(), "RUST_LOG".to_string()];
    let order = runner.with_host_env(&order);
    assert_eq!(
        order.check.unwrap().check_env,
        ["CI", "RUST_LOG", "CARGO_BUILD_JOBS"]
    );
}

/// worker.md section 6c: a `worker.toml` `check_env` entry that names
/// `RUST_TEST_THREADS` goes with each model job but an activation, after the
/// repo's, so it keeps the host's `test_threads` off the job; the host's
/// other entries do not.
#[test]
fn the_hosts_check_env_naming_test_threads_goes_with_a_model_job() {
    let dir = temp_dir("host-thread-env");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.check_env = vec![
        "CI".to_string(),
        "RUST_TEST_THREADS=2".to_string(),
        "RUST_TEST_THREADS_X=9".to_string(),
    ];
    let runner = runner::Runner::new(config);
    let mut order = check_order(&dir);
    order.check = None;
    order.kind = JobKind::Build;
    order.thread_env = vec!["RUST_TEST_THREADS".to_string()];
    assert_eq!(
        runner.with_host_env(&order).thread_env,
        ["RUST_TEST_THREADS", "RUST_TEST_THREADS=2"]
    );
    order.kind = JobKind::Activation;
    order.thread_env = Vec::new();
    assert!(runner.with_host_env(&order).thread_env.is_empty());
}

/// The worker's entry goes last even when the repo's list holds the same
/// text earlier, so its value wins (section 6c); seen twice, it is not added
/// again.
#[test]
fn the_workers_test_threads_entry_wins_over_an_equal_repo_entry_before_a_later_one() {
    let dir = temp_dir("host-thread-env-last");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.check_env = vec!["RUST_TEST_THREADS=2".to_string()];
    let runner = runner::Runner::new(config);
    let mut order = check_order(&dir);
    order.check = None;
    order.kind = JobKind::Build;
    order.thread_env = vec![
        "RUST_TEST_THREADS=2".to_string(),
        "RUST_TEST_THREADS=8".to_string(),
    ];
    let once = runner.with_host_env(&order);
    assert_eq!(
        once.thread_env,
        [
            "RUST_TEST_THREADS=2",
            "RUST_TEST_THREADS=8",
            "RUST_TEST_THREADS=2"
        ]
    );
    assert_eq!(runner.with_host_env(&once).thread_env, once.thread_env);
}

/// A receipt's command is what the worker runs: a host entry the repo's list
/// already holds is not appended, so repo `A=1 A=2` with host `A=1` is
/// `A=1 A=2`, not the list of repo `A=1 A=2 A=1`.
#[test]
fn the_receipt_command_holds_the_host_env_as_the_worker_appends_it() {
    use crate::ports::job_runner::remote::Connection;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _server = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client));
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: vec!["A=1".to_string()],
        test_threads: None,
        os: None,
        split: false,
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("receipt-command");
    let env = |entries: &[&str]| entries.iter().map(|e| e.to_string()).collect::<Vec<_>>();
    let command = |repo: &[&str], host: &[&str]| {
        let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
        config.check_env = env(host);
        let mut order = check_order(&dir);
        order.check.as_mut().unwrap().check_env = env(repo);
        let ran = runner::Runner::new(config).with_host_env(&order);
        let check = ran.check.unwrap();
        (check.check, check.check_env)
    };
    let remote = |repo: &[&str]| {
        let mut check = check_order(&dir).check.unwrap();
        check.check_env = env(repo);
        RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: workers.clone(),
            host: "lane-host".to_string(),
            policy: LiveJobRunner::new(
                worker_config(&dir, "127.0.0.1:1", RIGHT)
                    .live()
                    .with_check(&check),
            ),
            review: None,
            order_review: None,
            send_mid_run: true,
        }
        .check_command()
        .unwrap()
    };
    let (check, ran) = command(&["A=1", "A=2"], &["A=1"]);
    let first = remote(&["A=1", "A=2"]);
    assert_eq!(first[0], check);
    assert_eq!(first[1..], ran[..]);
    // The repo's own repeat is kept: it runs with the last value.
    assert_ne!(remote(&["A=1", "A=2", "A=1"]), first);
}

/// The worker reads its lanes disk and memory for each heartbeat.
#[test]
fn the_worker_reads_its_lanes_disk_and_memory() {
    let dir = temp_dir("gauges");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.worktrees = dir.to_path_buf();
    config.disks = Vec::new();
    let gauges = config.gauges();
    assert_eq!(gauges.disks.len(), 1);
    assert!(gauges.disks[0].lanes);
    assert_eq!(gauges.disks[0].min_free_gb, 20);
    assert!(gauges.memory.is_some());
}

/// The test config keeps no floor on its own worktrees, so a host with less
/// free disk than the product's lanes floor still starts every test's build.
#[test]
fn the_test_config_keeps_no_floor_on_its_lanes_disk() {
    let dir = temp_dir("test-floor");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let gauges = config.gauges();
    assert_eq!(gauges.disks.len(), 1);
    assert!(gauges.disks[0].lanes);
    assert_eq!(gauges.disks[0].min_free_gb, 0);
}

/// repos.md section 5: the first heartbeat, with the host's reading of its
/// disks and memory, goes as the connection opens, not a heartbeat interval
/// later, so yardd does not place a ticket on a host it has not read.
#[test]
fn the_first_heartbeat_with_its_reading_goes_as_the_worker_connects() {
    let dir = temp_dir("first-heartbeat");
    let (_worker, _listener, mut yardd, _thread) = connected_with(&dir, 600, |worker| {
        worker.heartbeat = Duration::from_secs(3600);
    });
    let gauges = yardd.until("a heartbeat", |line| match line {
        Message::Heartbeat { seq: 1, gauges, .. } => Some(gauges),
        _ => None,
    });
    assert!(gauges.is_some_and(|gauges| !gauges.disks.is_empty()));
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// harness.md, "What a role needs from its tool": the runner answers `yard
/// doctor` from its own `PATH`, and reports a tool with no way to ask as
/// unknown.
#[test]
fn the_runner_says_whether_a_tool_is_there_and_signed_in() {
    use std::io::{BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    let dir = temp_dir("runner-tool");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, script) in [
        (
            "claude",
            "[ \"$1\" = --version ] && echo '1.2 (claude)' && exit 0\ntest \"$1 $2\" = 'auth status'",
        ),
        ("fiber", "exit 0"),
    ] {
        let file = bin.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Found and executable, but it cannot start.
    let broken = bin.join("broken");
    std::fs::write(&broken, "#!/no-such-interpreter\n").unwrap();
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.path = format!("{}:{}", bin.display(), config.path);
    let _runner = runner_for(&config);
    let ask = |harness: &str, program: &str| {
        let mut stream = UnixStream::connect(&config.runner).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(60)))
            .unwrap();
        let call = crate::worker::protocol::Message::Tool {
            id: 1,
            harness: harness.to_string(),
            program: program.to_string(),
            models: Vec::new(),
        };
        stream.write_all(call.line().as_bytes()).unwrap();
        match crate::worker::read(&mut BufReader::new(stream)).unwrap() {
            Some(crate::worker::protocol::Message::Reply { ok, .. }) => ok,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        ask("claude", "claude"),
        serde_json::json!({"found": true, "signed_in": true, "version": "1.2 (claude)"})
    );
    assert_eq!(
        ask("fiber", "fiber"),
        serde_json::json!({"found": true, "signed_in": null, "version": null})
    );
    assert_eq!(
        ask("claude", "no-such-claude"),
        serde_json::json!({"found": false, "signed_in": null, "version": null})
    );
    assert_eq!(
        ask("claude", "broken"),
        serde_json::json!({
            "found": true, "signed_in": null, "login_unread": true, "version": null
        })
    );
    stop_runner(&config.runner);
}
