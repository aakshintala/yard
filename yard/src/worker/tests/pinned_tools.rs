//! Jobs pinned to a tools version across deploys and retools.

use super::*;

/// A job started before a deploy runs its own version's script and skill
/// after it; one started after runs the new ones.
#[test]
fn a_job_keeps_the_tools_it_started_with_across_a_deploy() {
    let dir = temp_dir("tools-pin");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (_worker, _listener, mut yardd, _thread) = connected_pinned(&dir);

    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let before = launched(&mut yardd, 1, "t-1-check-1000-1", pinned_check(&lane, "a"));
    assert_eq!(version_of(&before), v1);
    wait_until("job a to start", || lane.join("a.ready").exists());

    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    assert_ne!(v1, v2);
    let after = launched(&mut yardd, 2, "t-1-check-1000-2", pinned_check(&lane, "b"));
    assert_eq!(version_of(&after), v2);
    fs::write(lane.join("a.go"), "").unwrap();
    fs::write(lane.join("b.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1", "t-1-check-1000-2"]);
    let read = |name: &str| fs::read_to_string(lane.join(name)).unwrap();
    assert_eq!(
        read("a.after"),
        "one\nskill one",
        "the deploy reached a running job"
    );
    assert_eq!(read("b.after"), "two\nskill two");
    yardd.drop_connection();
}

