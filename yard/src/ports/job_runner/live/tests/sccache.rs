//! The shared sccache server outlives a stopped job (sy#1909). The stub
//! `sccache` here starts its "server" as sccache does: a plain child left in
//! the starter's group and session, so it dies with a job's group unless
//! yard started it outside every job.

use std::ffi::{OsStr, OsString};
use std::fs;

use super::*;

/// The stub's server: listen on a free local port, write the port to the file
/// named by its argument, and send `pong` to whoever connects.
const SERVER: &str = "import socket, sys\n\
s = socket.socket()\n\
s.bind((\"127.0.0.1\", 0))\n\
s.listen(8)\n\
open(sys.argv[1] + \".tmp\", \"w\").write(str(s.getsockname()[1]))\n\
import os\n\
os.rename(sys.argv[1] + \".tmp\", sys.argv[1])\n\
while True: c = s.accept()[0]; c.sendall(b\"pong\"); c.close()\n";

/// A stub `sccache` whose `--start-server` refuses when its server is alive,
/// as sccache's does, and otherwise leaves a background server and writes
/// its pid to `server.pid` under the root. The server listens on
/// `server.port` and answers every connection `pong`, so a test reaches it
/// as a client does.
fn server_stub(setup: &Setup) {
    let sock = setup.root.join("server.port");
    stub_with(setup, &answering_probe(p(&sock)));
}

/// The gate of a stub whose `--show-stats` answers as sccache's does: it
/// succeeds only once the server has written its port, so a launch that
/// returned means a server answering. Its wait stays under `START_WAIT`,
/// which kills a probe that takes longer.
fn answering_probe(sock: &str) -> String {
    format!(
        "if [ \"$1\" != --start-server ]; then\n\
         n=0; while [ ! -s {sock} ] && [ $n -lt 50 ]; do sleep 0.05; n=$((n+1)); done\n\
         [ -s {sock} ]; exit\n\
         fi\n"
    )
}

/// The stub with `gate` ahead of its server start, to say which arguments
/// reach it.
fn stub_with(setup: &Setup, gate: &str) {
    let pid = setup.root.join("server.pid");
    let pid = p(&pid);
    let sock_path = setup.root.join("server.port");
    let sock = p(&sock_path);
    let body = format!(
        "#!/bin/sh\n\
         {gate}\
         if [ -f {pid} ] && kill -0 \"$(cat {pid})\" 2>/dev/null; then exit 2; fi\n\
         rm -f {sock}\n\
         python3 -I -c \"$SERVER\" {sock} </dev/null >/dev/null 2>&1 &\n\
         echo $! > {pid}.tmp && mv {pid}.tmp {pid}\n\
         n=0; while [ ! -s {sock} ] && [ $n -lt 100 ]; do sleep 0.05; n=$((n+1)); done\n"
    );
    let body = body.replacen("#!/bin/sh\n", &format!("#!/bin/sh\nSERVER='{SERVER}'\n"), 1);
    let path = setup.bin("sccache");
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    setup.cargo_config("worktree", "config.toml", "sccache");
}

/// Kills the stub's server when the test ends, pass or fail.
struct Server(PathBuf);

impl Server {
    fn pid(&self) -> Option<String> {
        fs::read_to_string(&self.0)
            .ok()
            .map(|pid| pid.trim().to_string())
    }

    /// Whether the server answers a connection on its socket.
    fn answers(&self) -> bool {
        use std::io::Read;
        use std::net::{Ipv4Addr, TcpStream};
        let Some(port) = fs::read_to_string(self.0.with_file_name("server.port"))
            .ok()
            .and_then(|port| port.trim().parse::<u16>().ok())
        else {
            return false;
        };
        let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut reply = String::new();
        stream.read_to_string(&mut reply).is_ok() && reply == "pong"
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            let _ = crate::testing::command("kill").args(["-9", &pid]).status();
        }
    }
}

