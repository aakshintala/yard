//! Fiber job session marks and cleanup, exercised with build jobs.

use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};

const SESSION: &str = "s_1";

/// A tool writes within the fake hub's own directory, not an activation's TMPDIR.
const TOOL: &str = "echo fiber-tool > tool-output";

/// The hub at `<home>/run/hub`. Each turn's tool output goes to
/// `<home>/turn-<n>`, and the turn ends once `<home>/hold` is not there. With
/// `<home>/spawn-detached` there, the turn first starts a command that leaves
/// it, whose pid goes to `<home>/child-<n>`.
fn hub(home: &Path) {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let home = home.to_path_buf();
    thread::spawn(move || {
        let env = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for turn in 1.. {
            let Ok((conn, _)) = listener.accept() else {
                return;
            };
            let (home, env) = (home.clone(), env.clone());
            thread::spawn(move || serve(conn, &home, turn, &env));
        }
    });
}

/// The test binary is not a macOS platform binary, so the session mark in
/// its environment remains visible to the cleanup scan.
#[test]
fn detached_tool_sleeper() {
    // hermetic: spawn_detached sets this only in the child test process.
    if std::env::var_os("YARD_TEST_FIBER_DETACHED").is_some() {
        thread::sleep(Duration::from_secs(300));
    }
}

