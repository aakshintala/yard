//! A remote runner's waits and the job results and files it copies back.

use super::*;

/// A `RemoteJobRunner` on a connection whose worker answers `result` with
/// `answer`.
fn runner_whose_result_is(answer: fn(u64) -> Message) -> RemoteJobRunner {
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
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(Message::Result { id, .. })) = read(&mut reader) {
            replies.write_all(answer(id).line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote");
    RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    }
}

/// An activation's cap counts a running job's tokens so far: the remote
/// runner asks the job's worker, and reads null as none reported.
#[test]
fn a_remote_runner_asks_the_worker_for_a_running_jobs_tokens() {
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
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(Message::Tokens { id, key })) = read(&mut reader) {
            let ok = match key.ends_with("-1") {
                true => serde_json::json!(4321),
                false => serde_json::Value::Null,
            };
            replies
                .write_all(Message::Reply { id, ok }.line().as_bytes())
                .unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote-tokens");
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let job = |key: &str| JobHandle(key.to_string());
    assert_eq!(
        runner
            .reported_tokens(&job("t-0-activation-1000-1"))
            .unwrap(),
        Some(4321)
    );
    assert_eq!(
        runner
            .reported_tokens(&job("t-0-activation-1000-2"))
            .unwrap(),
        None
    );
}

/// A job that lost its host's hub is retried once the hub answers: the remote
/// runner asks the job's worker whether it does.
#[test]
fn a_remote_runner_asks_the_worker_whether_a_jobs_hub_answers() {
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
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(Message::HubAnswers { id, key, within_ms })) = read(&mut reader) {
            let ok = serde_json::json!(key.ends_with("-1") && within_ms == 3_000);
            replies
                .write_all(Message::Reply { id, ok }.line().as_bytes())
                .unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote-hub");
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let job = |key: &str| JobHandle(key.to_string());
    let answers = |key: &str, secs| {
        runner
            .hub_answers(&job(key), Duration::from_secs(secs))
            .unwrap()
    };
    assert!(answers("t-0-review-1000-1", 3));
    assert!(!answers("t-0-review-1000-2", 3));
    // The worker is told how long the hub has.
    assert!(!answers("t-0-review-1000-1", 2));
}

/// Before such a retry the job's worker is asked to stop the session the
/// job left behind, and answers with what it saw of it.
#[test]
fn a_remote_runner_asks_the_worker_to_stop_a_jobs_session() {
    use crate::ports::job_runner::SessionStop;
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
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(Message::StopSession {
            id,
            key,
            session,
            within_ms,
        })) = read(&mut reader)
        {
            let ok = serde_json::to_value(SessionStop {
                stopped: key.ends_with("-1") && session == "s_1" && within_ms == 3_000,
                input_tokens: Some(9),
                ..SessionStop::default()
            })
            .unwrap();
            replies
                .write_all(Message::Reply { id, ok }.line().as_bytes())
                .unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("remote-stop-session");
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };

    let stopped = runner
        .stop_session(
            &JobHandle("t-0-review-1000-1".to_string()),
            "s_1",
            Duration::from_secs(3),
        )
        .unwrap();

    assert!(stopped.stopped);
    assert_eq!(stopped.input_tokens, Some(9));
}

