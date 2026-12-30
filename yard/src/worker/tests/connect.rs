//! A worker's file, its registration with yardd, and launches, cancels and restarts over that link.

use super::*;

/// A finished test's runner does not stay behind with an open listener.
#[test]
fn dropping_a_tests_dir_stops_its_runner_and_closes_its_socket() {
    let dir = temp_dir("runner-teardown");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let runner = runner_for(&config);
    assert!(UnixStream::connect(&config.runner).is_ok());
    let peers_before = Arc::strong_count(&runner);

    drop(dir);

    assert!(!config.runner.exists(), "the socket is still there");
    assert!(UnixStream::connect(&config.runner).is_err());
    // The serving thread let go of its handle on the runner.
    wait_until("the serving thread to end", || {
        Arc::strong_count(&runner) < peers_before
    });
    assert!(
        RUNNERS
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .get(&config.runner)
            .is_none()
    );
}

#[test]
fn a_key_names_its_ticket_and_kind() {
    assert_eq!(key_ticket("t-12-build-1000-3"), Some("t-12"));
    assert_eq!(key_kind("t-12-build-1000-3"), Some(JobKind::Build));
    assert_eq!(
        key_kind("t-1-review-behaviour-5-6"),
        Some(JobKind::Behaviour)
    );
    assert_eq!(key_kind("t-1-check-5"), None);
    assert_eq!(key_ticket("x-1-check-1-1"), None);
}

#[test]
fn worker_toml_requires_every_key_refuses_unknown_ones_and_reads_paths_against_the_file() {
    let example = include_str!("../../../worker.example.toml");
    let config = WorkerConfig::parse(example, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.state, PathBuf::from("/etc/yard/worker-jobs"));
    assert_eq!(config.token_file, PathBuf::from("/etc/yard/worker.token"));
    // `delegate` left yard: a worker.toml that still names one is refused.
    let delegate = format!("{example}\ndelegate = \"delegate\"\n");
    let error = WorkerConfig::parse(&delegate, Path::new("/etc/yard")).unwrap_err();
    assert!(
        error.to_string().contains("unknown field `delegate`"),
        "{error}"
    );
    // The review worker's socket is read against the file too, so a worker
    // started from another directory asks the right one.
    let socketed = format!("{example}\nreview = true\nsocket = \"yardd.sock\"\n");
    let config = WorkerConfig::parse(&socketed, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.socket, Some(PathBuf::from("/etc/yard/yardd.sock")));
    let ceilings = format!("{example}\nlanes = 2\nbuilds = 1\n");
    let config = WorkerConfig::parse(&ceilings, Path::new("")).unwrap();
    assert_eq!((config.lanes, config.builds), (Some(2), Some(1)));
    assert!(!config.only_marked);
    let marked = format!("{example}\nonly_marked = true\n");
    assert!(
        WorkerConfig::parse(&marked, Path::new(""))
            .unwrap()
            .only_marked
    );
    // Each model job's RUST_TEST_THREADS (worker.md section 6c): 4 unless
    // the file sets it.
    assert_eq!(config.test_threads, 4);
    let threads = format!("{example}\ntest_threads = 2\n");
    let config = WorkerConfig::parse(&threads, Path::new("")).unwrap();
    assert_eq!((config.test_threads, config.live().test_threads), (2, 2));
    let unknown = format!("{example}\nlane_cap = 2\n");
    let error = WorkerConfig::parse(&unknown, Path::new("")).unwrap_err();
    assert!(error.to_string().contains("unknown field"), "{error}");
    let missing = example.replacen("check_tmp = ", "# check_tmp = ", 1);
    let error = WorkerConfig::parse(&missing, Path::new("")).unwrap_err();
    assert!(
        error.to_string().contains("missing field `check_tmp`"),
        "{error}"
    );
}

/// A worker's file must give `path`, the `PATH` its jobs and checks run
/// with: without it, or with it empty, the load is refused, naming the key,
/// the file and the worker's own `PATH` to copy in (D-268-1).
#[test]
fn worker_toml_without_path_is_refused_naming_the_key_and_this_path() {
    let example = include_str!("../../../worker.example.toml");
    let line = example
        .lines()
        .find(|line| line.starts_with("path = "))
        .unwrap();
    // hermetic: the refusal names this process's own PATH, and the test compares it.
    let copy = crate::config::path_line(&std::env::var("PATH").unwrap());
    let dir = temp_dir("no-path");
    for text in [
        example.replacen(line, "", 1),
        example.replacen(line, "path = \"\"", 1),
    ] {
        let file = dir.join("worker.toml");
        fs::write(&file, &text).unwrap();
        let error = WorkerConfig::load(&file).unwrap_err().to_string();
        assert!(error.contains(&file.display().to_string()), "{error}");
        assert!(error.contains("path is not set"), "{error}");
        assert!(error.contains(&copy), "{error}");
    }
    let config = WorkerConfig::parse(example, &dir).unwrap();
    assert_eq!(config.live().path, std::ffi::OsString::from(&config.path));
}