/// Start a command with `env` in a session of its own, which outlives the
/// turn, as a tool that called `setsid` does. Answers its pid.
fn spawn_detached(env: &[(String, String)]) -> String {
    use std::os::unix::process::CommandExt;
    let mut command = crate::testing::command(std::env::current_exe().unwrap());
    let test = format!(
        "{}::detached_tool_sleeper",
        module_path!().split_once("::").unwrap().1
    );
    command
        .args(["--exact", &test])
        .env("YARD_TEST_FIBER_DETACHED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .envs(env.iter().cloned());
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    command.spawn().unwrap().id().to_string()
}

/// A detached command, ended with the test however the test ends. It is this
/// process's child and is never waited for, so its pid is not used again.
struct Detached(String);

impl Detached {
    /// The one the hub started in turn `turn`.
    fn of_turn(home: &Path, turn: u32) -> Detached {
        let path = home.join(format!("child-{turn}"));
        wait_for_file(&path);
        Detached(fs::read_to_string(path).unwrap())
    }

    /// One that carries the mark of the session the job `dir` started.
    fn marked(dir: &Path) -> Detached {
        let mark = ("YARD_FIBER_SESSION".to_string(), p(dir).to_string());
        Detached(spawn_detached(&[mark]))
    }

    fn runs(&self) -> bool {
        running(&self.0)
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        // SAFETY: kill takes plain integers and touches no memory.
        unsafe { libc::kill(self.0.parse().unwrap(), libc::SIGKILL) };
    }
}

fn serve(conn: UnixStream, home: &Path, turn: u32, env: &std::sync::Mutex<Vec<(String, String)>>) {
    let mut out = conn.try_clone().unwrap();
    let mut seq = 0;
    let mut send = |mut line: Value| {
        if line["kind"] != "command_accepted" && line["kind"] != "hub_hello" {
            seq += 1;
            line["seq"] = json!(seq);
        }
        line["schema_version"] = json!(1);
        line["session_id"] = json!(SESSION);
        let _ = writeln!(out, "{line}");
    };
    send(json!({"kind": "hub_hello", "payload": {"fiber_version": "0.0.0"}}));
    let mut started = false;
    for line in BufReader::new(conn).lines() {
        let Ok(line) = line else { return };
        let command: Value = serde_json::from_str(&line).unwrap();
        let args = &command["args"];
        if command["command"] == "prompt" || command["command"] == "steer" {
            let mut said = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(home.join("said"))
                .unwrap();
            writeln!(said, "{args}").unwrap();
        }
        if command["command"] == "close" && home.join("reject-close").exists() {
            fs::write(home.join("close-rejected"), "").unwrap();
            send(json!({"kind": "command_rejected", "payload": {
                "command_id": command["id"], "code": "refused"}}));
            continue;
        }
        let result = match command["command"].as_str().unwrap() {
            "start" => {
                started = true;
                *env.lock().unwrap() = args["env"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|pair| pair.as_str()?.split_once('='))
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect();
                fs::write(
                    home.join("start-env.json"),
                    serde_json::to_vec(&env).unwrap(),
                )
                .unwrap();
                json!({"session_id": SESSION})
            }
            // A resume: the session's history up to `last_seq` comes first.
            "subscribe" if !started && args["level"] != "summary" => json!({"last_seq": 1}),
            _ => json!({}),
        };
        send(json!({"kind": "command_accepted",
            "payload": {"command_id": command["id"], "result": result}}));
        match command["command"].as_str().unwrap() {
            "subscribe" if !started && args["level"] != "summary" => {
                send(json!({"kind": "session_started", "payload": {"supervised": true}}));
            }
            "prompt" => {
                let env = env.lock().unwrap().clone();
                if home.join("spawn-detached").exists() {
                    let pid = spawn_detached(&env);
                    supervise::write_atomic(&home.join(format!("child-{turn}")), &pid).unwrap();
                }
                let tool = fs::read_to_string(home.join("tool-command"))
                    .unwrap_or_else(|_| TOOL.to_string());
                let ran = crate::testing::command("sh")
                    .args(["-c", &tool])
                    .current_dir(home)
                    .env_remove("TMPDIR")
                    .envs(env.iter().cloned())
                    .output()
                    .unwrap();
                let said = [ran.stdout, ran.stderr].concat();
                supervise::write_atomic(
                    &home.join(format!("turn-{turn}")),
                    &String::from_utf8_lossy(&said),
                )
                .unwrap();
                while home.join("hold").exists() {
                    thread::sleep(Duration::from_millis(10));
                }
                if home.join("test-generation").exists() {
                    if !home.join("closed").exists() {
                        fs::write(home.join("late-write"), "late").unwrap();
                    }
                    fs::write(home.join("generation-finished"), "").unwrap();
                    continue;
                }
                send(
                    json!({"kind": "turn_started", "turn_id": "t_1", "payload": {"input": [
                    {"command_id": command["id"], "source": "driver", "type": "message",
                     "content": [{"type": "text", "text": "go"}]}]}}),
                );
                if fs::remove_file(home.join("compact")).is_ok() {
                    for _ in 0..3 {
                        send(json!({"kind": "compaction_completed", "turn_id": "t_1",
                            "payload": {"outcome": "completed", "tokens_before": 9}}));
                    }
                }
                send(
                    json!({"kind": "text_completed", "turn_id": "t_1", "action_id": "a_1",
                    "payload": {"text": "STATUS: DONE"}}),
                );
                send(json!({"kind": "turn_completed", "turn_id": "t_1",
                    "payload": {"outcome": "completed"}}));
            }
            "close" => {
                if home.join("test-generation").exists() {
                    fs::write(home.join("closed"), "").unwrap();
                }
                send(json!({"kind": "fiber_exited", "payload": {
                    "exit_code": 0, "final_action_id": "a_1", "text": "STATUS: DONE"}}))
            }
            _ => {}
        }
    }
}

/// A runner whose `example/` models run on Fiber, through the hub in `home`.
fn runner(setup: &Setup, home: &Path) -> LiveJobRunner {
    let mut config = setup.config();
    let mut entry = config.harness.table.remove("claude").unwrap();
    entry.carries_env = false;
    config.harness.table.insert("fiber".to_string(), entry);
    // The hub is found by the supervisor's `FIBER_HOME`. A `YARD_JOB` is
    // there only when these tests run in a job; yardd has none.
    let yard = setup.bin("yard-fiber");
    let script = format!(
        "#!/bin/sh\nunset YARD_JOB\nif [ -f '{}/pin' ]; then export YARD_TOOLS='{}/pin'; export PATH=\"$YARD_TOOLS/bin:$PATH\"; export PYTHONDONTWRITEBYTECODE=1; fi\nFIBER_HOME='{}' exec '{}' \"$@\"\n",
        home.display(),
        home.display(),
        home.display(),
        config.yard.display()
    );
    fs::write(&yard, script).unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();
    config.yard = yard;
    LiveJobRunner::new(config)
}

fn key(id: i64) -> String {
    format!("t-3-build-1-{id}")
}

/// Nothing is at `path`, not even a symlink that leads nowhere.
fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
}

