//! An activation's temp dir on Fiber, whose hub gives a session its
//! environment once, when it starts, and never on a resume (t-1691). A fake
//! hub keeps that environment and runs one tool command with it each turn,
//! so no model is started. Also what the end of a Fiber job kills of what its
//! session started (t-1762): the hub then starts a detached command too.

use super::temp_dirs::activation;
use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};

const SESSION: &str = "s_1";

/// The tool command of each turn: what the session finds in its `TMPDIR`,
/// then a write of the file every role would name the same.
const TOOL: &str = "printf '%s|' \"$(cd \"$TMPDIR\" && pwd -P)\"; ls -A \"$TMPDIR\" | tr -d '\\n'; \
     ls -ldL \"$TMPDIR\" | cut -c1-10 | sed 's/^/|/'; echo mine > \"$TMPDIR/r2.txt\"";

/// The hub at `<home>/run/hub`. Each turn's tool output goes to
/// `<home>/turn-<n>`, and the turn ends once `<home>/hold` is not there. With
/// `<home>/spawn-detached` there, the turn first starts a command that leaves
/// it, whose pid goes to `<home>/child-<n>`.
fn hub(home: &Path) {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let home = home.to_path_buf();
    thread::spawn(move || {
        let mut env = Vec::new();
        for turn in 1.. {
            let Ok((conn, _)) = listener.accept() else {
                return;
            };
            serve(conn, &home, turn, &mut env);
        }
    });
}

/// Start a command with `env` in a session of its own, which outlives the
/// turn, as a tool that called `setsid` does. Answers its pid.
fn spawn_detached(env: &[(String, String)]) -> String {
    use std::os::unix::process::CommandExt;
    let mut command = crate::testing::command("sleep");
    command
        .arg("300")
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

fn serve(conn: UnixStream, home: &Path, turn: u32, env: &mut Vec<(String, String)>) {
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
        let result = match command["command"].as_str().unwrap() {
            "start" => {
                started = true;
                *env = args["env"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|pair| pair.as_str()?.split_once('='))
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect();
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
                if home.join("spawn-detached").exists() {
                    let pid = spawn_detached(env);
                    supervise::write_atomic(&home.join(format!("child-{turn}")), &pid).unwrap();
                }
                let ran = crate::testing::command("sh")
                    .args(["-c", TOOL])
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
                send(
                    json!({"kind": "turn_started", "turn_id": "t_1", "payload": {"input": [
                    {"command_id": command["id"], "source": "driver", "type": "message",
                     "content": [{"type": "text", "text": "go"}]}]}}),
                );
                send(
                    json!({"kind": "text_completed", "turn_id": "t_1", "action_id": "a_1",
                    "payload": {"text": "STATUS: DONE"}}),
                );
                send(json!({"kind": "turn_completed", "turn_id": "t_1",
                    "payload": {"outcome": "completed"}}));
            }
            "close" => send(json!({"kind": "fiber_exited", "payload": {
                "exit_code": 0, "final_action_id": "a_1", "text": "STATUS: DONE"}})),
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
        "#!/bin/sh\nunset YARD_JOB\nFIBER_HOME='{}' exec '{}' \"$@\"\n",
        home.display(),
        config.yard.display()
    );
    fs::write(&yard, script).unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();
    config.yard = yard;
    LiveJobRunner::new(config)
}

fn key(id: i64) -> String {
    format!("t-0-activation-1000-{id}")
}

/// Nothing is at `path`, not even a symlink that leads nowhere.
fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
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
    runner.config.job_timeout = timeout;
    let other = Detached::marked(&setup.job_dir(&key(8)));
    let job = runner
        .start(&key(9), &activation(&setup, 9, "role-token"))
        .unwrap();
    let tool = Detached::of_turn(&home, 1);
    end(&setup, &runner);
    let state = runner.wait(&job).unwrap();
    let _ = fs::remove_file(home.join("hold"));
    assert_eq!(state, JobState::Failed);
    assert!(!tool.runs(), "a detached Fiber tool outlived its job");
    assert!(other.runs(), "another session's command was ended");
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
    let job = runner
        .start(&key(9), &activation(&setup, 9, "role-token"))
        .unwrap();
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
    let limit = Some(Duration::from_secs(20));
    ends_the_detached_command("fiber-mark-time", limit, |_, _| {});
}

/// The runner ends it when the supervisor died first.
#[test]
fn a_dead_supervisors_detached_fiber_tool_ends_with_the_job() {
    ends_the_detached_command("fiber-mark-dead", None, |setup, _| {
        kill_supervisor(setup, &key(9));
    });
}