/// A check job whose cargo would start the shared server is stopped: the
/// server yard started before the run is outside the run's group and session,
/// so it still answers, and the check's own start was refused.
#[test]
fn a_stopped_check_leaves_the_shared_sccache_server_running() {
    let setup = Setup::new("sccache-stop-check");
    server_stub(&setup);
    let server = Server(setup.root.join("server.pid"));
    let started = setup.root.join("started");
    let mut config = setup.config();
    config.check = format!(
        "sccache --start-server; touch {}; sleep 30 & wait",
        p(&started)
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert!(server.answers(), "yard started the server before the run");
    let before = server.pid();
    wait_for_file(&started);

    runner.stop(key).unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    assert!(server.answers(), "the server died with the check");
    assert_eq!(
        server.pid(),
        before,
        "the check started a server of its own"
    );
}

/// The server a job left running is stopped before its machine is, by a
/// runner that did not start it: yard's record of the wrapper outlives one.
#[test]
fn a_later_runner_stops_the_server_a_job_left_running() {
    let setup = Setup::new("sccache-settle");
    let (pid, port) = (
        setup.root.join("server.pid"),
        setup.root.join("server.port"),
    );
    let stop = format!(
        "if [ \"$1\" = --stop-server ]; then kill \"$(cat {})\"; exit; fi\n{}",
        p(&pid),
        answering_probe(p(&port))
    );
    stub_with(&setup, &stop);
    let server = Server(pid);
    let runner = LiveJobRunner::new(setup.config());
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    runner.wait_for(&job, Duration::from_secs(20)).unwrap();
    assert!(server.answers(), "the job leaves the server running");

    LiveJobRunner::new(setup.config()).stop_sccache();

    assert!(!server.answers(), "the server still runs");
}

/// A model job's tool run whose cargo would start the shared server is
/// stopped: yard started the server before the job, outside its group, so
/// it still answers.
#[test]
fn a_stopped_model_job_leaves_the_shared_sccache_server_running() {
    let setup = Setup::new("sccache-stop-model");
    server_stub(&setup);
    let server = Server(setup.root.join("server.pid"));
    setup.record("DONE", "Done.");
    // What a cargo in the job's tool run does when it finds no server.
    let pre = "sccache --start-server; touch \"$dir/pre.done\"\n";
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = setup.runner();
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert!(server.answers(), "yard started the server before the job");
    let before = server.pid();
    wait_for_file(&setup.bin("pre.done"));

    runner.stop(key).unwrap();

    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert!(server.answers(), "the server died with the job");
    assert_eq!(server.pid(), before, "the job started a server of its own");
}

/// A check that outlasts its timeout: the supervisor kills the check's group,
/// and the server yard started before the run still answers, as the same one.
#[test]
fn a_timed_out_check_leaves_the_shared_sccache_server_running() {
    let setup = Setup::new("sccache-timeout-check");
    server_stub(&setup);
    let server = Server(setup.root.join("server.pid"));
    let started = setup.root.join("started");
    let mut config = setup.config();
    config.check = format!(
        "sccache --start-server; touch {}; sleep 30 & wait",
        p(&started)
    );
    config.check_timeout = Duration::from_millis(500);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert!(server.answers(), "yard started the server before the run");
    let before = server.pid();

    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    assert!(server.answers(), "the server died with the timed out check");
    assert_eq!(server.pid(), before);
}

/// A model job whose wrapper comes from its order's environment alone, in no
/// cargo config and not in the host's `check_env`: yard still starts the
/// server, detached, with the job's environment.
#[test]
fn a_model_jobs_order_env_naming_the_wrapper_has_the_server_started() {
    let setup = Setup::new("sccache-order-env");
    server_stub(&setup);
    // No wrapper from a config file: only the order's variable names one.
    let _ = fs::remove_dir_all(setup.root.join("worktree/.cargo"));
    let server = Server(setup.root.join("server.pid"));
    let runner = setup.runner();
    let env = runner.model_job_env(&[("RUSTC_WRAPPER".to_string(), "sccache".to_string())]);
    runner
        .start_sccache(&setup.root.join("worktree"), &env)
        .unwrap();
    assert!(server.answers(), "yard did not start the server");
}

/// The wrapper a config names relative to the check's directory is run from
/// there, not from yardd's own.
#[test]
fn a_relative_wrapper_is_started_from_the_checks_directory() {
    let setup = Setup::new("sccache-relative");
    let port_path = setup.root.join("server.port");
    let port = p(&port_path);
    let body = format!(
        "#!/bin/sh\nSERVER='{SERVER}'\n{probe}\
         python3 -I -c \"$SERVER\" {port} </dev/null >/dev/null 2>&1 &\n\
         echo $! > {port}.pid\n\
         n=0; while [ ! -s {port} ] && [ $n -lt 100 ]; do sleep 0.05; n=$((n+1)); done\n",
        probe = answering_probe(port),
    );
    let worktree = setup.root.join("worktree");
    fs::create_dir_all(worktree.join("tools")).unwrap();
    let path = worktree.join("tools/sccache");
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    setup.cargo_config("worktree", "config.toml", "tools/sccache");
    let server = Server(setup.root.join("server.port.pid"));
    let runner = setup.runner();
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert!(server.answers(), "the relative wrapper was not run");
    let _ = runner.wait(&job);
}

/// A `--start-server` that fails leaves the starting to `--show-stats`,
/// which starts a server as sccache's client does; yard runs it detached too.
#[test]
fn a_failed_start_is_followed_by_a_detached_probe_that_starts_the_server() {
    let setup = Setup::new("sccache-probe");
    stub_with(
        &setup,
        "[ \"$1\" = --start-server ] && exit 1\n[ \"$1\" = --show-stats ] || exit 0\n",
    );
    let server = Server(setup.root.join("server.pid"));
    let runner = LiveJobRunner::new(setup.config());
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert!(server.answers(), "no server after a failed start");
    let _ = runner.wait(&job);
}

/// A slow probe still starts the job, and the runner's default limit is the
/// product's, not a test-only cut such as the old 3 s one.
#[test]
fn a_slow_probe_still_starts_the_job_under_the_products_limit() {
    let setup = Setup::new("sccache-slow-probe");
    stub_with(
        &setup,
        "[ \"$1\" = --start-server ] && exit 1\n[ \"$1\" = --show-stats ] || exit 0\nsleep 3.3\n",
    );
    let server = Server(setup.root.join("server.pid"));
    let runner = LiveJobRunner::new(setup.config());
    assert_eq!(
        runner.sccache_wait,
        crate::ports::job_runner::live::sccache::START_WAIT
    );
    assert!(runner.sccache_wait > Duration::from_secs(3));
    // The limit reaches the probe: a 24 s limit lets a 3.3 s probe finish,
    // even on a slow runner, while a cap at the old 3 s would kill it.
    let runner = runner.with_sccache_wait(Duration::from_secs(24));
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert!(server.answers(), "no server after a slow probe");
    let _ = runner.wait(&job);
}

/// A probe that never answers: the job does not start, with an error naming
/// the wrapper, rather than race its own cargo to the server.
#[test]
fn a_probe_that_hangs_fails_the_jobs_start() {
    let setup = Setup::new("sccache-hang");
    stub_with(
        &setup,
        "[ \"$1\" = --show-stats ] && exec sleep 600\n[ \"$1\" = --start-server ] && exit 1\nexit 0\n",
    );
    let runner = LiveJobRunner::new(setup.config()).with_sccache_wait(Duration::from_millis(500));
    let error = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("does not answer") && error.contains("took over"),
        "{error}"
    );
}