/// t-3306: Fiber keeps the person's messages through a compaction, so the
/// ticket is not sent again.
#[test]
fn a_fiber_session_compacted_three_times_holds_the_ticket_once() {
    let setup = Setup::new("fiber-compact");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("compact"), "").unwrap();
    let runner = runner(&setup, &home);
    let mut spec = setup.spec(JobKind::Build);
    spec.brief = "TICKET-TEXT-7c1".to_string();
    spec.lane.restore = Some(spec.brief.clone());
    let job = runner.start(&key(9), &spec).unwrap();
    // A message posted back at a compaction is owed to the session: the run
    // does not end before the hub has it, as a steer or a further turn.
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(runner.compactions_confirmed(&job, true).unwrap(), Some(3));
    let said = fs::read_to_string(home.join("said")).unwrap();
    assert_eq!(said.matches("TICKET-TEXT-7c1").count(), 1, "{said}");
}

/// A held turn's detached command is gone once `end` has ended its job as
/// failed, and another session's still runs.
fn ends_the_detached_command(
    name: &str,
    timeout: Option<Duration>,
    end: impl Fn(&Setup, &LiveJobRunner),
) {
    let setup = Setup::new(name);
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("spawn-detached"), "").unwrap();
    fs::write(home.join("hold"), "").unwrap();
    let mut runner = runner(&setup, &home);
    Arc::make_mut(&mut runner.config).job_timeout = timeout;
    let other = Detached::marked(&setup.job_dir(&key(8)));
    let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    let tool = Detached::of_turn(&home, 1);
    let path = setup.job_dir(&key(9)).join(ORDER);
    let mut order: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    order["env"] = json!([["FIBER_HOME", p(&home)]]);
    fs::write(path, order.to_string()).unwrap();
    end(&setup, &runner);
    let state = runner.wait(&job).unwrap();
    let _ = fs::remove_file(home.join("hold"));
    assert_eq!(state, JobState::Failed);
    assert!(!tool.runs(), "a detached Fiber tool outlived its job");
    assert!(other.runs(), "another session's command was ended");
}

