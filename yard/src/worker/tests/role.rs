//! A role's runner (worker.md section 7): who it serves, what it must not
//! reach, and a role session through it across a restart.

use std::fs;
use std::os::unix::net::UnixStream;

use super::*;
use crate::ports::job_runner::builtin;
use crate::ports::job_runner::live::HarnessOrder;
use crate::worker::read;
use crate::worker::runner::RoleRunner;

fn own_uid() -> u32 {
    // SAFETY: geteuid cannot fail.
    unsafe { libc::geteuid() }
}

/// A role runner's config in `dir` that serves the user `uid`.
fn role_config(dir: &Path, uid: u32) -> WorkerConfig {
    let mut config = worker_config(dir, "127.0.0.1:1", RIGHT);
    config.role = Some(RoleRunner {
        uid,
        store: dir.join("no-store"),
        app_keys: Vec::new(),
        worker_tokens: Vec::new(),
    });
    config
}

/// A role runner serving on its socket, confined as its unit starts it.
struct Serving {
    runner: Arc<runner::Runner>,
    thread: std::thread::JoinHandle<std::io::Result<()>>,
}

impl Serving {
    fn start(config: &WorkerConfig) -> Serving {
        let runner = Arc::new(runner::Runner::new(config.clone()).confined(true));
        let listener = runner.bind().unwrap();
        let serving = runner.clone();
        let thread = std::thread::spawn(move || serving.serve(listener));
        Serving { runner, thread }
    }

    fn stop(self) {
        self.runner.stop();
        self.thread.join().unwrap().unwrap();
    }
}

/// One connection to a runner.
struct Client(BufReader<UnixStream>);

impl Client {
    fn connect(config: &WorkerConfig) -> Client {
        let stream = UnixStream::connect(&config.runner).unwrap();
        // macOS refuses this once a refusing runner has closed the peer.
        let _ = stream.set_read_timeout(Some(wait::bound()));
        Client(BufReader::new(stream))
    }

    /// The answer to `message`, past anything the runner sends unasked;
    /// `None` when the runner closed the connection instead.
    fn call(&mut self, id: u64, message: Message) -> Option<Message> {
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

    fn ok(&mut self, id: u64, message: Message) -> serde_json::Value {
        match self.call(id, message) {
            Some(Message::Reply { ok, .. }) => ok,
            other => panic!("{other:?}"),
        }
    }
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
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("role-session");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    // A harness that replays each message it is given and never ends.
    let program = dir.join("harness.sh");
    let read_log = dir.join("read");
    fs::write(
        &program,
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
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = role_config(&dir, own_uid());
    // A role has no worker to renew a lease: a missing one holds nothing back.
    config.lease = Some(dir.join("no-lease"));
    let mut order = check_order(&home);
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