#[test]
fn with_no_worker_connected_a_wait_lasts_its_timeout_and_a_connection_ends_it() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let dir = temp_dir("absent");
    let absent = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers: Arc::new(Workers::default()),
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let started = Instant::now();
    assert_eq!(
        absent.wait_for(&job, Duration::from_millis(300)).unwrap(),
        None
    );
    assert!(
        started.elapsed() >= Duration::from_millis(290),
        "the wait returned after {:?}",
        started.elapsed()
    );

    // A worker that connects wakes it at once.
    let waiting = Arc::new(absent);
    let waiter = waiting.clone();
    let started = Instant::now();
    let thread = std::thread::spawn(move || waiter.wait_for(&job, Duration::from_secs(30)));
    std::thread::sleep(Duration::from_millis(200));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let connection = Arc::new(crate::ports::job_runner::remote::Connection::new(
        "lane-host",
        client,
    ));
    assert!(waiting.workers.insert(connection));
    assert_eq!(thread.join().unwrap().unwrap(), None);
    // Timing is the subject: woken well inside the 30 s wait, not at its end.
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_result_error_from_the_worker_ends_the_wait_and_a_running_job_does_not() {
    let job = JobHandle("t-1-build-1000-1".to_string());
    let broken = runner_whose_result_is(|id| Message::Error {
        id,
        error: CallError {
            kind: "failed".to_string(),
            message: "the harness exploded".to_string(),
            wait_secs: None,
        },
    });
    let error = broken
        .wait_for(&job, Duration::from_millis(50))
        .unwrap_err();
    assert!(
        error.to_string().contains("the harness exploded"),
        "{error}"
    );
    assert!(broken.result(&job).is_err());

    let running = runner_whose_result_is(|id| Message::Reply {
        id,
        ok: serde_json::Value::Null,
    });
    assert_eq!(
        running.wait_for(&job, Duration::from_millis(50)).unwrap(),
        None
    );
    let error = running.result(&job).unwrap_err();
    assert!(error.to_string().contains("has not ended"), "{error}");
}

/// Another build's worker may answer a result this one cannot read: a check
/// is then lost, to run again, and never failed. Any other job's is an error.
#[test]
fn a_check_result_this_build_cannot_read_is_lost_and_not_failed() {
    let unread = |id| Message::Reply {
        id,
        ok: serde_json::json!({"state": "from-another-build"}),
    };
    let remote = runner_whose_result_is(unread);
    let check = JobHandle("t-1-check-1000-1".to_string());
    assert_eq!(
        remote.wait_for(&check, Duration::from_millis(50)).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        remote.result(&check).unwrap().output,
        crate::ports::job_runner::JobOutput::lost_check()
    );

    let build = JobHandle("t-1-build-1000-1".to_string());
    let error = remote
        .wait_for(&build, Duration::from_millis(50))
        .unwrap_err();
    assert!(error.to_string().contains("a result"), "{error}");
}

/// A `RemoteJobRunner` whose worker serves a check that ended with `files`,
/// each advertised `short` bytes longer than it is, and the dir it copies
/// into.
fn runner_with_files(
    name: &str,
    files: Vec<(String, Vec<u8>)>,
    short: u64,
) -> (RemoteJobRunner, TempDir) {
    runner_with_usage(name, files, short, Default::default())
}

/// [`runner_with_files`] whose worker reports `usage` at the job's end.
fn runner_with_usage(
    name: &str,
    files: Vec<(String, Vec<u8>)>,
    short: u64,
    usage: crate::ports::job_runner::Usage,
) -> (RemoteJobRunner, TempDir) {
    use crate::ports::job_runner::remote::Connection;
    use crate::ports::job_runner::{JobOutput, JobState};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use protocol::{Ended, Fetched, JobFile};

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
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Result { id, .. } => {
                    let ended = Ended {
                        manifest: None,
                        state: JobState::Failed,
                        exit: "exit 1".to_string(),
                        log: "stdout".to_string(),
                        tokens: None,
                        usage: usage.clone(),
                        cut: false,
                        output: JobOutput::Check {
                            failed: Vec::new(),
                            failed_on_base: Vec::new(),
                            exit: String::new(),
                            flaky: Vec::new(),
                            running: Vec::new(),
                            base_timed_out: false,
                            token_lost: false,
                            test_report: None,
                        },
                        files: files
                            .iter()
                            .map(|(name, data)| JobFile {
                                name: name.clone(),
                                bytes: data.len() as u64 + short,
                            })
                            .collect(),
                    };
                    let ok = serde_json::to_value(ended).unwrap();
                    Message::Reply { id, ok }
                }
                Message::Fetch {
                    id,
                    file,
                    output,
                    offset,
                    max,
                    ..
                } => {
                    let file = file.or(output).expect("file or output fetch");
                    let Some((_, data)) = files.iter().find(|(name, _)| *name == file) else {
                        let error = protocol::CallError {
                            kind: "failed".to_string(),
                            message: format!("{file}: No such file or directory"),
                            wait_secs: None,
                        };
                        replies
                            .write_all(Message::Error { id, error }.line().as_bytes())
                            .unwrap();
                        continue;
                    };
                    let from = (offset as usize).min(data.len());
                    let to = (from + max as usize).min(data.len());
                    let fetched = Fetched {
                        data: STANDARD.encode(&data[from..to]),
                        eof: to == data.len(),
                    };
                    let ok = serde_json::to_value(fetched).unwrap();
                    Message::Reply { id, ok }
                }
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir(name);
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.state = dir.join("yardd-jobs");
    let runner = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config.live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    (runner, dir)
}

