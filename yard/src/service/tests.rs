use super::daemon::{bind_new, check_trust, load_keys_in};
use super::tokens::LaneTokens;
use super::*;
use crate::dispatcher;
use crate::ports::clock::SystemClock;
use crate::ports::git::live::LiveGit;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = crate::testing::temp_path(&format!("bind-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn yardd_will_not_start_without_a_key_credential_systemd_loaded() {
    let dir = temp_dir("credentials");
    let text = crate::config::testing::full("yard.db").replacen(
        "key_path = \"keys/agents.pem\"",
        "key_credential = \"agents.pem\"",
        1,
    );
    let config = Config::parse(&text, &dir).unwrap();
    let unset = load_keys_in(&config, None).unwrap_err();
    assert!(unset.contains("$CREDENTIALS_DIRECTORY is unset"), "{unset}");
    let missing = load_keys_in(&config, Some(&dir)).unwrap_err();
    assert!(missing.contains("[github.agents] key "), "{missing}");
    // There, and no key to sign with: not PEM, cut short, or not an RSA key.
    let key = crate::ports::github::live::tests::key_file("start");
    let pem = std::fs::read_to_string(&*key).unwrap();
    // The first line and whole lines of base64, so it decodes.
    let cut: Vec<&str> = pem.lines().take(10).collect();
    for (text, why) in [
        ("garbage", "not a PEM file"),
        (&cut.join("\n"), "not an RSA private key"),
        (
            "-----BEGIN PRIVATE KEY-----\nZ2FyYmFnZQ==\n-----END PRIVATE KEY-----\n",
            "not an RSA private key",
        ),
    ] {
        std::fs::write(dir.join("agents.pem"), text).unwrap();
        let malformed = load_keys_in(&config, Some(&dir)).unwrap_err();
        assert!(malformed.contains("[github.agents] key "), "{malformed}");
        assert!(malformed.contains(why), "{malformed}");
    }
    std::fs::write(dir.join("agents.pem"), &pem).unwrap();
    assert_eq!(load_keys_in(&config, Some(&dir)).unwrap(), ["agents"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// setup.md section 8, the table's cases, at the key load.
#[test]
fn yardd_needs_a_key_only_where_one_is_configured() {
    use crate::config::testing::{full, unconnected};
    let dir = temp_dir("unconnected");
    let load = |text: &str, credentials: &Path| {
        let config = Config::parse(text, &dir).unwrap();
        load_keys_in(&config, Some(credentials))
    };
    let github = full("yard.db");
    let start = github.find("[repos.").unwrap();
    let end = github.find("[hosts.").unwrap();
    let no_repo = format!("{}[repos]\n{}", &github[..start], &github[end..]);
    // No repo, and `key_path` names files that do not exist: not read.
    assert_eq!(load(&no_repo, &dir).unwrap(), Vec::<String>::new());
    // No `[github]`: there is no key to read.
    assert_eq!(
        load(&unconnected(&github), &dir).unwrap(),
        Vec::<String>::new()
    );
    // A credential with no file.
    let credentials = no_repo
        .replacen(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"agents.pem\"",
            1,
        )
        .replacen(
            "key_path = \"keys/reviewer.pem\"",
            "key_credential = \"reviewer.pem\"",
            1,
        );
    let missing = load(&credentials, &dir).unwrap_err();
    assert!(missing.contains("[github.agents] key "), "{missing}");
    // What `yardd.service` gives where the file is not there.
    let key = crate::ports::github::live::tests::key_file("unconnected");
    std::fs::copy(&*key, dir.join("agents.pem")).unwrap();
    std::fs::write(dir.join("reviewer.pem"), "not-connected\n").unwrap();
    // One App: the key it has not is not asked for.
    let start = credentials.find("[github.reviewer]").unwrap();
    let end = credentials.find("[jobs]").unwrap();
    let one = format!("{}{}", &credentials[..start], &credentials[end..]);
    assert_eq!(load(&one, &dir).unwrap(), ["agents"]);
    let missing = load(&credentials, &dir).unwrap_err();
    for said in [
        "[github.reviewer] the key file is missing",
        "put reviewer.pem in /etc/yard/credentials",
    ] {
        assert!(missing.contains(said), "{missing}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// identities.md section 5: one App with a repo runs only with review trust
/// on; two Apps, or no repo yet, start as before.
#[test]
fn yardd_will_not_start_one_app_with_a_repo_before_review_trust_is_on() {
    let dir = temp_dir("one-app");
    let two = crate::config::testing::full("yard.db")
        .replacen("enforce = \"off\"", "enforce = \"on\"", 1)
        .replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let cut = |text: &str, from: &str, to: &str, with: &str| {
        let (start, end) = (text.find(from).unwrap(), text.find(to).unwrap());
        format!("{}{with}{}", &text[..start], &text[end..])
    };
    let one = cut(&two, "[github.reviewer]", "[jobs]", "");
    let no_repo = cut(&one, "[repos.", "[hosts.", "[repos]\n");
    let parse = |text: &str| Config::parse(text, &dir).unwrap();
    let (one, two, no_repo) = (parse(&one), parse(&two), parse(&no_repo));
    let store = Store::open_configured(&one, Arc::new(SystemClock)).unwrap();

    let refused = check_trust(&one, &store).unwrap_err();
    for said in ["one App", "review trust is off", "yard review trust-on"] {
        assert!(refused.contains(said), "{refused}");
    }
    assert_eq!(check_trust(&two, &store), Ok(()));
    assert_eq!(check_trust(&no_repo, &store), Ok(()));

    store.trust_reviews("admin").unwrap();
    assert_eq!(check_trust(&one, &store), Ok(()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn yardd_will_not_start_without_its_briefs() {
    let dir = temp_dir("briefs");
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, &dir).unwrap();
    let error = check_install(&config).unwrap_err().to_string();
    assert!(error.contains("[jobs] briefs review.md: "), "{error}");
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = text.replacen("\"briefs\"", &format!("{briefs:?}"), 1);
    let config = Config::parse(&text, &dir).unwrap();
    assert!(check_install(&config).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_socket_appearing_after_the_check_is_not_replaced() {
    let dir = temp_dir("race");
    let socket = dir.join("yardd.sock");
    let first = bind(&socket, None).unwrap();
    // The second yardd passed its check before the first bound.
    assert!(matches!(
        bind_new(&socket, None),
        Err(ServiceError::Running(_))
    ));
    let _client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    first.set_nonblocking(true).unwrap();
    assert!(first.accept().is_ok(), "the first yardd lost its socket");
    let _ = std::fs::remove_dir_all(&dir);
}

/// With `[service] socket_group` the socket is 0660 in that group, a
/// directory made for it is 0711, and nothing but the socket is left in
/// it (identities.md section 3, D-62-1 5).
#[test]
fn a_socket_group_gives_the_socket_its_group_and_leaves_only_the_socket() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = temp_dir("group");
    let socket = dir.join("run").join("yardd.sock");
    // A group this process may give a file: its own.
    // SAFETY: no preconditions.
    let gid = unsafe { libc::getegid() };
    let group = crate::accounts::group_name(gid).unwrap();
    let _listener = bind(&socket, Some(&group)).unwrap();
    let meta = std::fs::symlink_metadata(&socket).unwrap();
    assert_eq!(meta.mode() & 0o7777, 0o660);
    assert_eq!(meta.gid(), gid);
    let run = std::fs::metadata(dir.join("run")).unwrap();
    assert_eq!(run.permissions().mode() & 0o7777, 0o711);
    let left: Vec<_> = std::fs::read_dir(dir.join("run"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["yardd.sock"]);
    std::os::unix::net::UnixStream::connect(&socket).unwrap();

    // Without it, a directory made for the socket is 0750, as before.
    let plain = dir.join("plain").join("yardd.sock");
    let _plain = bind(&plain, None).unwrap();
    let made = std::fs::metadata(dir.join("plain")).unwrap();
    assert_eq!(made.permissions().mode() & 0o7777, 0o750);

    let missing = bind(&dir.join("other.sock"), Some("no-such-group-yard-test"));
    assert!(
        matches!(&missing, Err(ServiceError::SocketGroup(name)) if name == "no-such-group-yard-test")
    );
    assert!(!dir.join("other.sock").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_socket_path_near_the_address_limit_still_binds() {
    // A short base, whatever `TMPDIR` is, leaves room to pad.
    let dir = PathBuf::from(format!("/tmp/yard-bind-{}-long", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // sun_path holds 108 bytes on Linux and 104 on macOS, its
    // terminating NUL included.
    let longest = if cfg!(target_os = "linux") { 107 } else { 103 };
    let name = "yardd.sock";
    let pad = longest - dir.as_os_str().len() - 2 - name.len();
    let socket = dir.join("d".repeat(pad)).join(name);
    assert_eq!(socket.as_os_str().len(), longest);
    let _listener = bind(&socket, None).unwrap();
    std::os::unix::net::UnixStream::connect(&socket).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adopt_reads_a_remote_hosts_worktree_through_its_worker() {
    use crate::ports::git::Worktree;
    let dir = temp_dir("adopt-git");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let config = Config::parse(&text, &dir).unwrap();
    let host = config.service.host.clone();
    assert!(config.remote(&host));
    let lanes = LiveLanes {
        config: config.into(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    // No worker is connected, and no such path exists here: the call
    // goes to the worker (and finds the host down), it does not read
    // yardd's own disk.
    let worktree = Worktree {
        path: dir.join("not-on-this-machine"),
        branch: "yard/t-1".to_string(),
    };
    let git = lanes.git(&host, LiveGit::new(&dir, &dir)).unwrap();
    let error = git.current_head(&worktree).unwrap_err();
    assert!(matches!(error, PortError::HostDown { .. }), "{error}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_pass_store_can_start_roles_even_when_its_lane_worker_is_disconnected() {
    let dir = temp_dir("pass-store");
    let charter = dir.join("charter.md");
    std::fs::write(&charter, "# Flywheel\n## May decide\n").unwrap();
    let roles = format!(
        "{}\n[roles.flywheel]\ncharter = {:?}\nmax_tokens_per_day = 100\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
        crate::config::testing::authority(&dir),
        charter.display().to_string()
    );
    let local = crate::config::testing::full("yard.db") + &roles;
    // The same service host, run by a worker no one has connected.
    let remote = local
        .replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let lanes = |text: &str| LiveLanes {
        config: crate::config::Live::from(crate::config::testing::parse(text, &dir).unwrap()),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    let shared = Shared::new(1);
    let store = |lanes: LiveLanes| lanes.pass_store(&lanes.config.get(), &shared).unwrap();
    assert!(store(lanes(&local)).can_start("flywheel").unwrap());
    let lanes = lanes(&remote);
    // A lane job still needs the disconnected worker (covered by the git
    // routing test above). Activations read the local runner without it.
    assert!(
        lanes
            .activation_jobs()
            .unwrap()
            .find("t-0-activation-1000-1")
            .unwrap()
            .is_none()
    );
    assert!(store(lanes).can_start("flywheel").unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stopping_a_cross_host_check_contacts_its_execution_host() {
    use crate::ports::job_runner::JobKind;
    let dir = temp_dir("stop-cross-host-check");
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    store
        .append_event(
            id,
            dispatcher::PLACED,
            &serde_json::json!({"host": config.service.host}),
        )
        .unwrap();
    let run = store.start_run(id, &config.service.host).unwrap();
    let job = store.new_job(run, id, JobKind::Check).unwrap();
    store.set_job_host(job.id, "missing-check-host").unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let lanes = LiveLanes {
        config: config.into(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    assert!(
        matches!(lanes.stop_job(id, &job.key), Err(ConductorError::Port(PortError::HostDown { host })) if host == "missing-check-host")
    );
}

fn cross_host_stop_fixture(
    name: &str,
) -> (
    LiveLanes,
    Store,
    crate::types::TicketId,
    crate::store::Job,
    Shared,
) {
    let dir = temp_dir(name);
    let text = crate::config::testing::full("yard.db").replacen(
        "[service]\n",
        "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
        1,
    ) + "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"keys/far.token\"\n";
    let config = Config::parse(&text, &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    store
        .append_event(
            id,
            dispatcher::PLACED,
            &serde_json::json!({"host": config.service.host}),
        )
        .unwrap();
    let run = store.start_run(id, &config.service.host).unwrap();
    let job = store
        .new_job(run, id, crate::ports::job_runner::JobKind::Check)
        .unwrap();
    store.set_job_host(job.id, "far-host").unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let lanes = LiveLanes {
        config: config.into(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    (lanes, store, id, job, Shared::new(1))
}

#[test]
fn ticket_wide_stop_routes_a_check_to_its_execution_host() {
    let (lanes, store, id, job, shared) = cross_host_stop_fixture("ticket-stop-cross-host");
    lanes.stop_jobs(id, None, &shared).unwrap();
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    assert_eq!(
        shared.lock().stuck_stops.get(&job.key).unwrap().host,
        "far-host"
    );
}

#[test]
fn retry_of_an_ended_cross_host_job_frees_its_execution_slot() {
    use crate::ports::job_runner::Usage;
    use crate::service::gate::Need;
    use std::time::Duration;
    let (lanes, store, id, job, shared) = cross_host_stop_fixture("retry-ended-cross-host");
    let slots = shared.slots("far-host");
    slots.set_cap(1);
    slots
        .take(&job.key, Duration::ZERO, &Need::default())
        .unwrap();
    lanes
        .stop_jobs(id, Some(std::slice::from_ref(&job.key)), &shared)
        .unwrap();
    assert!(shared.lock().unstopped.contains_key(&job.key));
    store
        .end_job_unfenced(&job.key, "ended", (None, Usage::default()))
        .unwrap();
    lanes
        .stop_jobs(id, Some(std::slice::from_ref(&job.key)), &shared)
        .unwrap();
    assert_eq!(slots.number(&job.key), None);
    assert!(!shared.lock().unstopped.contains_key(&job.key));
}

#[test]
fn a_ticket_placed_on_a_host_gone_from_the_config_is_stopped_and_adopted_nowhere() {
    let dir = temp_dir("gone-host");
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let payload = serde_json::json!({"host": "gone-host"});
    store
        .append_event(id, dispatcher::PLACED, &payload)
        .unwrap();
    let lanes = LiveLanes {
        config: config.into(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    let down =
        |error: &PortError| matches!(error, PortError::HostDown { host } if host == "gone-host");
    // None of them falls back to this process's job runner or git.
    let shared = Shared::new(1);
    match lanes.stop_jobs(id, None, &shared) {
        Err(ServiceError::Port(error)) if down(&error) => {}
        other => panic!("stop_jobs: {other:?}"),
    }
    match lanes.stop_job(id, &format!("{id}-build-1-1")) {
        Err(ConductorError::Port(error)) if down(&error) => {}
        other => panic!("stop_job: {other:?}"),
    }
    match lanes.adopt(id, "flywheel", "fixed by hand", false) {
        Err(ConductorError::Port(error)) if down(&error) => {}
        other => panic!("adopt: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adopting_a_ticket_placed_on_a_remote_host_reads_its_worktree_through_that_hosts_worker() {
    use crate::conductor::{Event, ParkReason, ParkReport, Step};
    use crate::ports::git::Worktree;
    use crate::types::{CommitSha, PrNumber};
    let dir = temp_dir("adopt-placed");
    // yardd's own host runs in this process; far-host has a worker.
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "\n[github]\n",
            "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"keys/far.token\"\n\n[github]\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let config = Config::parse(&text, &dir).unwrap();
    assert!(!config.remote(&config.service.host));
    assert!(config.remote("far-host"));
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    // The worktree's path is on far-host's machine, not this one.
    let worktree = Worktree {
        path: dir.join("on-far-host"),
        branch: format!("yard/{id}"),
    };
    let record = [
        Event::Other {
            name: dispatcher::PLACED.to_string(),
            payload: serde_json::json!({"host": "far-host"}),
        },
        Event::Claimed {
            holder: holder("far-host"),
            worktree,
        },
        Event::Pushed {
            commit: CommitSha("c1".to_string()),
        },
        Event::PrOpened { pr: PrNumber(1) },
        Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::HeadMoved,
            seen: "the PR shows c2".to_string(),
            logs: Vec::new(),
        }),
    ];
    for event in record {
        let (name, payload) = event.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
    }
    let lanes = LiveLanes {
        config: config.into(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    // far-host's worker is not connected: the adoption's first read goes
    // to it and finds the host down. It does not read the path here.
    let error = lanes
        .adopt(id, "flywheel", "fixed by hand", false)
        .unwrap_err();
    assert!(
        matches!(
            &error,
            ConductorError::Port(PortError::HostDown { host }) if host == "far-host"
        ),
        "{error}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// D-857-1: `yard job stop` on a job of a host whose worker is not
/// connected, by the lease, at a given time. Past the lease the job ends in
/// the store as lost; within it the stop is refused naming when the lease
/// ends; a host whose jobs run as the worker's own user is refused until it
/// registers (D-1254-1).
#[test]
fn a_job_stop_on_a_host_with_no_worker_ends_the_job_only_past_its_lease() {
    use crate::cli::{JobStop, stop_jobs};
    use crate::service::hosts::{lease_end, stop_or_lease};
    let dir = temp_dir("stop-down");
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let shared = Shared::new(1);
    let host = "lane-host";
    // Its worker said its jobs run as another user, then went; its last ack
    // is fixed.
    shared.workers.note_capacity(host, None, true);
    shared.workers.acked_at(host, 1_000_000);
    let end = lease_end(&config, &shared, host);
    let by = Some("owner".to_string());
    let stop_at = |now: i64| {
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store
            .new_job(run, id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        let down = || {
            Err(ConductorError::Port(PortError::HostDown {
                host: host.to_string(),
            }))
        };
        let stopped = stop_jobs(&store, id, &by, "stuck", Default::default(), None, &|_| {
            stop_or_lease(down(), &config, &shared, now)
        });
        let state = store
            .jobs(id)
            .unwrap()
            .into_iter()
            .find(|row| row.id == job.id)
            .unwrap();
        (stopped, state)
    };
    use crate::types::Timestamp;
    let at = crate::store::cards::clock_words(Timestamp(end), Timestamp(end - 60_000));

    let (refused, job) = stop_at(end - 60_000);
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains(&format!("its lease ends at {at}, in 60 s")),
        "{refused}"
    );
    assert_eq!(
        job.state, None,
        "a stop within the lease left the job running"
    );

    let (stopped, job) = stop_at(end);
    let text = stopped.unwrap().text;
    let at = crate::store::cards::clock_words(Timestamp(end), Timestamp(end));
    let said =
        format!("the host is unreachable and its lease ended at {at}, so the job has stopped");
    assert!(text.contains(&said), "{text}");
    assert_eq!(job.state, Some(crate::ports::job_runner::JobState::Failed));
    assert_eq!(job.log, Some(format!("lost: {said}")));

    // A one-user host: its jobs can outlive the lease, so even long past it
    // the stop is refused until its worker registers.
    shared.workers.note_capacity(host, None, false);
    let (refused, job) = stop_at(end + 86_400_000);
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("not connected"), "{refused}");
    assert!(refused.contains("when it registers"), "{refused}");
    assert_eq!(
        job.state, None,
        "a one-user host's job was ended while it may run"
    );
    // What the runner said is kept for any other outcome.
    assert_eq!(
        stop_or_lease(Ok(JobStop::Stopped), &config, &shared, end).unwrap(),
        JobStop::Stopped
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lane_reconnect_does_not_end_a_check_running_on_another_host() {
    let dir = temp_dir("cross-host-reconnect");
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let check = store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Check)
        .unwrap();
    store.set_job_host(check.id, "check-host").unwrap();
    store.set_job_handle(check.id, &check.key).unwrap();

    super::pass::end_lost(&config, "lane-host", &Shared::new(1), &[]).unwrap();
    let check = store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.id == check.id)
        .unwrap();
    assert_eq!(
        check.state, None,
        "a check on another host must remain running"
    );
    super::pass::end_lost(&config, "check-host", &Shared::new(1), &[]).unwrap();
    let ended = store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.id == check.id)
        .unwrap();
    assert_eq!(ended.log.as_deref(), Some(crate::store::LOST_ON_REGISTER));
}

/// D-857-1: a registration whose lost jobs cannot be ended (the store cannot
/// be opened) fails, so the worker is refused and registers again, rather
/// than staying connected with jobs left running.
#[test]
fn a_registration_whose_lost_jobs_cannot_be_ended_fails() {
    let dir = temp_dir("lost-unreadable");
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    // A directory is no database.
    config.database = dir.clone();
    let shared = Shared::new(1);
    let error = super::pass::end_lost(&config, "lane-host", &shared, &[]);
    assert!(error.is_err(), "{error:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two syncs of a repo can run at once; the one that read the tickets first
/// must not tell GitHub last.
#[test]
fn one_sync_at_a_time_tells_github_of_a_repos_milestones() {
    let shared = std::sync::Arc::new(Shared::new(1));
    let (done, told) = std::sync::mpsc::channel();
    let second = shared.retiring("example/widgets", |first| {
        let shared = shared.clone();
        let second = std::thread::spawn(move || {
            shared.retiring("example/widgets", |seen| {
                done.send(seen.contains_key("v1")).unwrap();
            });
        });
        let wait = std::time::Duration::from_millis(200);
        assert!(told.recv_timeout(wait).is_err());
        first.insert("v1".to_string(), (true, true));
        second
    });
    second.join().unwrap();
    assert!(told.recv().unwrap());
}