/// Both the start and the probe failing leaves no server, and the job does
/// not start.
#[test]
fn a_start_and_a_probe_that_both_fail_fail_the_jobs_start() {
    let setup = Setup::new("sccache-both-fail");
    stub_with(&setup, "exit 1\n");
    let runner = LiveJobRunner::new(setup.config());
    let error = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not answer"), "{error}");
}

/// Stops the real sccache server a test started, pass or fail.
struct RealServer {
    wrapper: PathBuf,
    env: Vec<(String, String)>,
}

impl RealServer {
    fn run(&self, arg: &str) -> std::process::ExitStatus {
        crate::testing::command(&self.wrapper)
            .arg(arg)
            .envs(self.env.iter().cloned())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
    }
}

impl Drop for RealServer {
    fn drop(&mut self) {
        self.run("--stop-server");
    }
}

/// With the real sccache on `PATH`: yard starts its server before a check,
/// the check's group is killed, and `sccache --show-stats` still answers.
/// The server is the test's own: a port and cache dir under the test's root.
/// Prints a skip line and passes unless the host opts in with
/// `YARD_TEST_REAL_SCCACHE` and sccache is installed.
#[test]
fn a_stopped_check_leaves_a_real_sccache_server_answering() {
    // This runs the host's own sccache binary, whose behaviour follows the
    // host's install and config, so it runs only when the host opts in.
    if crate::testing::opt_in("YARD_TEST_REAL_SCCACHE").is_none() {
        eprintln!("skipped: YARD_TEST_REAL_SCCACHE is not set");
        return;
    }
    let Some(found) = crate::testing::find_tool("sccache") else {
        eprintln!("skipped: sccache is not on PATH");
        return;
    };
    let setup = Setup::new("sccache-real");
    // The machine-wrapper guard takes only a wrapper inside the test's root.
    let wrapper = setup.bin("sccache");
    fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    fs::copy(&found, &wrapper).unwrap();
    setup.cargo_config("worktree", "config.toml", "sccache");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = setup.root.join("sccache-dir");
    let vars = [
        ("SCCACHE_SERVER_PORT".to_string(), port.to_string()),
        ("SCCACHE_DIR".to_string(), p(&dir).to_string()),
        ("SCCACHE_IDLE_TIMEOUT".to_string(), "0".to_string()),
    ];
    let real = RealServer {
        wrapper: wrapper.clone(),
        env: vars
            .iter()
            .cloned()
            .chain([("TMPDIR".to_string(), p(&setup.root.join("tmp")).to_string())])
            .collect(),
    };
    fs::create_dir_all(setup.root.join("tmp")).unwrap();
    let started = setup.root.join("started");
    let mut config = setup.config();
    config.check_env = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
    config.check = format!(
        "sccache --start-server; touch {}; sleep 30 & wait",
        p(&started)
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    wait_for_file(&started);

    runner.stop(key).unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    assert!(
        real.run("--show-stats").success(),
        "the sccache server did not answer after the check's group was killed"
    );
}

/// A test build's model job runs with the wrapper its cargo config or order
/// names, as its sccache start does: the caller's `RUSTC_WRAPPER` (`yard slot
/// run` sets it empty) is removed from the job's own command too, and the
/// order's still reaches it.
#[test]
fn a_model_jobs_command_drops_the_callers_wrapper_names() {
    let setup = Setup::new("sccache-model-command-env");
    let mut runner = setup.runner();
    runner.parent_env = vec![("RUSTC_WRAPPER".into(), "callers".into())];
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order.env = vec![(
        "CARGO_BUILD_RUSTC_WRAPPER".to_string(),
        "sccache".to_string(),
    )];
    let command = runner
        .model_command(JobKind::Build, &setup.root, &order)
        .unwrap();
    let env = |name: &str| {
        command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new(name))
            .map(|(_, value)| value.map(OsStr::to_os_string))
    };
    assert_eq!(env("RUSTC_WRAPPER"), None, "inherited from the caller");
    assert_eq!(
        env("CARGO_BUILD_RUSTC_WRAPPER"),
        Some(Some(OsString::from("sccache"))),
        "the order's own was lost"
    );
}