/// `retool` moves a running job's link, so its next script is the new one.
#[test]
fn retool_moves_a_running_job_to_the_current_version() {
    let dir = temp_dir("tools-retool");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (_worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    let retool = Message::Retool {
        id: 2,
        key: key.to_string(),
        to: None,
    };
    match yardd.call(retool, 2) {
        Message::Reply { ok, .. } => {
            assert_eq!(ok, serde_json::json!({"from": v1, "to": v2}));
        }
        other => panic!("{other:?}"),
    }
    fs::write(lane.join("a.go"), "").unwrap();
    finished(&mut yardd, &[key]);
    assert_eq!(
        fs::read_to_string(lane.join("a.after")).unwrap(),
        "two\nskill two"
    );
    // A version that is not installed and cannot be made is refused.
    let retool = Message::Retool {
        id: 3,
        key: key.to_string(),
        to: Some("0000000000ff-00000000".to_string()),
    };
    assert!(matches!(yardd.call(retool, 3), Message::Error { .. }));
    yardd.drop_connection();
}

/// A `retool` queued on the ticket's lock when its connection drops never
/// moves the link: `yardd` may read the link on its next connection, find it
/// unmoved and settle the written move as not made, and a move after that
/// would leave the job's record naming a version it does not run. The read
/// of the link waits on the same lock, so it never sees the link before a
/// move that is under way.
#[test]
fn a_retool_held_on_the_ticket_lock_across_a_reconnect_never_moves_the_link() {
    let dir = temp_dir("tools-retool-held");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());
    let v2 = version_of(&deploy(&mut yardd, &shas[1], 2));
    let link = worker.config.state.join(key).join("tools");
    let runner = runner_for(&worker.config);
    let served = runner.served.load(Ordering::SeqCst);

    let lock = ticket_lock(&worker.config.state, "t-1").unwrap();
    lock.lock().unwrap();
    let queued = runner.queued.load(Ordering::SeqCst);
    yardd.send(&Message::Retool {
        id: 2,
        key: key.to_string(),
        to: Some(v2.clone()),
    });
    wait_until("the retool to queue on the ticket lock", || {
        runner.queued.load(Ordering::SeqCst) == queued + 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread_ok(serving);
    let mut yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    // yardd's recovery reads the link on the new connection.
    yardd.send(&Message::ToolsOf {
        id: 3,
        key: key.to_string(),
    });
    wait_until("the read to queue on the ticket lock", || {
        runner.queued.load(Ordering::SeqCst) == queued + 2
    });
    lock.unlock().unwrap();
    let read = yardd.until("the read's reply", |line| match line {
        Message::Reply { id: 3, ok } => Some(ok),
        _ => None,
    });
    wait_until("the queued retool to be handled", || {
        runner.served.load(Ordering::SeqCst) == served + 2
    });
    assert_eq!(read["version"], serde_json::json!(v1));
    assert_eq!(
        runner::link_version(link.parent().unwrap()).as_deref(),
        Some(v1.as_str()),
        "a retool from a dropped connection moved the link after yardd read it"
    );
    fs::write(lane.join("a.go"), "").unwrap();
    yardd.drop_connection();
}

/// A resume whose version GC or a person removed gets it installed again;
/// one whose version cannot be made again fails, naming it.
#[test]
fn a_resume_whose_version_is_gone_gets_it_again_or_fails_naming_it() {
    let dir = temp_dir("tools-gone");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    // The ended job the resume continues, pinned to v1.
    let from = "t-1-build-1000-1";
    let from_dir = worker.config.state.join(from);
    fs::create_dir_all(&from_dir).unwrap();
    std::os::unix::fs::symlink(tools.dir(&v1), from_dir.join("tools")).unwrap();
    let resume = |worktree: &Path| Order {
        pin_tools: true,
        kind: JobKind::Build,
        model: Some("m".to_string()),
        prompt: Some("go on".to_string()),
        check: None,
        resume: Some(from.to_string()),
        ..check_order(worktree)
    };

    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    let reply = launched(&mut yardd, 1, "t-1-build-1000-2", resume(&dir));
    assert!(tools.has(&v1), "the gone version was not installed again");
    if let Message::Error { error, .. } = &reply {
        assert!(!error.message.contains(runner::TOOLS_GONE), "{error:?}");
    }

    // The job the resume continues names v1 as it was named with a
    // `delegate` hash: that version cannot be made again.
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    delegate_named(&from_dir.join("tools"), &v1);
    match launched(&mut yardd, 2, "t-1-build-1000-3", resume(&dir)) {
        Message::Error { error, .. } => {
            assert!(error.message.contains(&v1), "{error:?}");
            assert!(
                error.message.contains("could not be installed again"),
                "{error:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
}

/// A running job whose version is removed, named with a `delegate` hash so
/// it cannot be made again, is failed with the version
/// named in its log, not left on a dangling link (found at a deploy's GC).
#[test]
fn a_running_job_whose_version_is_gone_for_good_is_failed_naming_it() {
    let dir = temp_dir("tools-gone-running");
    let shas = tools_repo(&dir, &[("one", "skill one"), ("two", "skill two")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    let key = "t-1-check-1000-1";
    launched(&mut yardd, 1, key, pinned_check(&lane, "a"));
    wait_until("the job to start", || lane.join("a.ready").exists());

    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    fs::remove_dir_all(tools.dir(&v1)).unwrap();
    delegate_named(&worker.config.state.join(key).join("tools"), &v1);
    // The next deploy's GC finds the job's version gone. It runs before the
    // deploy is answered, so the job's end may come first: keep both.
    yardd.send(&Message::Tools {
        sha: shas[1].clone(),
        n: 2,
        repo: "o/tools".to_string(),
        forbid: vec!["/home/".to_string()],
    });
    let (mut deployed, mut ended) = (false, None);
    while !deployed || ended.is_none() {
        yardd.until("the deploy's answer and the failed job's end", |line| {
            match line {
                Message::ToolsOk { n: 2, .. } => deployed = true,
                Message::Finished {
                    key: got,
                    ended: end,
                } if got == key => ended = Some(end),
                _ => return None,
            }
            Some(())
        });
    }
    let ended = ended.unwrap();
    assert_eq!(ended.state, crate::ports::job_runner::JobState::Failed);
    let log = fs::read_to_string(worker.config.state.join(key).join("stdout")).unwrap();
    assert!(log.contains(&v1), "{log}");
    assert!(log.contains(TOOLS_GONE_AGAIN), "{log}");
    yardd.drop_connection();
}

/// A deploy whose `bin/` holds a forbidden string fails, and `current`
/// stays.
#[test]
fn a_deploy_with_a_forbidden_string_fails_and_current_stays() {
    let dir = temp_dir("tools-forbid");
    let shas = tools_repo(&dir, &[("one", "s"), ("/home/x", "s")]);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 1));
    match deploy(&mut yardd, &shas[1], 2) {
        Message::ToolsFailed { reason, sha, .. } => {
            assert_eq!(sha, shas[1]);
            assert!(reason.contains("bin/hello"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    let tools = tools::Tools::new(worker.config.tools.as_ref().unwrap());
    assert_eq!(tools.current().unwrap().version, v1);
    yardd.drop_connection();
}

/// A worker registers with the version its `current` names.
#[test]
fn register_names_the_current_version() {
    let dir = temp_dir("tools-register");
    let shas = tools_repo(&dir, &[("one", "s")]);
    let (worker, listener, mut yardd, thread) = connected_pinned(&dir);
    let v1 = version_of(&deploy(&mut yardd, &shas[0], 4));
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread(serving);
    let (yardd, register) = accept_with(&listener, 7200, Vec::new());
    match register {
        Message::Register { pinned, tools, .. } => {
            assert!(pinned);
            assert_eq!(tools, Some(protocol::ToolsAt { version: v1, n: 4 }));
        }
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
}

/// With the runner split, a tools dir the runner's user can write stops
/// the worker's start, naming it.
#[test]
fn a_tools_dir_the_runner_can_write_fails_a_split_workers_start() {
    let dir = temp_dir("tools-writable");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    let tools = dir.join("tools");
    fs::create_dir_all(&tools).unwrap();
    config.tools = Some(tools.clone());
    let worker = Worker::new(config).unwrap();
    worker.pretend_split.store(true, Ordering::SeqCst);
    let worker = Arc::new(worker);
    match worker.run() {
        Err(WorkerError::ToolsWritable(path)) => {
            assert_eq!(path, fs::canonicalize(&tools).unwrap());
        }
        other => panic!("{other:?}"),
    }
}

/// `o/tools`'s clone and its `origin`, a bare repo that refuses an upload
/// unless `YARD_TOKEN` or `YARD_GIT_TOKEN` is `token` (and logs `YARD_TOKEN` to
/// `upload-pack.log` in `dir`): git runs the command the clone names as
/// `uploadpack` in the fetch's own environment. `origin` gets a second
/// commit the clone lacks; returns the clone's own commit and that one.
fn tools_origin_that_wants_a_token(dir: &Path, token: &str) -> (String, String) {
    let shas = tools_repo(dir, &[("one", "skill one")]);
    let clone = dir.join("worker/clones/o/tools");
    let origin = dir.join("origin.git");
    git(
        dir,
        &[
            "clone",
            "--quiet",
            "--bare",
            clone.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    git(
        &clone,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    // A merge to the tools repo after the clone's last fetch.
    let other = dir.join("other");
    git(
        dir,
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    fs::write(other.join("bin/hello"), "#!/bin/sh\necho two\n").unwrap();
    for (key, value) in [("user.name", "t"), ("user.email", "t@example.invalid")] {
        git(&other, &["config", key, value]);
    }
    git(&other, &["commit", "--quiet", "-am", "two"]);
    git(&other, &["push", "--quiet", "origin", "HEAD:main"]);
    let new = String::from_utf8(
        crate::testing::command("git")
            .arg("-C")
            .arg(&other)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    assert_ne!(new, shas[0]);
    let guard = dir.join("guarded-upload-pack");
    fs::write(
        &guard,
        format!(
            "#!/bin/sh\necho \"YARD_TOKEN=[$YARD_TOKEN]\" >> {log:?}\n\
             [ \"$YARD_TOKEN\" = {token:?} ] || [ \"$YARD_GIT_TOKEN\" = {token:?} ] \
             || {{ echo 'refused: not signed in' >&2; exit 1; }}\n\
             exec git upload-pack \"$@\"\n",
            log = dir.join("upload-pack.log")
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &clone,
        &[
            "config",
            "remote.origin.uploadpack",
            guard.to_str().unwrap(),
        ],
    );
    (shas[0].clone(), new)
}

/// Every file under `root` that holds `needle`.
fn files_holding(root: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            stack.extend(fs::read_dir(&path).unwrap().flatten().map(|e| e.path()));
        } else if meta.is_file()
            && fs::read(&path)
                .unwrap_or_default()
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        {
            found.push(path);
        }
    }
    found
}

/// A worker with a tools repo as `o/tools` whose origin has a commit its
/// clone has not fetched, and refuses a fetch that carries no token (D-213-5):
/// the deploy takes the commit through the host's own git, which runs it with
/// the worker's token in that process's environment, and the token is left
/// in no file of the tools dir, the clone's config or yard's git config.
#[test]
fn a_commit_the_clone_lacks_is_fetched_through_the_hosts_authenticated_git() {
    let dir = temp_dir("tools-fetch");
    let (_, new) = tools_origin_that_wants_a_token(&dir, RIGHT);
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    let config = worker
        .config
        .clones
        .join(crate::ports::git::live::GLOBAL_CONFIG);
    assert!(!config.exists());

    match deploy(&mut yardd, &new, 1) {
        Message::ToolsOk { .. } => {}
        other => panic!("{other:?}"),
    }
    assert!(
        config.exists(),
        "the fetch did not run through the host's git"
    );
    let tools = worker.config.tools.as_ref().unwrap();
    let held = files_holding(tools, RIGHT);
    assert!(held.is_empty(), "the token is in {held:?}");
    for kept in [worker.config.clones.join("o/tools/.git/config"), config] {
        assert!(files_holding(&kept, RIGHT).is_empty(), "{kept:?}");
    }
    yardd.drop_connection();
}

/// On a split host the runner reads its own clone, and fetches with the
/// GitHub token the worker sends in that one call: without it the origin
/// refuses. It reaches the git process as `YARD_GIT_TOKEN`, never as a `yard`
/// token: the runner holds none of the worker's.
#[test]
fn the_runner_fetches_a_missing_tools_commit_with_the_github_token_of_that_call_only() {
    let dir = temp_dir("tools-fetch-runner");
    let (_, new) = tools_origin_that_wants_a_token(&dir, RIGHT);
    let runner = runner::Runner::new(worker_config(&dir, "127.0.0.1:1", RIGHT));
    let tree = |token: Option<&str>| {
        runner.tools_tree(
            "o/tools",
            &new,
            token.map(|t| crate::ports::job_runner::LaneToken(t.to_string())),
        )
    };
    let refused = tree(None).err().expect("no token, no fetch");
    assert!(refused.to_string().contains("refused"), "{refused}");
    assert!(tree(Some("wrong-token-of-at-least-32-bytes")).is_err());
    assert!(tree(Some(RIGHT)).is_ok());
    // Nothing the runner wrote holds it.
    assert!(files_holding(&dir.join("worker"), RIGHT).is_empty());
    let seen = fs::read_to_string(dir.join("upload-pack.log")).unwrap();
    assert!(seen.lines().count() >= 3, "{seen}");
    // The token the fetch was given is `YARD_GIT_TOKEN`, not `YARD_TOKEN`.
    assert!(
        !seen.contains(RIGHT),
        "it reached the fetch as a `yard` token: {seen}"
    );
}

/// The GitHub token a split host's worker sends the runner for a tools fetch
/// is asked of `yardd` as `yard gh-token --read-only`: what a lane's own git
/// call gets for that repo, never the worker's own conductor set, which
/// writes (D-213-5, finding 1108). The worker's `yard` token reaches only
/// that one process.
#[test]
fn the_runner_gets_a_read_only_github_token_never_the_workers_own_set() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("tools-token-read-only");
    let asked = dir.join("asked");
    let yard = dir.join("fake-yard");
    fs::write(
        &yard,
        format!(
            "#!/bin/sh\necho \"$@ token=$YARD_TOKEN git=$YARD_GIT_TOKEN\" > {asked:?}\n\
             echo ghs_readonly\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.yard = yard;
    let worker = Worker::new(config).unwrap();
    assert_eq!(worker.github_token("o/tools").unwrap(), "ghs_readonly");
    let line = fs::read_to_string(&asked).unwrap();
    assert!(
        line.starts_with("gh-token --read-only --repo o/tools "),
        "{line}"
    );
    assert!(line.contains(&format!("token={RIGHT}")), "{line}");
    assert!(!line.contains("credential"), "{line}");
}

/// With no `[tools]` in yard.toml (the order's `pin_tools` is false) a job
/// starts unpinned, however the host's worker.toml keeps tools.
#[test]
fn a_job_of_a_yardd_with_no_tools_starts_unpinned_whatever_the_host_keeps() {
    let dir = temp_dir("tools-unpinned");
    let shas = tools_repo(&dir, &[("one", "skill one")]);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_pinned(&dir);
    version_of(&deploy(&mut yardd, &shas[0], 1));

    let mut order = pinned_check(&lane, "a");
    order.pin_tools = false;
    match launched(&mut yardd, 1, "t-1-check-1000-1", order) {
        Message::Started { tools, .. } => assert_eq!(tools, None),
        other => panic!("{other:?}"),
    }
    assert!(
        fs::symlink_metadata(worker.config.state.join("t-1-check-1000-1/tools")).is_err(),
        "an unpinned job has no tools link"
    );
    let on = launched(&mut yardd, 2, "t-1-check-1000-2", pinned_check(&lane, "b"));
    assert!(
        matches!(on, Message::Started { tools: Some(_), .. }),
        "{on:?}"
    );
    fs::write(lane.join("a.go"), "").unwrap();
    fs::write(lane.join("b.go"), "").unwrap();
    finished(&mut yardd, &["t-1-check-1000-1", "t-1-check-1000-2"]);
    yardd.drop_connection();
}

/// t-905: a worker with a socket and no `url` asks `yardd` on the socket;
/// the `yard gh-token` it runs must not take `YARD_URL` or `YARD_CONFIG`
/// from the environment it inherited (a lane's: the live `yardd`). The
/// command is read, not run, so no process environment is touched.
#[test]
fn the_read_only_github_token_call_inherits_no_yard_url() {
    let dir = temp_dir("tools-token-no-url");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    assert!(config.url.is_none());
    let worker = Worker::new(config).unwrap();
    let command = worker.github_token_command("o/tools");
    let envs: std::collections::BTreeMap<_, _> = command
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.is_none()))
        .collect();
    assert_eq!(envs.get("YARD_URL"), Some(&true), "{envs:?}");
    assert_eq!(envs.get("YARD_CONFIG"), Some(&true), "{envs:?}");
}

/// t-905: a worker with a `socket` and no `url` asks that socket for the
/// read-only token itself, as the worker: no child process takes an
/// address from the environment (a lane's is the live `yardd`), and a
/// worker whose socket is not listening gets no token, not another's.
#[test]
fn a_worker_with_a_socket_asks_its_own_socket_for_the_read_only_token() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let dir = temp_dir("tools-token-socket");
    let socket = dir.join("yardd.sock");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.socket = Some(socket.clone());
    // A `yard` that would answer if it were run: it must not be.
    config.yard = dir.join("no-such-yard");
    let worker = Worker::new(config).unwrap();
    let err = worker.github_token("o/tools").unwrap_err();
    assert!(err.contains("o/tools"), "{err}");

    let listener = UnixListener::bind(&socket).unwrap();
    let served = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let output = crate::cli::Output {
            value: serde_json::Value::Null,
            text: "ghs_socket\n".to_string(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        };
        let answer = crate::service::server::Response::Ok(output);
        writeln!(&stream, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
        line
    });
    assert_eq!(worker.github_token("o/tools").unwrap(), "ghs_socket");
    let request: serde_json::Value = serde_json::from_str(&served.join().unwrap()).unwrap();
    assert_eq!(request["token"], RIGHT);
    assert_eq!(
        request["command"]["gh_token"]["read_only"], true,
        "{request}"
    );
    assert_eq!(
        request["command"]["gh_token"]["repo"], "o/tools",
        "{request}"
    );
}