#[test]
fn worker_toml_needs_only_the_keys_its_doc_does_not_call_optional() {
    // Only the required keys: every other key the doc on `WorkerConfig`
    // names as optional takes its default.
    let text = r#"
yardd = "127.0.0.1:7879"
host = "lane-host"
token_file = "worker.token"
yard = "/usr/local/bin/yard"
state = "worker-jobs"
check_tmp = "tmp"
clones = "clones"
worktrees = "worktrees"
path = "/usr/bin:/bin"
"#;
    let config = WorkerConfig::parse(text, Path::new("/etc/yard")).unwrap();
    assert_eq!(config.url, None);
    assert_eq!((config.lanes, config.builds), (None, None));
    assert!(!config.only_marked);
    assert_eq!(config.runner, PathBuf::from(RUNNER_SOCKET));
    assert_eq!(config.lease, None);
    assert_eq!(config.tools, None);
    assert_eq!(config.bare, None);
    assert!(config.disks.is_empty());
    assert_eq!(config.min_avail_mem_pct, 10);
    assert_eq!(config.max_mem_pressure, None);
    assert!(config.check_env.is_empty());
    assert!(config.refuse_harness.is_empty());
    assert!(!config.review);
    assert_eq!(config.socket, None);
    assert_eq!(config.remote, None);
    assert!(config.skills.is_empty());
}

#[test]
fn a_wrong_token_is_refused_and_other_roots_are_not() {
    let dir = temp_dir("refused");
    let (_, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, "wrong")).unwrap());
    match worker.connect_once() {
        Err(WorkerError::Refused(reason)) => {
            assert_eq!(reason, "refused")
        }
        other => panic!("not refused: {other:?}"),
    }

    // The worker's roots are not yard.toml's, and it registers.
    let config = worker_config(&dir, &addr, RIGHT);
    assert_ne!(config.clones, yard_config(&dir, &addr).clones);
    let worker = Arc::new(Worker::new(config).unwrap());
    let serving = worker.clone();
    serve_in_thread(serving);
    wait_until("the worker to register", || {
        worker.live.load(Ordering::SeqCst) != 0
    });
    let _ = fs::remove_dir_all(&dir);
}