/// A lane session gets scratch even without a host TMPDIR and does not
/// collide with an activation whose ID is the same.
#[test]
fn fiber_lane_tmpdir_follows_the_resumed_job() {
    // hermetic: this marker is set only on the child test process.
    if std::env::var_os("YARD_TEST_FIBER_NO_TMP").is_none() {
        let name = format!(
            "{}::fiber_lane_tmpdir_follows_the_resumed_job",
            module_path!().split_once("::").unwrap().1
        );
        let output = crate::testing::command(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env("YARD_TEST_FIBER_NO_TMP", "1")
            // CI's archived tests have the binary, not a Cargo build cache.
            .env(
                crate::testing::YARD_TEST_BINARY,
                crate::testing::handed(yard_binary()),
            )
            .env_remove("TMPDIR")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let setup = Setup::new("fiber-lane-tmp");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(
        home.join("tool-command"),
        "printf scratch > \"$TMPDIR/probe\"",
    )
    .unwrap();
    let activation_runner = setup.runner();
    setup.record("DONE", "Looked.");
    fs::write(
        setup.bin("claude.pre"),
        "printf activation > \"$TMPDIR/probe\"\n",
    )
    .unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let activation = activation_runner
        .start(
            "t-0-activation-1000-9",
            &super::temp_dirs::activation(&setup, 9, "role-token"),
        )
        .unwrap();
    let activation_tmp = setup.root.join("tmp/a9");
    wait_for_file(&activation_tmp.join("probe"));
    let runner = runner(&setup, &home);
    let first = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    let env: Vec<(String, String)> =
        serde_json::from_slice(&fs::read(home.join("start-env.json")).unwrap()).unwrap();
    let old = PathBuf::from(&env.iter().find(|(name, _)| name == "TMPDIR").unwrap().1);
    assert_eq!(old, setup.root.join("tmp/j9"));
    assert_eq!(
        fs::read_to_string(activation_tmp.join("probe")).unwrap(),
        "activation"
    );
    assert!(gone(&old));
    fs::write(home.join("hold"), "").unwrap();
    let second = runner
        .resume(&key(10), &first, &setup.spec(JobKind::Build), "go on")
        .unwrap();
    wait_for_file(&home.join("turn-2"));
    let new = setup.root.join("tmp/j10");
    assert_eq!(fs::read_link(&old).unwrap(), new);
    assert_eq!(fs::read_to_string(new.join("probe")).unwrap(), "scratch");
    fs::remove_file(home.join("hold")).unwrap();
    assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
    assert!(gone(&old));
    assert!(gone(&new));
    assert_eq!(
        fs::read_to_string(activation_tmp.join("probe")).unwrap(),
        "activation"
    );
    fs::remove_file(setup.bin("claude.hold")).unwrap();
    assert_eq!(
        activation_runner.wait(&activation).unwrap(),
        JobState::Succeeded
    );
}

/// Older lane sessions did not record a temp path and remain resumable.
#[test]
fn a_fiber_lane_session_without_a_temp_record_still_resumes() {
    let setup = Setup::new("fiber-lane-old-tmp");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let first = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    fs::remove_file(setup.job_dir(&key(9)).join("session-tmpdir")).unwrap();
    let second = runner
        .resume(&key(10), &first, &setup.spec(JobKind::Build), "go on")
        .unwrap();
    assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
    assert!(home.join("turn-2").is_file());
}

#[test]
fn supervisor_forwards_pinned_tools_to_fiber_start() {
    let setup = Setup::new("fiber-pinned-env");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("pin"), "").unwrap();
    let runner = runner(&setup, &home);
    let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let env: Vec<(String, String)> =
        serde_json::from_slice(&fs::read(home.join("start-env.json")).unwrap()).unwrap();
    let alias = setup.job_dir(&key(9)).join("fiber-tools");
    assert!(env.contains(&("YARD_TOOLS".into(), p(&alias).into())));
    assert!(
        env.iter()
            .any(|(k, v)| k == "PATH" && std::env::split_paths(v).any(|p| p == alias.join("bin")))
    );
    assert!(env.contains(&("PYTHONDONTWRITEBYTECODE".into(), "1".into())));
}

/// A detached command the hub started for the job's session ends with the
/// job. The hub and another session's command do not.
#[test]
fn a_fiber_jobs_detached_tool_ends_with_the_job() {
    let setup = Setup::new("fiber-detached");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("spawn-detached"), "").unwrap();
    let runner = runner(&setup, &home);
    let other = Detached::marked(&setup.job_dir(&key(8)));
    let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    let tool = Detached::of_turn(&home, 1);
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!tool.runs(), "a detached Fiber tool outlived its job");
    assert!(other.runs(), "another session's command was ended");
    assert!(UnixStream::connect(home.join("run/hub")).is_ok());
}

#[test]
fn a_stopped_fiber_jobs_detached_tool_ends_with_the_job() {
    ends_the_detached_command("fiber-mark-stop", None, |_, runner| {
        runner.stop(&key(9)).unwrap();
    });
}

#[test]
fn a_timed_out_fiber_jobs_detached_tool_ends_with_the_job() {
    // This test sets its own timeout; the runner's default stays unchanged.
    let limit = Some(Duration::from_secs(10));
    ends_the_detached_command("fiber-mark-time", limit, |_, _| {});
}