/// t-1105: a job's `PATH` starts with the directory of the `yard` yardd runs,
/// so the plain `yard` in a job is yardd's own build, not an older one.
#[test]
fn a_model_jobs_path_puts_the_running_yard_first() {
    let setup = Setup::new("path-yard-first");
    let runner = setup.runner();
    let order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    let command = runner
        .model_command(JobKind::Build, &setup.root, &order)
        .unwrap();
    let path = command
        .get_envs()
        .find(|(key, _)| *key == OsStr::new("PATH"))
        .and_then(|(_, value)| value.map(OsStr::to_os_string))
        .unwrap();
    let first = std::env::split_paths(&path).next().unwrap();
    assert_eq!(Some(first.as_path()), yard_binary().parent());
}

/// t-1105: an activation that is launched, and runs plain `yard` inside the
/// harness, runs the build yardd runs and not a stale `yard` that comes
/// earlier on the configured `PATH`; that `yard` takes `post --kind post`.
#[test]
fn an_activations_plain_yard_is_the_running_build() {
    let setup = Setup::new("path-yard-activation");
    // A local server stands for yardd: it takes one request and answers it
    // as yardd answers an accepted post.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = setup.config();
    config.url = Some(format!("http://{}", listener.local_addr().unwrap()));
    let runner = LiveJobRunner::new(config);
    let server = thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut got = Vec::new();
        let mut chunk = [0u8; 4096];
        let body = loop {
            let n = stream.read(&mut chunk).unwrap();
            got.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&got).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= length || n == 0 {
                    break (head.to_string(), body.to_string());
                }
            }
        };
        let answer = r#"{"ok":{"value":{},"text":"posted 1","code":0}}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )
        .unwrap();
        body
    });
    // A stale build, first on the configured `PATH` after the fake harness.
    let stale = setup.bin("yard");
    fs::write(&stale, "#!/bin/sh\necho stale-yard\nexit 3\n").unwrap();
    fs::set_permissions(&stale, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "command -v yard > \"$dir/yard.which\"\n\
         yard --version > \"$dir/yard.version\" 2>&1\n\
         yard post --kind post --from coordinator --text hi > \"$dir/yard.post\" 2>&1\n\
         echo $? > \"$dir/yard.post.status\"\n",
    )
    .unwrap();
    setup.record("DONE", "Posted.");
    let spec = JobSpec {
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(crate::ports::job_runner::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 120_000,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let key = "t-0-activation-1000-9";
    let job = runner.start(key, &spec).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read = |name: &str| fs::read_to_string(setup.bin(name)).unwrap();
    assert_eq!(
        read("yard.which").trim(),
        yard_binary().display().to_string()
    );
    let own = crate::testing::command(yard_binary())
        .arg("--version")
        .output()
        .unwrap();
    assert!(own.status.success());
    assert_eq!(read("yard.version"), String::from_utf8(own.stdout).unwrap());
    // The post was accepted: the CLI exited 0 on the server's answer, and
    // the server saw a `post` command of kind `post` with the activation's token.
    let post = read("yard.post");
    assert_eq!(read("yard.post.status").trim(), "0", "{post}");
    assert!(post.contains("posted 1"), "{post}");
    let (head, body) = server.join().unwrap();
    assert!(head.contains("Bearer role-token-for-9"), "{head}");
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sent["command"]["post"]["kind"], "post", "{body}");
}