/// Stopping the session a lost hub left behind ends its commands too.
#[test]
fn stopping_a_fiber_session_ends_its_detached_tool() {
    let setup = Setup::new("fiber-mark-session");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let job = runner
        .start(&key(9), &activation(&setup, 9, "role-token"))
        .unwrap();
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
        let job = runner
            .start(&key(9), &activation(&setup, 9, "role-token"))
            .unwrap();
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
    let first = runner
        .start(&key(9), &activation(&setup, 9, "role-token"))
        .unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    fs::write(home.join("spawn-detached"), "").unwrap();
    fs::write(home.join("hold"), "").unwrap();
    let spec = activation(&setup, 10, "role-token");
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
    let first = runner
        .start(&key(9), &activation(&setup, 9, "role-token"))
        .unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    fs::remove_file(setup.job_dir(&key(9)).join("fiber-session-mark")).unwrap();
    fs::write(home.join("spawn-detached"), "").unwrap();
    let spec = activation(&setup, 10, "role-token");
    let second = runner.resume(&key(10), &first, &spec, "go on").unwrap();
    let tool = Detached::of_turn(&home, 2);
    assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
    assert!(tool.runs(), "a command was ended by a guessed mark");
    assert!(gone(&setup.job_dir(&key(10)).join("fiber-session-mark")));
}

/// Activation 9 starts a conversation, 10 and 11 resume it: each one's tools
/// write in that activation's own new dir, though the session's `TMPDIR` is
/// still the path 9 gave it, and each end leaves neither the dir nor the path.
#[test]
fn a_resumed_fiber_session_writes_in_its_own_activations_temp_dir() {
    let setup = Setup::new("fiber-tmp");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let tmp = setup.root.join("tmp");
    let mut before: Option<JobHandle> = None;
    for (turn, id) in [(1, 9), (2, 10), (3, 11)] {
        fs::write(home.join("hold"), "").unwrap();
        let spec = activation(&setup, id, &format!("role-token-{id}"));
        let job = match &before {
            None => runner.start(&key(id), &spec),
            Some(from) => {
                assert!(runner.can_resume(from), "{id}");
                runner.resume(&key(id), from, &spec, "What changed.")
            }
        }
        .unwrap();
        let turn = home.join(format!("turn-{turn}"));
        wait_for_file(&turn);
        let own = tmp.join(format!("a{id}"));
        assert_eq!(
            fs::read_to_string(&turn).unwrap().trim(),
            format!("{}||drwx------", own.canonicalize().unwrap().display())
        );
        assert!(own.join("r2.txt").is_file(), "{id}");
        // An earlier activation asked about again leaves this one's path.
        if let Some(from) = &before {
            assert_eq!(runner.wait(from).unwrap(), JobState::Succeeded);
            assert!(tmp.join("a9/r2.txt").is_file(), "{id}");
        }
        fs::remove_file(home.join("hold")).unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded, "{id}");
        assert!(gone(&own) && gone(&tmp.join("a9")), "{id}");
        before = Some(job);
    }
}

/// A resumed activation that is stopped, or whose supervisor dies, leaves
/// neither its dir nor the path that led there.
#[test]
fn a_stopped_or_dead_resumed_activation_leaves_no_temp_dir() {
    for dead in [false, true] {
        let setup = Setup::new("fiber-tmp-died");
        let home = setup.root.join("f");
        hub(&home);
        let runner = runner(&setup, &home);
        let tmp = setup.root.join("tmp");
        let first = runner
            .start(&key(9), &activation(&setup, 9, "role-token"))
            .unwrap();
        assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
        fs::write(home.join("hold"), "").unwrap();
        let spec = activation(&setup, 10, "role-token");
        let job = runner.resume(&key(10), &first, &spec, "go on").unwrap();
        wait_for_file(&home.join("turn-2"));
        assert!(tmp.join("a9/r2.txt").is_file(), "dead: {dead}");
        if dead {
            kill_supervisor(&setup, &key(10));
            assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
        } else {
            runner.stop(&key(10)).unwrap();
        }
        assert!(gone(&tmp.join("a9")) && gone(&tmp.join("a10")), "{dead}");
        let _ = fs::remove_file(home.join("hold"));
    }
}

/// A conversation with no record of the path it was started with cannot be
/// led to a new dir, so it is not resumed.
#[test]
fn a_fiber_session_with_no_recorded_temp_dir_is_not_resumed() {
    let setup = Setup::new("fiber-tmp-old");
    let home = setup.root.join("f");
    hub(&home);
    let runner = runner(&setup, &home);
    let spec = activation(&setup, 9, "role-token");
    let job = runner.start(&key(9), &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(runner.can_resume(&job));
    fs::remove_file(setup.job_dir(&key(9)).join("session-tmpdir")).unwrap();
    assert!(!runner.can_resume(&job));
}