#[test]
fn a_result_copies_the_job_files_to_yardd_keeping_the_last_64_mib_of_a_larger_one() {
    use crate::ports::job_runner::remote::KEEP;

    // The worker's files: `stdout` is 10 bytes over the cap and ends with a
    // marker; `base/stdout` is small.
    let mut big = vec![b'x'; KEEP as usize + 10];
    big[..10].copy_from_slice(b"DROPPED-01");
    let tail = b"LAST-LINE\n";
    let at = big.len() - tail.len();
    big[at..].copy_from_slice(tail);
    let files: Vec<(String, Vec<u8>)> = vec![
        ("stdout".to_string(), big),
        ("base/stdout".to_string(), b"base said no\n".to_vec()),
    ];

    let (runner, dir) = runner_with_files("copy", files, 0);
    let key = "t-1-check-1000-1";
    let result = runner.result(&JobHandle(key.to_string())).unwrap();
    let copy = dir.join("yardd-jobs").join(key);
    assert_eq!(PathBuf::from(&result.log), copy.join("stdout"));
    let kept = fs::read(copy.join("stdout")).unwrap();
    let (note, rest) = kept.split_at(kept.iter().position(|b| *b == b'\n').unwrap() + 1);
    let note = String::from_utf8_lossy(note);
    assert!(note.starts_with("yard: stdout is"), "{note}");
    assert_eq!(rest.len() as u64, KEEP);
    assert!(rest.ends_with(tail));
    assert!(!kept.windows(10).any(|w| w == b"DROPPED-01"));
    let base = fs::read_to_string(copy.join("base/stdout")).unwrap();
    assert_eq!(base, "base said no\n");
    let _ = fs::remove_dir_all(&dir);
}

/// The copy of a result in yardd's job dir carries `exit`, written after the
/// files: the tick reads it to know the copy is of a job that ended, and so
/// removes it with the rest of a closed ticket's job dirs (D21).
#[test]
fn a_result_copy_ends_with_the_exit_file() {
    let files = vec![("stdout".to_string(), b"ok\n".to_vec())];
    let (runner, dir) = runner_with_files("copy-exit", files, 0);
    let key = "t-1-check-1000-1";
    runner.result(&JobHandle(key.to_string())).unwrap();
    let copy = dir.join("yardd-jobs").join(key);
    assert_eq!(fs::read_to_string(copy.join("exit")).unwrap(), "exit 1");
    let _ = fs::remove_dir_all(&dir);
}