/// t-1105: a job with a tools link keeps the running yard's directory ahead
/// of the link's `bin`, so a `yard` the tools carry does not shadow it.
#[test]
fn a_tools_link_does_not_put_a_stale_yard_ahead_of_the_running_one() {
    let setup = Setup::new("path-yard-tools");
    let runner = setup.runner();
    let tools = setup.root.join("tools-version");
    fs::create_dir_all(tools.join("bin")).unwrap();
    fs::write(tools.join("bin/yard"), "#!/bin/sh\nexit 3\n").unwrap();
    std::os::unix::fs::symlink(&tools, setup.root.join(TOOLS_LINK)).unwrap();
    let order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    let command = runner
        .model_command(JobKind::Build, &setup.root, &order)
        .unwrap();
    let path = command
        .get_envs()
        .find(|(key, _)| *key == OsStr::new("PATH"))
        .and_then(|(_, value)| value.map(OsStr::to_os_string))
        .unwrap();
    let dirs: Vec<_> = std::env::split_paths(&path).collect();
    let tools_bin = setup.root.join(TOOLS_LINK).join("bin");
    let at = |dir: &std::path::Path| dirs.iter().position(|d| d == dir).unwrap();
    assert_eq!(dirs[0].as_path(), yard_binary().parent().unwrap());
    assert!(at(&tools_bin) > 0);
}

/// t-1105: the running yard's directory goes first once, and a later copy
/// of it in the configured `PATH` is dropped.
#[test]
fn yard_first_puts_its_directory_first_once() {
    use crate::ports::job_runner::live::runner::yard_first;
    let path = OsString::from("/usr/bin:/opt/yard/bin:/bin");
    assert_eq!(
        yard_first(std::path::Path::new("/opt/yard/bin/yard"), &path),
        OsString::from("/opt/yard/bin:/usr/bin:/bin")
    );
    assert_eq!(yard_first(std::path::Path::new("yard"), &path), path);
}
