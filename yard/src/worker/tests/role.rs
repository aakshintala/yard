//! A role's runner (worker.md section 7): who it serves, what it must not
//! reach, and a role session through it across a restart.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;

use super::confined::{assert_linux_ci_runs_with_a_lane_user, line_of};
use super::*;
use crate::ports::job_runner::builtin;
use crate::ports::job_runner::live::{HarnessOrder, Order};
use crate::worker::read;
use crate::worker::runner::RoleRunner;

pub(super) fn own_uid() -> u32 {
    // SAFETY: geteuid cannot fail.
    unsafe { libc::geteuid() }
}

/// A role runner's config in `dir` that serves the user `uid`.
pub(super) fn role_config(dir: &Path, uid: u32) -> WorkerConfig {
    let mut config = worker_config(dir, "127.0.0.1:1", RIGHT);
    config.role = Some(RoleRunner {
        uid,
        store: dir.join("no-store"),
        app_keys: Vec::new(),
        worker_tokens: Vec::new(),
        target: None,
    });
    config
}

/// A harness at `program` that replays each message it is given, appending it
/// to `read_log`, and never ends.
pub(super) fn replaying_harness(program: &Path, read_log: &Path) {
    fs::write(
        program,
        format!(
            "#!/bin/sh\nIFS= read -r prompt\n\
             printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\"}}'\n\
             while IFS= read -r m; do\n\
             printf '%s\\n' \"$m\" >> {read_log:?}\n\
             printf '%s\\n' \"$m\" | sed 's/^{{/{{\"isReplay\":true,/'\n\
             done\n"
        ),
    )
    .unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A role session in `home` under the harness at `program`.
fn activation_order(home: &Path, program: &Path) -> Order {
    let mut order = check_order(home);
    order.kind = JobKind::Activation;
    order.ticket = None;
    order.check = None;
    order.prompt = Some("Do the work.".to_string());
    order.model = Some("m".to_string());
    order.harness = Some(HarnessOrder {
        name: "claude".to_string(),
        program: program.display().to_string(),
        model: "m".to_string(),
        effort: None,
        idle_secs: 60,
        tool_idle_secs: 60,
        session_log: Default::default(),
        carries_env: true,
    });
    order
}

/// A role runner serving on its socket, confined as its unit starts it.
pub(super) struct Serving {
    runner: Arc<runner::Runner>,
    thread: std::thread::JoinHandle<std::io::Result<()>>,
}

impl Serving {
    pub(super) fn start(config: &WorkerConfig) -> Serving {
        let runner = Arc::new(runner::Runner::new(config.clone()).confined(true));
        let listener = runner.bind().unwrap();
        let serving = runner.clone();
        let thread = std::thread::spawn(move || serving.serve(listener));
        Serving { runner, thread }
    }

    pub(super) fn stop(self) {
        self.runner.stop();
        self.thread.join().unwrap().unwrap();
    }
}

/// One connection to a runner.
pub(super) struct Client(BufReader<UnixStream>);

impl Client {
    pub(super) fn connect(config: &WorkerConfig) -> Client {
        let stream = UnixStream::connect(&config.runner).unwrap();
        // macOS refuses this once a refusing runner has closed the peer.
        let _ = stream.set_read_timeout(Some(wait::bound()));
        Client(BufReader::new(stream))
    }

    /// The answer to `message`, past anything the runner sends unasked;
    /// `None` when the runner closed the connection instead.
    pub(super) fn call(&mut self, id: u64, message: Message) -> Option<Message> {
        // The write may find the peer gone already.
        let _ = self.0.get_mut().write_all(message.line().as_bytes());
        loop {
            match read(&mut self.0) {
                Ok(Some(
                    answer @ (Message::Reply { id: got, .. }
                    | Message::Started { id: got, .. }
                    | Message::Error { id: got, .. }),
                )) if got == id => return Some(answer),
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => return None,
            }
        }
    }

    pub(super) fn ok(&mut self, id: u64, message: Message) -> serde_json::Value {
        match self.call(id, message) {
            Some(Message::Reply { ok, .. }) => ok,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn target_role_protocol_refuses_wrong_identity_policy_and_lane_calls() {
    let dir = temp_dir("target-role");
    let mut config = role_config(&dir, own_uid());
    config.role.as_mut().unwrap().target = Some(runner::TargetAccount {
        name: "alpha".into(),
        account: "yard-role-alpha".into(),
        home: dir.to_path_buf(),
        policy: dir.join("policy"),
        protected: vec![dir.join("owner")],
        activation_check: Vec::new(),
        policy_owner: None,
    });
    let serving = Serving::start(&config);
    let mut client = Client::connect(&config);
    let order = activation_order(&dir, Path::new("/not-a-harness"));
    let launch = |role: &str, digest: &str| Message::RoleLaunch {
        id: 1,
        key: "t-0-activation-1-1".into(),
        role: role.into(),
        policy_digest: digest.into(),
        order: Box::new(order.clone()),
        token: None,
    };
    for (message, why) in [
        (launch("beta", &"0".repeat(64)), "another role"),
        (launch("alpha", "../policy"), "invalid target policy digest"),
        (launch("alpha", &"0".repeat(64)), "protected policy"),
        (
            Message::Launch {
                id: 1,
                key: "t-0-activation-1-1".into(),
                order: Box::new(order),
                token: None,
            },
            "unscoped",
        ),
        (
            Message::Find {
                id: 1,
                key: "t-1-build-1-1".into(),
            },
            "lane job key",
        ),
        (Message::Repos { id: 1 }, "unscoped"),
    ] {
        let answer = client.call(1, message);
        let text = format!("{answer:?}");
        assert!(matches!(answer, Some(Message::Error { .. })), "{text}");
        assert!(text.contains(why), "{text}");
    }
    assert!(!config.state.join("t-0-activation-1-1").exists());
    serving.stop();
}

/// A role's account runner answers its route's guard listing from its state
/// folder, where its sessions' guards record. Refused or read from its
/// worktrees, a live build loses its slot, or a killed guard's hold stays.
#[test]
fn a_target_runner_lists_the_guards_in_its_state_folder() {
    use crate::ports::job_runner::slots;
    use crate::worker::protocol::{CacheCall, RelayRoute};

    let dir = temp_dir("target-guards");
    let mut config = role_config(&dir, own_uid());
    config.role.as_mut().unwrap().target = Some(runner::TargetAccount {
        name: "alpha".into(),
        account: "yard-role-alpha".into(),
        home: dir.to_path_buf(),
        policy: dir.join("policy"),
        protected: vec![dir.join("owner")],
        activation_check: Vec::new(),
        policy_owner: None,
    });
    let mut guard = crate::testing::command("sleep").arg("60").spawn().unwrap();
    slots::mark_guard(&config.state, "role-build", &[guard.id()]).unwrap();
    slots::mark_guard(&config.worktrees, "lane-build", &[guard.id()]).unwrap();
    let serving = Serving::start(&config);
    let mut client = Client::connect(&config);
    let listing = Message::RoleCall {
        id: 1,
        route: Box::new(RelayRoute {
            role: "alpha".into(),
            activation: 1,
            key: "t-0-activation-1-1".into(),
            host: "second".into(),
            generation: 1,
            uid: own_uid(),
            account: "yard-role-alpha".into(),
            runner: config.runner.display().to_string(),
            mapping_revision: "mapping-1".into(),
        }),
        call: Box::new(Message::Cache {
            id: 0,
            call: CacheCall::Guards,
        }),
    };

    let running = client.ok(1, listing.clone());
    guard.kill().unwrap();
    guard.wait().unwrap();
    assert_eq!(running, serde_json::json!(["role-build"]));
    assert_eq!(client.ok(1, listing), serde_json::json!([]));
    serving.stop();
}

#[test]
fn a_role_runner_serves_the_named_user_and_no_other() {
    let dir = temp_dir("role-peer");
    let answer = |uid: u32| {
        let config = role_config(&dir, uid);
        let serving = Serving::start(&config);
        let answer = Client::connect(&config).call(1, Message::Jobs { id: 1 });
        serving.stop();
        answer
    };
    // The test is the named user here, though it is the runner's own too.
    assert!(matches!(answer(own_uid()), Some(Message::Reply { .. })));
    // Here the config names someone else: the test, the runner's own user,
    // is closed unread like any other.
    assert_eq!(answer(own_uid().wrapping_add(1)), None);
}

#[test]
fn a_role_runner_refuses_to_start_while_it_reads_the_store_or_a_key() {
    // Root opens every file, so there is nothing to show.
    if own_uid() == 0 {
        return;
    }
    let dir = temp_dir("role-unconfined");
    for name in ["yard.db", "agents.pem", "worker.token"] {
        fs::write(dir.join(name), "secret").unwrap();
    }
    let file = dir.join("role.toml");
    let write = |user: u32| {
        let other = dir.join("absent");
        let text = format!(
            "yardd = \"127.0.0.1:1\"\nhost = \"role:surveyor\"\ntoken_file = {other:?}\n\
             yard = \"yard\"\nstate = \"jobs\"\ncheck_tmp = \"tmp\"\nclones = \"clones\"\n\
             worktrees = \"worktrees\"\npath = \"/usr/bin\"\nrunner = \"runner.sock\"\n\
             [role]\nuser = \"{user}\"\nstore = \"yard.db\"\napp_keys = [\"agents.pem\"]\n\
             worker_tokens = [\"worker.token\"]\n"
        );
        fs::write(&file, text).unwrap();
    };
    let start = |confined: bool| {
        let mut args = vec!["runner".into(), "--config".into(), file.clone().into()];
        if confined {
            args.push(std::ffi::OsString::from("--confined"));
        }
        runner::cli(args).unwrap_err().to_string()
    };

    write(own_uid().wrapping_add(1));
    let refused = start(true);
    for found in ["the store", "the App key", "the worker token file"] {
        assert!(refused.contains(found), "{refused}");
    }
    assert!(refused.contains("yard.db"), "{refused}");
    assert!(refused.contains("agents.pem"), "{refused}");
    let refused = start(false);
    assert!(refused.contains("--confined"), "{refused}");

    // Each alone is enough.
    for name in ["yard.db", "agents.pem"] {
        for other in ["yard.db", "agents.pem", "worker.token"] {
            let _ = fs::remove_file(dir.join(other));
        }
        fs::write(dir.join(name), "secret").unwrap();
        let refused = start(true);
        assert!(refused.contains(name), "{refused}");
    }
    fs::remove_file(dir.join("agents.pem")).unwrap();
    write(own_uid());
    let refused = start(true);
    assert!(refused.contains("its own user"), "{refused}");

    // Another user named, and none of the files to read: nothing is found.
    let mut config = role_config(&dir, own_uid().wrapping_add(1));
    config.token_file = dir.join("absent");
    assert_eq!(runner::unconfined(&config), Vec::<String>::new());
}

#[test]
fn a_role_session_and_a_helper_are_run_across_a_runner_restart() {
    let dir = temp_dir("role-session");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let program = dir.join("harness.sh");
    let read_log = dir.join("read");
    replaying_harness(&program, &read_log);
    let mut config = role_config(&dir, own_uid());
    // A role has no worker to renew a lease: a missing one holds nothing back.
    config.lease = Some(dir.join("no-lease"));
    let order = activation_order(&home, &program);
    let key = "t-0-activation-1000-1".to_string();
    let socket = config.runner.with_extension("send").join(&key);
    let mut helper_order = order.clone();
    helper_order.kind = JobKind::Helper;
    let helper = "t-0-helper-1000-2".to_string();
    let find_helper = |id| Message::Find {
        id,
        key: helper.clone(),
    };
    let helper_result = |id| Message::Result {
        id,
        key: helper.clone(),
    };
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    // What another user in the role's group reaches them by.
    let group_reaches = || {
        assert_eq!(mode(&config.runner), 0o660);
        assert_eq!(mode(socket.parent().unwrap()), 0o750);
        assert_eq!(mode(&socket), 0o660);
    };
    let session = config.state.join(&key).join("session");
    let send = |text: &str| builtin::post(&socket, text).unwrap().answer().unwrap();
    let find = |id| Message::Find {
        id,
        key: key.clone(),
    };

    let serving = Serving::start(&config);
    let mut client = Client::connect(&config);
    let launch = Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(order),
        token: None,
    };
    let started = client.call(1, launch);
    assert!(
        matches!(started, Some(Message::Started { .. })),
        "{started:?}"
    );
    wait_until("the session and its send socket", || {
        session.exists() && socket.exists()
    });
    group_reaches();
    assert_eq!(send("before"), harness::Sent::Sent);
    let handle = client.ok(2, find(2));
    assert!(!handle.is_null());
    let launch = Message::Launch {
        id: 7,
        key: helper.clone(),
        order: Box::new(helper_order),
        token: None,
    };
    let started = client.call(7, launch);
    assert!(
        matches!(started, Some(Message::Started { .. })),
        "{started:?}"
    );
    wait_until("the helper's session", || {
        config.state.join(&helper).join("session").exists()
    });
    let helper_handle = client.ok(8, find_helper(8));
    assert!(!helper_handle.is_null());

    serving.stop();
    let serving = Serving::start(&config);
    let mut client = Client::connect(&config);
    assert_eq!(client.ok(3, find(3)), handle);
    let result = |id| Message::Result {
        id,
        key: key.clone(),
    };
    assert_eq!(client.ok(4, result(4)), serde_json::Value::Null);
    assert_eq!(client.ok(9, find_helper(9)), helper_handle);
    assert_eq!(client.ok(10, helper_result(10)), serde_json::Value::Null);
    group_reaches();
    assert_eq!(send("after"), harness::Sent::Sent);
    let heard = fs::read_to_string(&read_log).unwrap();
    assert!(
        heard.contains("before") && heard.contains("after"),
        "{heard}"
    );

    client.ok(
        5,
        Message::Cancel {
            id: 5,
            key: key.clone(),
            kind: JobKind::Activation,
        },
    );
    wait_until("the stopped session's result", || {
        !client.ok(6, result(6)).is_null()
    });
    client.ok(
        11,
        Message::Cancel {
            id: 11,
            key: helper.clone(),
            kind: JobKind::Helper,
        },
    );
    wait_until("the stopped helper's result", || {
        !client.ok(12, helper_result(12)).is_null()
    });
    serving.stop();
}

/// The deployed shape, with two users: the real `yard runner --confined`
/// runs as the role's account and its config names the test's user, `yardd`'s,
/// which reaches the runner's socket and the session's send socket only
/// through the role's group, before and after the runner restarts.
///
/// It needs what the two-user worker test in `confined.rs` needs:
/// `YARD_TEST_LANE_USER`, here the role's account, with passwordless `sudo -n
/// -u <it> -g <the test user's group>` (that group plays the role's). Without
/// the variable it says so and passes.
#[test]
fn a_role_runner_run_as_its_own_user_is_driven_and_messaged_by_the_named_one() {
    let Some(role_user) = crate::testing::opt_in("YARD_TEST_LANE_USER") else {
        eprintln!("skipped: set YARD_TEST_LANE_USER to a second user on a Linux box");
        return;
    };
    let me = line_of("id", &["-un"]);
    let group = line_of("id", &["-gn"]);
    assert_ne!(role_user, me, "the role's user must not be the test's own");
    let (role_uid, _) = crate::accounts::user(&role_user).unwrap();
    // SAFETY: getegid cannot fail.
    let my_gid = unsafe { libc::getegid() };
    let chmod = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let dir = shared_temp_dir("role-users");
    chmod(&dir, 0o755).unwrap();
    // yardd's alone: the store, an App key and a worker token.
    for name in ["yard.db", "agents.pem", "worker.token"] {
        fs::write(dir.join(name), "secret").unwrap();
        chmod(&dir.join(name), 0o600).unwrap();
    }
    // What the role's user writes in.
    let own = dir.join("own");
    for name in ["", "home", "state", "tmp", "clones", "worktrees", "run"] {
        fs::create_dir_all(own.join(name)).unwrap();
        chmod(&own.join(name), 0o777).unwrap();
    }
    let yard = dir.join("yard");
    fs::copy(yard_binary(), &yard).unwrap();
    chmod(&yard, 0o755).unwrap();
    let program = dir.join("harness.sh");
    let read_log = own.join("read");
    replaying_harness(&program, &read_log);
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.runner = own.join("run/r.sock");
    let file = dir.join("role.toml");
    fs::write(
        &file,
        format!(
            "yardd = \"127.0.0.1:1\"\nhost = \"role:surveyor\"\npath = {:?}\ntoken_file = {:?}\n\
             yard = {yard:?}\nstate = {:?}\ncheck_tmp = {:?}\nclones = {:?}\nworktrees = {:?}\n\
             runner = {:?}\nlease = {:?}\n[role]\nuser = {me:?}\nstore = {:?}\n\
             app_keys = [{:?}]\nworker_tokens = [{:?}]\n",
            config.path,
            dir.join("worker.token"),
            own.join("state"),
            own.join("tmp"),
            own.join("clones"),
            own.join("worktrees"),
            config.runner,
            dir.join("no-lease"),
            dir.join("yard.db"),
            dir.join("agents.pem"),
            dir.join("worker.token"),
        ),
    )
    .unwrap();
    chmod(&file, 0o644).unwrap();

    let as_role = |program: &str| {
        let mut command = crate::testing::command("sudo");
        command
            .args(["-n", "-u", &role_user, "-g", &group])
            .arg(program);
        command
    };
    let start = || {
        let runner = as_role(yard.to_str().unwrap())
            .args(["runner", "--confined", "--config"])
            .arg(&file)
            // `sudo` passes on no signal from its own process group.
            .process_group(0)
            .spawn()
            .unwrap();
        let started = Started(vec![runner]);
        // A restarted runner finds the last one's socket file there.
        wait_until("the runner's socket", || {
            UnixStream::connect(&config.runner).is_ok()
        });
        started
    };
    let key = "t-0-activation-1000-1".to_string();
    let socket = config.runner.with_extension("send").join(&key);
    let session = own.join("state").join(&key).join("session");
    // The role's user owns each, and the group is all that opens it to yardd.
    let group_reaches = || {
        for (path, mode) in [
            (config.runner.as_path(), 0o660),
            (socket.parent().unwrap(), 0o750),
            (socket.as_path(), 0o660),
        ] {
            let meta = fs::metadata(path).unwrap();
            assert_eq!(
                (meta.uid(), meta.gid(), meta.mode() & 0o777),
                (role_uid, my_gid, mode),
                "{}",
                path.display()
            );
        }
    };
    let send = |text: &str| builtin::post(&socket, text).unwrap().answer().unwrap();
    let find = |id| Message::Find {
        id,
        key: key.clone(),
    };
    let result = |id| Message::Result {
        id,
        key: key.clone(),
    };

    let runner = start();
    let mut client = Client::connect(&config);
    let launch = Message::Launch {
        id: 1,
        key: key.clone(),
        order: Box::new(activation_order(&own.join("home"), &program)),
        token: None,
    };
    let started = client.call(1, launch);
    assert!(
        matches!(started, Some(Message::Started { .. })),
        "{started:?}"
    );
    wait_until("the session and its send socket", || {
        // The job's directory is the role's to read, not yardd's.
        let seen = as_role("test").arg("-e").arg(&session).status().unwrap();
        seen.success() && socket.exists()
    });
    group_reaches();
    assert_eq!(send("before"), harness::Sent::Sent);
    let handle = client.ok(2, find(2));
    assert!(!handle.is_null());

    drop(runner);
    // `sudo` can exit and leave the runner serving: no restart to test then.
    wait_until("the old runner to be gone", || {
        UnixStream::connect(&config.runner)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused)
    });
    let runner = start();
    let mut client = Client::connect(&config);
    assert_eq!(client.ok(3, find(3)), handle);
    assert_eq!(client.ok(4, result(4)), serde_json::Value::Null);
    group_reaches();
    assert_eq!(send("after"), harness::Sent::Sent);
    let heard = fs::read_to_string(&read_log).unwrap();
    assert!(
        heard.contains("before") && heard.contains("after"),
        "{heard}"
    );

    client.ok(
        5,
        Message::Cancel {
            id: 5,
            key: key.clone(),
            kind: JobKind::Activation,
        },
    );
    wait_until("the stopped session's result", || {
        !client.ok(6, result(6)).is_null()
    });
    drop(runner);
    // What the role's user made is its own to remove.
    let _ = as_role("rm")
        .arg("-rf")
        .args([own.join("state"), own.join("tmp"), own.join("run")])
        .status();
}

/// The test above skips without `YARD_TEST_LANE_USER`, so Linux CI must run
/// it by name with that user set.
#[test]
fn linux_ci_runs_the_two_user_role_runner_test_with_a_second_user() {
    assert_linux_ci_runs_with_a_lane_user(
        "worker::tests::role::\
         a_role_runner_run_as_its_own_user_is_driven_and_messaged_by_the_named_one",
    );
}

/// identities.md section 3: the unit that runs one runner per role.
#[test]
fn the_role_runner_unit_keeps_its_sockets_and_sessions_and_its_own_group() {
    let unit = include_str!("../../../deploy/systemd/yard-role-runner@.service");
    let set: Vec<&str> = unit.lines().filter(|line| !line.starts_with('#')).collect();
    for line in [
        "User=yard-role-%i",
        "Group=yard-role-%i",
        "SupplementaryGroups=yard-clients",
        "RuntimeDirectory=yard-role-%i",
        "RuntimeDirectoryPreserve=yes",
        "KillMode=process",
        "ExecStart=/usr/local/bin/yard runner --confined",
    ] {
        assert!(set.contains(&line), "the unit lacks {line}");
    }
}
