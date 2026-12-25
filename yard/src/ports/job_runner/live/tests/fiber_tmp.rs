//! An activation's temp dir on Fiber, whose hub gives a session its
//! environment once, when it starts, and never on a resume (t-1691). A fake
//! hub keeps that environment and runs one tool command with it each turn,
//! so no model is started.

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
/// `<home>/turn-<n>`, and the turn ends once `<home>/hold` is not there.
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
                    use std::os::unix::process::CommandExt;
                    let mut command = crate::testing::command("sh");
                    command
                        .args(["-c", "exec sleep 300"])
                        .envs(env.iter().cloned());
                    // SAFETY: setsid is async-signal-safe and touches no memory.
                    unsafe {
                        command.pre_exec(|| {
                            if libc::setsid() == -1 {
                                Err(std::io::Error::last_os_error())
                            } else {
                                Ok(())
                            }
                        });
                    }
                    let child = command.spawn().unwrap();
                    supervise::write_atomic(
                        &home.join(format!("child-{turn}")),
                        &child.id().to_string(),
                    )
                    .unwrap();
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

/// A detached tool started by the hub ends with its Fiber job.
#[test]
fn a_fiber_jobs_detached_tool_ends_with_the_job() {
    let setup = Setup::new("fiber-detached");
    let home = setup.root.join("f");
    hub(&home);
    fs::write(home.join("spawn-detached"), "").unwrap();
    let runner = runner(&setup, &home);
    let job = runner
        .start(&key(9), &activation(&setup, 9, "role-token"))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let pid: i32 = fs::read_to_string(home.join("child-1"))
        .unwrap()
        .parse()
        .unwrap();
    // SAFETY: the signal targets only the child this test started.
    let survived = unsafe { libc::kill(pid, 0) == 0 };
    if survived {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    assert!(!survived, "a detached Fiber tool outlived its job");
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