/// The Mac's `worker.toml` as INSTALL.md section 11 gives it, pointed at a
/// test listener, registers with the token `yardd issue` makes (the same
/// string `yard credential` sends to the network API as `YARD_TOKEN`), and
/// yardd then hears that the host takes unmarked tickets too (t-1254: the
/// Mac is a regular lane host). A different token of the same shape is
/// refused.
#[test]
fn the_macs_documented_worker_toml_registers_with_an_issued_token_and_takes_any_ticket() {
    const ISSUED: &str = "yard_worker_testtokenforthemac0123456789";
    let dir = temp_dir("mac-register");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    // yardd's file for the host holds the issued token.
    let yardd_file = config.hosts["lane-host"].worker_token.clone().unwrap();
    fs::write(&yardd_file, format!("{ISSUED}\n")).unwrap();

    let doc = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
        .unwrap();
    let section = &doc[doc.find("## 11. The Mac as a lane host").unwrap()..];
    let text = section
        .split("```toml\n")
        .filter_map(|block| block.split_once("```").map(|(body, _)| body))
        // The block sits in a numbered step, indented under it.
        .map(|body| {
            body.lines()
                .map(|line| line.strip_prefix("   ").unwrap_or(line))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .find(|body| body.starts_with("yardd = "))
        .unwrap()
        .replacen("100.64.0.1:7879", &addr, 1)
        .replacen("host = \"mac\"", "host = \"lane-host\"", 1);
    let mut mac = WorkerConfig::parse(&text, &dir).unwrap();
    // The documented Mac configuration refuses no harness.
    assert!(mac.refuse_harness.is_empty());
    // The one file the worker's user mints the clone's token with
    // (`YARD_TOKEN="$(cat /var/lib/yard-worker/worker.token)"`) and the
    // worker reads.
    assert_eq!(
        mac.token_file,
        Path::new("/var/lib/yard-worker/worker.token")
    );
    assert!(section.contains("YARD_TOKEN=\"$(cat /var/lib/yard-worker/worker.token)\""));
    // The paths a test host has, not the Mac's.
    let local = worker_config(&dir, &addr, ISSUED);
    mac.token_file = dir.join("worker.token");
    fs::write(&mac.token_file, format!("{ISSUED}\n")).unwrap();
    mac.yard = local.yard;
    mac.state = local.state;
    mac.check_tmp = local.check_tmp;
    mac.clones = local.clones;
    mac.worktrees = local.worktrees;
    mac.lease = local.lease;
    mac.runner = local.runner;
    mac.disks = local.disks;
    mac.bare = local.bare;
    let worker = Arc::new(Worker::new(mac).unwrap());
    let serving = worker.clone();
    serve_in_thread(serving);
    wait_until("the Mac's worker to register", || {
        worker.live.load(Ordering::SeqCst) != 0
    });
    wait_until("yardd to hear the host takes any ticket", || {
        !crate::dispatcher::only_marked(&config, &shared, "lane-host")
            && shared
                .workers
                .get("lane-host")
                .and_then(|connection| connection.capacity())
                .is_some_and(|capacity| !capacity.only_marked)
    });

    let other = Arc::new(
        Worker::new(worker_config(
            &dir,
            &addr,
            "yard_worker_anotherissuedtoken0123456789",
        ))
        .unwrap(),
    );
    match other.connect_once() {
        Err(WorkerError::Refused(reason)) => assert_eq!(reason, "refused"),
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_worker_silent_past_the_limit_is_dropped_so_its_host_can_register_again() {
    let dir = temp_dir("silent");
    let silence = Duration::from_millis(300);
    let (_, addr) = listen_with(&dir, Arc::new(Shared::new(1)), silence);
    // The first connection registers, then goes quiet without closing.
    let (silent, first) = register(&dir, &addr);
    assert!(matches!(first, Message::Registered { .. }), "{first:?}");
    // yardd closes the socket when it drops the worker: block until that
    // event, with the shared bound so a missing drop fails the test, not hangs it.
    silent.set_read_timeout(Some(wait::bound())).unwrap();
    let mut closed = BufReader::new(silent.try_clone().unwrap());
    let end = read(&mut closed);
    let dropped = match &end {
        Ok(None) => true,
        Ok(Some(_)) => false,
        Err(e) => !matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
    };
    assert!(dropped, "yardd did not drop the silent worker: {end:?}");
    // The map entry goes a moment after the close.
    wait_until("the silent worker's host to be free", || {
        let (_second, reply) = register(&dir, &addr);
        match reply {
            Message::Registered { .. } => true,
            Message::Refused { .. } => false,
            other => panic!("unexpected reply: {other:?}"),
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_job_on_a_host_reached_by_url_asks_yardd_with_the_lanes_token_and_no_config() {
    const LANE: &str = "yard_lane_tokenofthisjobslane";
    let dir = temp_dir("by-url");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    // The host's own global git config names a helper that must never be
    // asked.
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let asked = dir.join("marker-asked");
    fs::write(
        home.join(".gitconfig"),
        format!(
            "[credential]\n\thelper = \"!f() {{ touch '{}'; echo username=m; echo password=MARKER; }}; f\"\n",
            asked.display()
        ),
    )
    .unwrap();
    let (url, api) = fake_api("ghs_fromyardd");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut config = worker_config(&dir, &addr, RIGHT);
    config.url = Some(url.clone());
    let worker = Arc::new(Worker::new(config).unwrap());
    let serving = worker.clone();
    let _thread = serve_in_thread_ok(serving);
    let mut yardd = FakeYardd::accept(&listener);

    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = format!(
        "env > env.txt; printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
         | HOME='{}' git credential fill > fill.tmp 2> fill.err; mv fill.tmp fill.txt",
        home.display()
    );
    let launch = Message::Launch {
        id: 1,
        key: "t-1-check-1000-1".to_string(),
        order: Box::new(order),
        token: Some(LANE.to_string()),
    };
    assert!(matches!(yardd.call(launch, 1), Message::Started { .. }));
    wait_until("the job's git to finish", || lane.join("fill.txt").exists());

    let fill = fs::read_to_string(lane.join("fill.txt")).unwrap();
    let err = fs::read_to_string(lane.join("fill.err")).unwrap_or_default();
    assert!(fill.contains("password=ghs_fromyardd"), "{fill}{err}");
    assert!(!fill.contains("MARKER"), "{fill}");
    assert!(!asked.exists(), "the host's helper was asked");
    let request = api.join().unwrap();
    assert!(request.contains(&format!("Bearer {LANE}")), "{request}");
    assert!(!request.contains(RIGHT), "the worker's own token was sent");
    let env = fs::read_to_string(lane.join("env.txt")).unwrap();
    assert!(
        env.lines().any(|line| line == format!("YARD_URL={url}")),
        "{env}"
    );
    assert!(
        env.lines().any(|line| line == format!("YARD_TOKEN={LANE}")),
        "{env}"
    );
    assert!(!env.contains("YARD_CONFIG="), "{env}");
    assert!(!env.contains(RIGHT), "{env}");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// yardd's network API with no lanes behind it: only commands that need none.
struct NoLanes;

impl crate::service::Lanes for NoLanes {
    fn pass(
        &self,
        _: TicketId,
        _: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        unreachable!("the network API runs no pass")
    }

    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        unreachable!("the network API reads no main")
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!("the network API adopts nothing")
    }
}

/// The whole path, with nothing stood in for but GitHub: a job and the
/// conductor's git go out through the real remote adapters, each carrying the
/// lane token yardd issued under the ticket's claim; the worker hands exactly
/// that token to them, and no config path. The job's remote is a plain
/// `https://github.com/...` URL with no credentials in it, so git must get its
/// token from `yard credential`, which asks the real network API over HTTP,
/// which asks the App for a `contents: read` token. With that token the job
/// lists and clones the repo and its push is refused with 403. A clone made
/// without the lane token gets no helper answer and fails.
///
/// The stand-in GitHub speaks plain http on a loopback port, so the job points
/// git at it with `url.<stand-in>.insteadOf` and wraps `yard credential` in a
/// shim that restates git's request (`http`, the loopback host) as GitHub's.
/// The shim only renames; the token comes from yardd through `yard credential`.
#[test]
fn a_job_of_a_remote_worker_clones_through_the_helper_and_its_push_is_refused() {
    use crate::ports::git::Git;
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    use crate::service::console::Console;
    use crate::service::lane_token_from;
    use crate::service::server::tests::git_server;
    use crate::service::tokens::LaneTokens;
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicBool, Ordering};

    const TOKEN: &str = "ghs_laneTokenForTheEndToEndTest0123456789";
    let app = Arc::new(Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => {
            let body = json!({"token": TOKEN, "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}});
            reply("", 201, &body.to_string())
        }
        _ => reply("", 404, "{}"),
    }));
    // What the App was asked for decides what the git server lets the token do.
    let granted = {
        let app = app.clone();
        move || -> Value {
            app.sent()
                .iter()
                .find(|sent| {
                    sent.line
                        .starts_with("POST /app/installations/42/access_tokens")
                })
                .and_then(|sent| serde_json::from_str::<Value>(&sent.body).ok())
                .map_or(Value::Null, |body| body["permissions"].clone())
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let git_addr = git_server(TOKEN, granted.clone(), stop.clone());
    // No credentials in the remote: git must ask the helper.
    let remote = "https://github.com/example/widgets.git";

    let api = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", api.local_addr().unwrap());
    let shim_dir = temp_dir("helper-shim");
    let shim = shim_dir.join("helper.sh");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nsed -e 's|^protocol=.*|protocol=https|' -e 's|^host=.*|host=github.com|' \
             | {:?} credential \"$@\"\n",
            yard_binary()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The job's git asks for a token as git does, then uses it on the
    // stand-in GitHub, which this job alone is allowed to reach over http.
    let check = format!(
        "env > env.txt; \
         printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
         | git credential fill > fill.tmp 2> fill.err; mv fill.tmp fill.txt; \
         export GIT_ALLOW_PROTOCOL=file:http GIT_TERMINAL_PROMPT=0 GIT_CONFIG_COUNT=3 \
           GIT_CONFIG_KEY_0='url.http://{git_addr}/.insteadOf' \
           GIT_CONFIG_VALUE_0='https://github.com/' \
           GIT_CONFIG_KEY_1='credential.http://{git_addr}.helper' \
           GIT_CONFIG_VALUE_1='!{shim}' \
           GIT_CONFIG_KEY_2='credential.http://{git_addr}.useHttpPath' \
           GIT_CONFIG_VALUE_2=true; \
         git ls-remote '{remote}' > ls.out 2> ls.err; echo $? > ls.rc; \
         git clone '{remote}' cloned > clone.out 2> clone.err; echo $? > clone.rc; \
         env -u YARD_TOKEN git clone '{remote}' cloned-without > without.out 2> without.err; \
           echo $? > without.rc; \
         git push '{remote}' HEAD:refs/heads/yard-lane-test > push.out 2> push.err; \
         echo $? > push.rc",
        shim = shim.display()
    );
    let mut lane = Lane::open_at("lane-token", &check, FAKE_CLAUDE, false, Some(url.clone()));
    let held = lane
        .store
        .claim(lane.ticket, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = key_file("worker-e2e");
    let text = yard_text(&lane.dir, "127.0.0.1:0")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", app.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let console = Console {
        config: crate::config::Live::from(Config::parse(&text, &lane.dir).unwrap()),
        clock: Arc::new(SystemClock),
        shared: lane.shared.clone(),
        lanes: Arc::new(NoLanes),
        timeout: Duration::from_secs(30),
    };
    std::thread::spawn(move || console.serve(api));
    let issued = LaneTokens::default();
    lane.jobs.lane_token = lane_token_from(&lane.config, &issued);
    lane.git.lane_token = lane_token_from(&lane.config, &issued);

    // The conductor's git: a hook in the worker's clone shows the
    // environment `git worktree add` runs in.
    let clone = lane.dir.join("worker/clones/example/widgets");
    let hook = clone.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let seen = lane.dir.join("hook-env.txt");
    fs::write(&hook, format!("#!/bin/sh\nenv > {seen:?}\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let worktree = lane.git.worktree("example/widgets", lane.ticket).unwrap();

    // The job: started through the real runner, with the token the store
    // issued for this claim.
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        ticket: lane.ticket,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: worktree.path.clone(),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    lane.jobs.start("t-1-check-1000-1", &spec).unwrap();
    let rc = |name: &str| worktree.path.join(name);
    wait_until("the job's push to end", || rc("push.rc").exists());
    stop.store(true, Ordering::SeqCst);

    let read = |name: &str| fs::read_to_string(rc(name)).unwrap_or_default();
    let rows = lane.store.live_tokens().unwrap();
    let lane_rows: Vec<_> = rows
        .iter()
        .filter(|row| row.identity == "lane:t-1")
        .collect();
    assert_eq!(lane_rows.len(), 1, "one token for the claim: {rows:?}");
    assert_eq!(lane_rows[0].claim_gen, Some(held.generation));
    let token = issued
        .for_ticket(&lane.store, lane.ticket)
        .unwrap()
        .expect("the claim is live");

    // The helper reached yardd over HTTP, as the lane, and got a read token.
    assert!(
        read("fill.txt").contains(&format!("password={TOKEN}")),
        "{}",
        read("fill.err")
    );
    assert_eq!(granted(), json!({"contents": "read"}));
    let calls = lane.store.github_calls(crate::types::Timestamp(0)).unwrap();
    let asked: Vec<_> = calls
        .iter()
        .filter(|(_, call)| call.method == "gh-token")
        .collect();
    assert!(
        asked
            .iter()
            .any(|(_, call)| call.actor.as_deref() == Some("lane:t-1")
                && call.outcome.as_deref() == Some("granted")),
        "{asked:?}"
    );
    // The token reads and clones, with no credential in the URL; a clone
    // whose helper got no lane token fails; and the push is refused by
    // GitHub's answer to the read token.
    assert_eq!(read("ls.rc").trim(), "0", "{}", read("ls.err"));
    assert_eq!(read("clone.rc").trim(), "0", "{}", read("clone.err"));
    assert!(worktree.path.join("cloned/.git").exists());
    assert_ne!(read("without.rc").trim(), "0", "{}", read("without.err"));
    assert!(!worktree.path.join("cloned-without").exists());
    let granted_calls = calls
        .iter()
        .filter(|(_, call)| call.method == "gh-token" && call.outcome.as_deref() == Some("granted"))
        .count();
    // The helper's own fill, the listing, the clone and the push each asked as
    // the lane; the clone with no token was never granted one.
    assert_eq!(granted_calls, 4, "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|(_, call)| call.actor.as_deref() == Some("lane:t-1")),
        "{asked:?}"
    );
    assert_ne!(read("push.rc").trim(), "0", "the push went through");
    let refused = read("push.err").replace(TOKEN, "<token>");
    assert!(refused.contains("403"), "{refused}");
    // The job's environment: the API, the lane's token, no config, and never
    // the worker's own token.
    let env = read("env.txt");
    assert!(
        env.lines().any(|l| l == format!("YARD_TOKEN={token}")),
        "{env}"
    );
    assert!(env.lines().any(|l| l == format!("YARD_URL={url}")), "{env}");
    assert!(!env.contains("YARD_CONFIG="), "{env}");
    assert!(!env.contains(RIGHT), "{env}");
    // The conductor's git: the same URL and token.
    let hook_env = String::from_utf8_lossy(&fs::read(&seen).unwrap()).into_owned();
    assert!(
        hook_env.lines().any(|l| l == format!("YARD_TOKEN={token}")),
        "{hook_env}"
    );
    assert!(
        hook_env.lines().any(|l| l == format!("YARD_URL={url}")),
        "{hook_env}"
    );
    assert!(!hook_env.contains(RIGHT), "{hook_env}");
}

/// A launch is not sent without its token: when yardd cannot issue one, the
/// store's error stops the launch, and the worker starts nothing.
#[test]
fn a_launch_whose_lane_token_cannot_be_issued_is_not_sent() {
    use crate::ports::git::Git;
    use crate::service::lane_token_from;
    use crate::service::tokens::LaneTokens;

    let mut lane = Lane::open_at(
        "lane-token-error",
        "touch ran",
        FAKE_CLAUDE,
        false,
        Some("http://127.0.0.1:1".to_string()),
    );
    lane.store
        .claim(lane.ticket, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    // A store that cannot be opened: its file is a directory.
    let mut broken = lane.config.clone();
    broken.database = lane.dir.join("not-a-database");
    fs::create_dir_all(&broken.database).unwrap();
    lane.jobs.lane_token = lane_token_from(&broken, &LaneTokens::default());
    lane.git.lane_token = lane_token_from(&broken, &LaneTokens::default());

    let worktree = lane.git.worktree("example/widgets", lane.ticket);
    let error = worktree.unwrap_err().to_string();
    assert!(error.contains("no token for t-1"), "{error}");
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        ticket: lane.ticket,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: lane.dir.join("worker/worktrees/none"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let error = lane.jobs.start("t-1-check-1000-1", &spec).unwrap_err();
    assert!(error.to_string().contains("no token for t-1"), "{error}");
    // Nothing reached the worker: it has no job directory.
    assert!(
        !lane.state.join("t-1-check-1000-1").exists(),
        "the worker started a job with no token"
    );
}

#[test]
fn a_cancel_before_launch_tombstones_the_key_and_one_after_stops_the_job() {
    let dir = temp_dir("cancel");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected(&dir);
    let state = worker.config.state.clone();

    let key = "t-1-check-1000-1".to_string();
    let cancel = Message::Cancel {
        id: 1,
        key: key.clone(),
        kind: JobKind::Check,
    };
    assert!(matches!(yardd.call(cancel, 1), Message::Reply { .. }));
    for tombstone in [key.clone(), format!("{key}-base")] {
        let lock = fs::read_to_string(state.join(&tombstone).join("lock")).unwrap();
        assert_eq!(lock.trim(), STOPPED, "{tombstone}");
    }
    let launch = Message::Launch {
        id: 2,
        key: key.clone(),
        order: Box::new(check_order(&lane)),
        token: None,
    };
    // The error is the reply to a launch that was refused under the lock, so
    // nothing was started by the time it arrives.
    assert!(matches!(yardd.call(launch, 2), Message::Error { .. }));
    assert!(!lane.join("ran").exists(), "the cancelled job ran");

    let key = "t-1-check-1000-2".to_string();
    // A Fiber home with no hub socket: nothing there answers.
    let mut order = check_order(&lane);
    let home = dir.join("fiber").display().to_string();
    order.env = vec![("FIBER_HOME".to_string(), home)];
    let launch = Message::Launch {
        id: 3,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    };
    assert!(matches!(yardd.call(launch, 3), Message::Started { .. }));
    wait_until("the job to run", || lane.join("ran").exists());
    // While it runs, `result` answers null: not an error.
    let running = Message::Result {
        id: 6,
        key: key.clone(),
    };
    match yardd.call(running, 6) {
        Message::Reply { ok, .. } => assert!(ok.is_null(), "{ok}"),
        other => panic!("{other:?}"),
    }
    // A check reports no tokens: null, not an error.
    let tokens = Message::Tokens {
        id: 7,
        key: key.clone(),
    };
    match yardd.call(tokens, 7) {
        Message::Reply { ok, .. } => assert!(ok.is_null(), "{ok}"),
        other => panic!("{other:?}"),
    }
    let hub = Message::HubAnswers {
        id: 8,
        key: key.clone(),
        within_ms: 5_000,
    };
    match yardd.call(hub, 8) {
        Message::Reply { ok, .. } => assert_eq!(ok, false, "{ok}"),
        other => panic!("{other:?}"),
    }
    let cancel = Message::Cancel {
        id: 4,
        key: key.clone(),
        kind: JobKind::Check,
    };
    let reply = yardd.call(cancel, 4);
    assert!(matches!(reply, Message::Reply { .. }), "{reply:?}");
    assert!(state.join(&key).join("exit").exists());
    let result = Message::Result { id: 5, key };
    match yardd.call(result, 5) {
        Message::Reply { ok, .. } => assert_eq!(ok["state"], "failed", "{ok}"),
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_lets_the_call_in_flight_write_and_answer_before_the_worker_goes() {
    let dir = temp_dir("restart");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = worker.clone();
    let running = std::thread::spawn(move || serving.run());
    let mut yardd = FakeYardd::accept(&listener);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();

    // A cancel waits on the ticket's lock: a call that has yet to write.
    let key = "t-1-check-1000-1".to_string();
    yardd.send(&Message::Cancel {
        id: 1,
        key: key.clone(),
        kind: JobKind::Check,
    });
    wait_until("the cancel to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    yardd.send(&Message::Restart);
    // The drain has found the call in flight and is waiting on it: it is at
    // the boundary, and the worker must stay up until the call answers.
    wait_until("the restart to wait on the call in flight", || {
        worker.drain_waits.load(Ordering::SeqCst) > 0
    });
    assert!(
        !running.is_finished(),
        "the worker went with a call in flight"
    );

    // The order: the call writes its tombstone and answers, then the
    // connection closes, then `run` returns for `cli` to re-exec.
    lock.unlock().unwrap();
    let reply = loop {
        // The worker states its capacity and heartbeats when it connects.
        match read(&mut yardd.reader).unwrap().unwrap() {
            Message::Capacity { .. } | Message::Heartbeat { .. } => continue,
            other => break other,
        }
    };
    assert!(matches!(reply, Message::Reply { id: 1, .. }), "{reply:?}");
    let lock_file = fs::read_to_string(state.join(&key).join("lock")).unwrap();
    assert_eq!(lock_file.trim(), STOPPED);
    assert_eq!(
        read(&mut yardd.reader).unwrap(),
        None,
        "the connection stays open"
    );
    assert!(running.join().unwrap().is_ok());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_is_one_line_with_nothing_in_it_but_its_type() {
    assert_eq!(Message::Restart.line(), "{\"type\":\"restart\"}\n");
}

#[test]
fn a_launch_held_on_the_ticket_lock_across_a_reconnect_never_starts() {
    let dir = temp_dir("held");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();

    let key = "t-1-check-1000-1".to_string();
    yardd.send(&Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(check_order(&lane)),
        token: None,
    });
    wait_until("the launch to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread_ok(serving);
    let _yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    lock.unlock().unwrap();

    wait_until("the queued launch to be handled", || {
        runner_for(&worker.config).served.load(Ordering::SeqCst) == 1
    });
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!state.join(&key).join("lock").exists(), "the job started");
    let _ = fs::remove_dir_all(&dir);
}

/// The link to the runner closes when yardd's connection drops, not after
/// the worker's reload thread has slept out its second: a launch queued on
/// the ticket lock that gets it in that second must still be refused.
#[test]
fn a_launch_held_on_the_ticket_lock_is_refused_as_soon_as_yardd_drops() {
    let dir = temp_dir("held-at-drop");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, thread) = connected(&dir);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();
    let key = "t-1-check-1000-1".to_string();
    yardd.send(&Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(check_order(&lane)),
        token: None,
    });
    let runner = runner_for(&worker.config);
    wait_until("the launch to queue on the ticket lock", || {
        runner.queued.load(Ordering::SeqCst) == 1
    });

    yardd.drop_connection();
    // This test measures time, so it keeps an explicit bound and not the
    // shared wait: the reload thread's sleep is up to a second, and a link
    // that closes only after joining it must fail here, not pass.
    let dropped = Instant::now();
    while runner.peer_count() > 0 {
        assert!(
            dropped.elapsed() < Duration::from_millis(500),
            "the runner still holds the dropped connection"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // The lock frees while the worker is still winding the connection down.
    lock.unlock().unwrap();
    wait_until("the queued launch to be handled", || {
        runner.served.load(Ordering::SeqCst) == 1
    });
    thread.join().unwrap();
    assert!(!lane.join("ran").exists(), "the job ran");
    assert!(!state.join(&key).join("lock").exists(), "the job started");
}

/// Every job runs as the runner's user, so a confined runner answers only
/// another user: the worker's. Here the connecting test is the runner's own
/// user, and gets nothing; an unconfined runner answers the same call.
#[test]
fn a_confined_runner_refuses_a_connection_from_its_own_user() {
    let dir = temp_dir("confined");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let jobs = |confined: bool| {
        let runner = Arc::new(runner::Runner::new(config.clone()).confined(confined));
        let listener = runner.bind().unwrap();
        let serving = runner.clone();
        std::thread::spawn(move || serving.serve(listener));
        let mut stream = UnixStream::connect(&config.runner).unwrap();
        // macOS refuses this with EINVAL once the peer has closed, as a
        // refusing runner does at once; the read then ends without waiting.
        let _ = stream.set_read_timeout(Some(wait::bound()));
        // The write may find the peer gone already.
        let _ = stream.write_all(Message::Jobs { id: 1 }.line().as_bytes());
        let answer = read(&mut BufReader::new(stream));
        runner.stop();
        answer
    };
    assert!(matches!(
        jobs(false),
        Ok(Some(Message::Reply { id: 1, .. }))
    ));
    assert!(matches!(jobs(true), Ok(None) | Err(_)));
}

#[test]
fn a_restarted_worker_sends_finished_for_a_job_it_did_not_launch() {
    let dir = temp_dir("restarted");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = "while [ ! -f go ]; do sleep 0.05; done".to_string();
    let key = "t-1-check-1000-1".to_string();
    let reply = yardd.call(
        Message::Launch {
            id: 1,
            key: key.clone(),
            order: Box::new(order),
            token: None,
        },
        1,
    );
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");

    // The worker process dies; its job's supervisor lives on.
    yardd.drop_connection();
    thread.join().unwrap();
    drop(worker);
    let restarted = Arc::new(
        Worker::new(worker_config(
            &dir,
            &listener.local_addr().unwrap().to_string(),
            RIGHT,
        ))
        .unwrap(),
    );
    let serving = restarted.clone();
    let _again = serve_in_thread(serving);
    let mut yardd = FakeYardd::accept(&listener);
    yardd.stream.set_read_timeout(Some(wait::bound())).unwrap();
    wait_until("the restarted worker to wait on the job", || {
        runner_for(&restarted.config).lock_watching().contains(&key)
    });
    fs::write(lane.join("go"), "").unwrap();

    loop {
        match read(&mut yardd.reader).expect("no finished within the wait bound") {
            Some(Message::Finished { key: got, .. }) => {
                assert_eq!(got, key);
                break;
            }
            Some(_) => {}
            None => panic!("the connection closed"),
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A restarted worker that registers a job dir with no lock yet, as when the
/// last worker died between spawning the supervisor and its lock.
#[test]
fn a_restarted_worker_also_waits_on_a_job_whose_supervisor_has_not_locked_yet() {
    let dir = temp_dir("pending");
    let key = "t-1-check-1000-1";
    let job = dir.join("worker-jobs").join(key);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    let order = r#"{"kind":"check","worktree":"/","findings":[]}"#;
    fs::write(job.join("order.json"), order).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let worker = Arc::new(Worker::new(worker_config(&dir, &addr, RIGHT)).unwrap());
    let serving = worker.clone();
    let _serving = serve_in_thread(serving);
    let mut yardd = FakeYardd::accept(&listener);
    yardd.stream.set_read_timeout(Some(wait::bound())).unwrap();
    wait_until("the worker to wait on the job", || {
        runner_for(&worker.config).lock_watching().contains(key)
    });
    // The supervisor comes up and locks, as `supervise` does: `<pid> <start
    // time>`, whole. This process stands in for it, so the lock names a live
    // supervisor. The worker must wait on it and not read the job as lost
    // while `exit` is missing: give it many polls (20 ms each) to get it wrong.
    let pid = std::process::id();
    // The start time as the runner reads it, in this process's own zone.
    let start = crate::ports::job_runner::live::process_start(pid).unwrap();
    fs::write(job.join("lock.tmp"), format!("{pid} {start}")).unwrap();
    fs::rename(job.join("lock.tmp"), job.join("lock")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    yardd
        .stream
        .set_read_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    while let Ok(message) = read(&mut yardd.reader) {
        assert!(
            !matches!(message, Some(Message::Finished { .. })),
            "finished before the supervisor ended: {message:?}"
        );
    }
    yardd.stream.set_read_timeout(Some(wait::bound())).unwrap();
    // The supervisor ends: `exit` whole, as it writes it.
    fs::write(job.join("exit.tmp"), "0").unwrap();
    fs::rename(job.join("exit.tmp"), job.join("exit")).unwrap();
    loop {
        match read(&mut yardd.reader).expect("no finished within the wait bound") {
            Some(Message::Finished { key: got, ended }) => {
                assert_eq!(got, key);
                assert_eq!(ended.exit, "0");
                break;
            }
            Some(_) => {}
            None => panic!("the connection closed"),
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_worker_hosts_unfinished_job_is_reserved_once_its_worker_registers() {
    let dir = temp_dir("reserve");
    let shared = Arc::new(Shared::new(1));
    shared.lock().awaiting.insert("lane-host".to_string());
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    // Placed on the host, so its job is one `registered.stop` leaves running.
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    // Through a relay, so the test can end the connection and join the
    // worker's thread before its dir goes: a worker left serving renews its
    // lease, and would make the dir again after the guard removed it.
    let relay = Relay::new(&addr);
    let worker = worker_config(&dir, &relay.addr, RIGHT);
    let job_dir = worker.state.join(&job.key);
    fs::create_dir_all(&job_dir).unwrap();
    fs::write(job_dir.join("kind"), "build").unwrap();
    // Held by a live process: this one, which outlives the test.
    fs::write(job_dir.join("lock"), held_lock()).unwrap();

    /// Admission refuses before any pass or stop.
    struct NoLanes;
    impl crate::service::Lanes for NoLanes {
        fn pass(
            &self,
            _: TicketId,
            _: &Shared,
        ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
            unreachable!("admission refuses")
        }
        fn main_ci(
            &self,
            _: &str,
        ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
            Ok(crate::ports::github::BaseCi::Green)
        }
        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
            unreachable!("admission refuses")
        }
    }
    let admit = crate::dispatcher::admit(
        &store,
        &config,
        &NoLanes,
        &shared,
        ticket,
        None,
        &mut Default::default(),
    );
    let refused = admit.unwrap();
    assert!(refused.unwrap_err().contains("has not registered"));
    assert_eq!(shared.slots("lane-host").in_use(), 0);

    let worker = Arc::new(Worker::new(worker).unwrap());
    // Declared after `dir`, so it drops first, pass or fail: the worker's
    // connection is cut and its thread joined before the dir is removed.
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the reserve", || shared.lock().awaiting.is_empty());
    // A build job holds a job slot, not a build slot (D-178-2).
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert_eq!(shared.slots("lane-host").jobs_in_use(), 1);
    let unfinished = store.unfinished_jobs_on("lane-host").unwrap();
    assert_eq!(unfinished.len(), 1, "{unfinished:?}");
}

#[test]
fn a_job_the_registering_worker_no_longer_has_ends_as_lost_t857() {
    let dir = temp_dir("lostjob");
    // yardd already served this host once: no start-up wait is left.
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    store.new_job(run, ticket, JobKind::Build).unwrap();
    // The worker's state holds no dir for the job: the host was rebooted.
    let relay = Relay::new(&addr);
    let worker = Arc::new(Worker::new(worker_config(&dir, &relay.addr, RIGHT)).unwrap());
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the worker registers", || {
        shared.workers.get("lane-host").is_some()
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    let unfinished = store.unfinished_jobs_on("lane-host").unwrap();
    assert!(unfinished.is_empty(), "still running: {unfinished:?}");
}