/// The runner ends it when the supervisor died first.
#[test]
fn a_dead_supervisors_detached_fiber_tool_ends_with_the_job() {
    ends_the_detached_command("fiber-mark-dead", None, |setup, _| {
        kill_supervisor(setup, &key(9));
    });
}

/// The prompt cannot arrive before its session has been reported.
fn wait_for_live_session(dir: &Path) {
    assert!(
        dir.join("session").exists(),
        "prompt arrived before session was recorded"
    );
    assert!(!dir.join("exit").exists(), "supervisor already exited");
}

/// Recovery closes a generating session before publishing a lost result.
#[test]
fn a_dead_supervisors_generating_session_is_closed_before_lost() {
    let setup = Setup::new("fiber-generation-dead");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("hold"), "").unwrap();
    fs::write(home.join("test-generation"), "").unwrap();
    let runner = runner(&setup, &home);
    let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&home.join("turn-1"));
    let dir = setup.job_dir(&key(9));
    wait_for_live_session(&dir);
    let path = dir.join(ORDER);
    let mut order: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    order["env"] = json!([["FIBER_HOME", p(&home)]]);
    fs::write(path, order.to_string()).unwrap();
    kill_supervisor(&setup, &key(9));
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert!(
        home.join("closed").exists(),
        "session must close before lost"
    );
    fs::remove_file(home.join("hold")).unwrap();
    wait_for_file(&home.join("generation-finished"));
    assert!(!home.join("late-write").exists());
}

/// An unconfirmed close holds recovery until the hub accepts a retry.
#[test]
fn a_dead_supervisors_unconfirmed_close_does_not_publish_lost() {
    let setup = Setup::new("fiber-close-refused");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("hold"), "").unwrap();
    fs::write(home.join("reject-close"), "").unwrap();
    let runner = runner(&setup, &home);
    let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&home.join("turn-1"));
    let dir = setup.job_dir(&key(9));
    wait_for_live_session(&dir);
    let path = dir.join(ORDER);
    let mut order: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    order["env"] = json!([["FIBER_HOME", p(&home)]]);
    fs::write(path, order.to_string()).unwrap();
    kill_supervisor(&setup, &key(9));
    let deadline = Instant::now() + Duration::from_secs(30);
    let result = loop {
        let result = runner.wait_for(&job, Duration::ZERO);
        if !matches!(result, Ok(None)) {
            break result;
        }
        assert!(Instant::now() < deadline, "supervisor did not stop");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(home.join("close-rejected").exists());
    assert!(
        result.is_err(),
        "unconfirmed close must fail recovery: {result:?}"
    );
    assert!(!dir.join("exit").exists(), "lost must not be published");
    fs::remove_file(home.join("reject-close")).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap().trim(), "lost");
    fs::remove_file(home.join("hold")).unwrap();
}

/// Stopping the session a lost hub left behind ends its commands too.
#[test]
fn stopping_a_fiber_session_ends_its_detached_tool() {
    let setup = Setup::new("fiber-mark-session");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    // The runner finds the hub by the order's `FIBER_HOME`: this test's, never
    // the host's own.
    let path = setup.job_dir(&key(9)).join(ORDER);
    let mut order: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    order["env"] = json!([["FIBER_HOME", p(&home)]]);
    fs::write(&path, order.to_string()).unwrap();
    let tool = Detached::marked(&setup.job_dir(&key(9)));
    let other = Detached::marked(&setup.job_dir(&key(8)));
    let stop = runner.stop_session(&job, SESSION, Duration::from_secs(10));
    assert!(stop.unwrap().stopped);
    assert!(!tool.runs(), "the session's command outlived its stop");
    assert!(other.runs(), "another session's command was ended");
}