/// A worker built before a check's output carried its `exit` still sends the
/// supervisor's `exit` beside it: the result carries that one.
#[test]
fn a_check_result_from_an_older_worker_carries_the_exit_it_sent() {
    use crate::ports::job_runner::JobOutput;
    let files = vec![("stdout".to_string(), b"ok\n".to_vec())];
    let (runner, dir) = runner_with_files("old-exit", files, 0);
    let key = "t-1-check-1000-1";
    let result = runner.result(&JobHandle(key.to_string())).unwrap();
    let JobOutput::Check { exit, .. } = result.output else {
        panic!("expected a check's output");
    };
    assert_eq!(exit, "exit 1");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_job_file_that_ends_before_its_advertised_size_fails_the_copy() {
    let files = vec![("text".to_string(), b"half a rep".to_vec())];
    let (runner, dir) = runner_with_files("short", files, 5);
    let key = "t-1-check-1000-1";
    let error = runner.result(&JobHandle(key.to_string())).unwrap_err();
    assert!(error.to_string().contains("ended at 10 of 15"), "{error}");
    assert!(!dir.join("yardd-jobs").join(key).join("text").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// The build output a worker measured at a job's end (repos.md section 6,
/// `worktree_build_gb`, t-728) reaches yardd in the job's result.
#[test]
fn a_result_carries_the_worktree_build_size_the_worker_measured() {
    use crate::ports::job_runner::Usage;
    let usage = Usage {
        worktree_build_mb: Some(1536),
        ..Default::default()
    };
    let files = vec![("stdout".to_string(), b"ok\n".to_vec())];
    let (runner, dir) = runner_with_usage("build-size", files, 0, usage);
    let result = runner
        .result(&JobHandle("t-1-check-1000-1".to_string()))
        .unwrap();
    assert_eq!(result.usage.worktree_build_mb, Some(1536));
    let _ = fs::remove_dir_all(&dir);
}

/// A `finished` the worker queued for the key, as a check that failed
/// `t::x` and listed `files`.
fn queue_finished(runner: &RemoteJobRunner, key: &str, files: &[(&str, u64)]) {
    queue_finished_with_manifest(runner, key, files, None);
}

fn queue_finished_with_manifest(
    runner: &RemoteJobRunner,
    key: &str,
    files: &[(&str, u64)],
    manifest: Option<crate::ports::job_runner::live::outputs::Manifest>,
) {
    use crate::ports::job_runner::{JobOutput, JobState};
    use protocol::{Ended, JobFile};
    let ended = Ended {
        manifest,
        state: JobState::Failed,
        exit: "exit 1".to_string(),
        log: "stdout".to_string(),
        tokens: None,
        usage: Default::default(),
        cut: false,
        output: JobOutput::Check {
            failed: vec!["t::x".to_string()],
            failed_on_base: Vec::new(),
            exit: String::new(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        },
        files: files
            .iter()
            .map(|(name, bytes)| JobFile {
                name: name.to_string(),
                bytes: *bytes,
            })
            .collect(),
    };
    let connection = runner.workers.get("lane-host").unwrap();
    connection.receive(Message::Finished {
        key: key.to_string(),
        ended,
    });
}

/// t-1003: a file `finished` listed that is gone when yardd copies it is
/// dropped from the copy, and the check's failed tests `finished` carried
/// stay.
#[test]
fn a_result_whose_listed_file_is_gone_keeps_what_finished_said_of_the_check() {
    let files = vec![("text".to_string(), b"report".to_vec())];
    let (runner, dir) = runner_with_files("gone", files, 0);
    let key = "t-1-check-1000-2";
    queue_finished(&runner, key, &[("stdout", 9), ("text", 6)]);
    let result = runner.result(&JobHandle(key.to_string())).unwrap();
    match result.output {
        crate::ports::job_runner::JobOutput::Check { failed, .. } => {
            assert_eq!(failed, vec!["t::x".to_string()]);
        }
        other => panic!("{other:?}"),
    }
    assert!(dir.join("yardd-jobs").join(key).join("text").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_output_retries_with_fresh_manifest_even_without_missing_job_files() {
    use crate::ports::job_runner::live::outputs::{Kept, Manifest};
    for files in [vec![], vec![("stdout", 9)]] {
        let (runner, dir) = runner_with_files("gone-output", vec![], 0);
        let key = "t-1-check-1000-4";
        queue_finished_with_manifest(
            &runner,
            key,
            &files,
            Some(Manifest {
                kept: vec![Kept {
                    name: "gone".into(),
                    size: 4,
                }],
                skipped: vec![],
            }),
        );
        runner.result(&JobHandle(key.into())).unwrap();
        assert!(dir.join("yardd-jobs").join(key).join("exit").exists());
    }
}

/// t-1003: a file that is still there but shorter than `finished` said was
/// cut, and the ask again does not take the shorter size for the whole.
#[test]
fn a_result_whose_listed_file_was_cut_short_still_fails_the_copy() {
    let files = vec![("text".to_string(), b"half a rep".to_vec())];
    let (runner, dir) = runner_with_files("cut", files, 0);
    let key = "t-1-check-1000-3";
    queue_finished(&runner, key, &[("text", 15)]);
    let error = runner.result(&JobHandle(key.to_string())).unwrap_err();
    assert!(error.to_string().contains("ended at 10 of 15"), "{error}");
    assert!(!dir.join("yardd-jobs").join(key).join("exit").exists());
    let _ = fs::remove_dir_all(&dir);
}