/// What keeps a Fiber job's end from ending the session's commands is named
/// in its log: at its own end, at the end the runner records for a dead
/// supervisor, and at a stop of its session. A dir where the mark's record
/// was cannot be read.
#[test]
fn a_fiber_end_that_cannot_look_is_named_in_the_jobs_log() {
    for end in ["own", "dead", "session"] {
        let setup = Setup::new("fiber-mark-unread");
        let home = setup.root.join("f");
        hub(&home);
        fs::write(home.join("hold"), "").unwrap();
        let runner = runner(&setup, &home);
        let job = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
        wait_for_file(&home.join("turn-1"));
        let dir = setup.job_dir(&key(9));
        let spoil = || {
            fs::remove_file(dir.join("fiber-session-mark")).unwrap();
            fs::create_dir(dir.join("fiber-session-mark")).unwrap();
        };
        match end {
            "own" => {
                spoil();
                fs::remove_file(home.join("hold")).unwrap();
                assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
            }
            "dead" => {
                let path = dir.join(ORDER);
                let mut order: Value =
                    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                order["env"] = json!([["FIBER_HOME", p(&home)]]);
                fs::write(path, order.to_string()).unwrap();
                spoil();
                kill_supervisor(&setup, &key(9));
                assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
            }
            _ => {
                fs::remove_file(home.join("hold")).unwrap();
                assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
                // This test's hub, never the host's own.
                let path = dir.join(ORDER);
                let order = fs::read_to_string(&path).unwrap();
                let mut order: Value = serde_json::from_str(&order).unwrap();
                order["env"] = json!([["FIBER_HOME", p(&home)]]);
                fs::write(&path, order.to_string()).unwrap();
                spoil();
                let stop = runner.stop_session(&job, SESSION, Duration::from_secs(10));
                assert!(stop.unwrap().stopped);
            }
        }
        let _ = fs::remove_file(home.join("hold"));
        let log = fs::read_to_string(dir.join("stderr")).unwrap();
        assert!(
            log.contains("could not read the Fiber session's mark"),
            "{end}: {log}"
        );
    }
}

/// A resumed session's commands carry the mark of the job that started it.
/// The job that resumes it ends them, and a late stop of the first job, which
/// has recorded its end, does not.
#[test]
fn a_resumed_fiber_jobs_end_looks_for_the_first_jobs_mark() {
    let setup = Setup::new("fiber-mark-resume");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let record = |id| fs::read_to_string(setup.job_dir(&key(id)).join("fiber-session-mark"));
    let first = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    fs::write(home.join("spawn-detached"), "").unwrap();
    fs::write(home.join("hold"), "").unwrap();
    let spec = setup.spec(JobKind::Build);
    let second = runner.resume(&key(10), &first, &spec, "go on").unwrap();
    let tool = Detached::of_turn(&home, 2);
    assert_eq!(record(9).unwrap(), p(&setup.job_dir(&key(9))));
    assert_eq!(record(10).unwrap(), record(9).unwrap());
    runner.stop(&key(9)).unwrap();
    assert!(
        tool.runs(),
        "the first job's stop ended the second's command"
    );
    fs::remove_file(home.join("hold")).unwrap();
    assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
    assert!(!tool.runs(), "a detached Fiber tool outlived its job");
}

/// A session started before sessions had a mark: the job that resumes it runs
/// and ends as before, records no mark and ends no command.
#[test]
fn a_resumed_fiber_session_with_no_recorded_mark_is_left_alone() {
    let setup = Setup::new("fiber-mark-old");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let first = runner.start(&key(9), &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    fs::remove_file(setup.job_dir(&key(9)).join("fiber-session-mark")).unwrap();
    fs::write(home.join("spawn-detached"), "").unwrap();
    let spec = setup.spec(JobKind::Build);
    let second = runner.resume(&key(10), &first, &spec, "go on").unwrap();
    let tool = Detached::of_turn(&home, 2);
    assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
    assert!(tool.runs(), "a command was ended by a guessed mark");
    assert!(gone(&setup.job_dir(&key(10)).join("fiber-session-mark")));
}
