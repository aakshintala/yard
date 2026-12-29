//! A review job on the fiber harness, whose hub runs the session with none
//! of the job's environment (`carries_env = false`), ends with `yard job
//! end` from what its prompt says (t-483). A fake hub stands in for
//! Fiber's: it runs the command the prompt gives in a shell with only the
//! environment `start` gave the session, as a session in the hub would, and
//! keeps a session log of what the session was given and did, as Fiber does.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::*;
use crate::ports::job_runner::JobKind;
use crate::service::actor;

const LANE: &str = "yard_lane_testtokenforthefiberhub";
const SESSION: &str = "s_fiber_end";

/// What the fake hub saw of the session it ran.
struct Seen {
    prompt: String,
    /// The `NAME=value` pairs `start` gave the session.
    env: Vec<String>,
    /// The token file's mode while the session ran, if it existed.
    mode: Option<u32>,
    /// What the shell printed for the command the prompt gave, if any.
    ran: Option<String>,
    /// The slots held (number to key) while a `Builds` turn's build ran.
    held: std::collections::BTreeMap<u32, String>,
    /// The hub's own session log: the prompt, and the command the session
    /// ran with its output.
    log: String,
}

/// How the session's one turn goes.
#[derive(Clone, Copy, PartialEq)]
enum Turn {
    /// It ends the job with the command its prompt gives.
    Ends,
    /// It ends the job, and the token file is made unremovable meanwhile.
    TokenHeld,
    /// It runs a build through the command its prompt gives for `yard slot
    /// run`, then ends the job.
    Builds,
    /// It ends nothing, and Fiber exits with an error.
    Fails,
    /// It ends nothing and runs until the job is stopped.
    Stopped,
}

/// A fake hub at `<home>/run/hub` that serves one turn: it acks `start`,
/// `subscribe` and `prompt`, runs the prompt's ending command with the
/// outcome `approved` and an empty list of findings, writes the session log
/// at `<home>/sessions/<id>.jsonl`, then reports the command as a tool call,
/// completes the turn and exits at `close`. `turn` changes that: see
/// [`Turn`]. For `TokenHeld` it replaces the token file by a directory that
/// holds a file, so it cannot be removed; for `Stopped` it completes the
/// turn only at `cancel`; for `Builds` it first runs the prompt's build
/// command with [`BUILD`] as the build, and `ran` holds what both printed.
/// Its commands run in `worktree`, as a session in the hub would.
fn hub(
    home: &Path,
    token_file: PathBuf,
    worktree: PathBuf,
    slots: Arc<crate::service::gate::BuildSlots>,
    turn: Turn,
    prior: Option<(Vec<String>, String)>,
) -> mpsc::Receiver<Seen> {
    fs::create_dir_all(home.join("run")).unwrap();
    let session_log = home.join("sessions").join(format!("{SESSION}.jsonl"));
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut out = conn.try_clone().unwrap();
        let mut seq = 0u64;
        let mut env: Vec<String> = prior
            .as_ref()
            .map(|(env, _)| env.clone())
            .unwrap_or_default();
        let mut send = |out: &mut std::os::unix::net::UnixStream, mut line: Value| {
            if line["kind"] != "command_accepted" {
                seq += 1;
                line["seq"] = json!(seq);
            }
            let _ = writeln!(out, "{line}");
        };
        let hello =
            json!({"kind":"hub_hello","schema_version":1,"payload":{"fiber_version":"0.0.0"}});
        let _ = writeln!(out, "{hello}");
        for line in BufReader::new(conn).lines() {
            let Ok(line) = line else { return };
            let cmd: Value = serde_json::from_str(&line).unwrap();
            let id = cmd["id"].as_str().unwrap().to_string();
            let accept = |result: Value| json!({"kind":"command_accepted","payload":{"command_id":id,"result":result}});
            match cmd["command"].as_str().unwrap() {
                "start" => {
                    env = serde_json::from_value(cmd["args"]["env"].clone()).unwrap_or_default();
                    send(&mut out, accept(json!({"session_id": SESSION})));
                }
                "subscribe" if prior.is_some() => {
                    send(&mut out, accept(json!({"last_seq": 1})));
                    send(
                        &mut out,
                        json!({"kind":"session_started", "session_id":SESSION,
                        "schema_version":1, "payload":{"supervised":true}}),
                    );
                }
                "subscribe" | "model" => send(&mut out, accept(json!({}))),
                "prompt" => {
                    send(&mut out, accept(Value::Null));
                    let prompt = cmd["args"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    let mode = fs::metadata(&token_file)
                        .ok()
                        .map(|meta| meta.permissions().mode() & 0o777);
                    let ending = match turn {
                        Turn::Builds => build_command(&prompt).zip(ending_command(&prompt)).map(
                            |(build, end)| {
                                let refused = prior
                                    .as_ref()
                                    .map(|(_, key)| {
                                        let line = build
                                            .replace(" -- ", &format!(" --job '{key}' -- "))
                                            .replace(BUILD, "true");
                                        format!("{line} && echo UNEXPECTED_SUCCESS\n")
                                    })
                                    .unwrap_or_default();
                                format!("{refused}{build}\n{end}")
                            },
                        ),
                        _ => ending_command(&prompt),
                    };
                    let mut held = std::collections::BTreeMap::new();
                    let ran = match turn {
                        Turn::Ends | Turn::TokenHeld => ending
                            .as_deref()
                            .map(|script| run_shell(script, &worktree, &env, || {})),
                        // The build waits for the go-ahead file, which is
                        // made only once a slot is seen held.
                        Turn::Builds => ending.as_deref().map(|script| {
                            run_shell(script, &worktree, &env, || {
                                let until = std::time::Instant::now() + Duration::from_secs(20);
                                while held.is_empty() && std::time::Instant::now() < until {
                                    held = slots.numbers();
                                    std::thread::sleep(Duration::from_millis(20));
                                }
                                fs::write(worktree.join(GO), "").unwrap();
                            })
                        }),
                        Turn::Fails | Turn::Stopped => None,
                    };
                    if turn == Turn::TokenHeld {
                        fs::remove_file(&token_file).unwrap();
                        fs::create_dir_all(token_file.join("held")).unwrap();
                    }
                    let command = ran.as_ref().and(ending).unwrap_or_default();
                    let output = ran.clone().unwrap_or_default();
                    let log = [
                        json!({"type":"prompt","text":prompt}),
                        json!({"type":"tool_call","name":"shell","command":command,
                            "output":output}),
                    ]
                    .map(|line| format!("{line}\n"))
                    .concat();
                    fs::create_dir_all(session_log.parent().unwrap()).unwrap();
                    fs::write(&session_log, &log).unwrap();
                    tx.send(Seen {
                        prompt,
                        env: env.clone(),
                        mode,
                        ran,
                        held,
                        log,
                    })
                    .unwrap();
                    let started = json!({"kind":"turn_started","session_id":SESSION,
                        "schema_version":1,"turn_id":"t_1","payload":{"input":[{
                        "command_id":id,"content":[],"source":"driver","type":"message"}]}});
                    if turn == Turn::Stopped {
                        send(&mut out, started);
                        continue;
                    }
                    for line in [
                        json!({"kind":"turn_started","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"input":[{"command_id":id,"content":[],
                            "source":"driver","type":"message"}]}}),
                        json!({"kind":"tool_call_requested","session_id":SESSION,
                            "schema_version":1,"turn_id":"t_1","action_id":"a_0",
                            "payload":{"name":"shell","arguments":{"command":command}}}),
                        json!({"kind":"tool_call_completed","session_id":SESSION,
                            "schema_version":1,"turn_id":"t_1","action_id":"a_0",
                            "payload":{"status":"completed",
                                "content":[{"type":"text","text":output}]}}),
                        json!({"kind":"text_completed","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","action_id":"a_1","payload":{"text":"DONE"}}),
                        json!({"kind":"turn_completed","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"outcome":"completed"}}),
                    ] {
                        send(&mut out, line);
                    }
                }
                "cancel" => {
                    send(&mut out, accept(Value::Null));
                    send(
                        &mut out,
                        json!({"kind":"turn_completed","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"outcome":"cancelled"}}),
                    );
                }
                "close" => {
                    send(&mut out, accept(Value::Null));
                    let code = match turn {
                        Turn::Fails => 1,
                        _ => 0,
                    };
                    send(
                        &mut out,
                        json!({"kind":"fiber_exited","session_id":SESSION,"schema_version":1,
                            "payload":{"exit_code":code,"text":"DONE"}}),
                    );
                }
                _ => {}
            }
        }
    });
    rx
}

/// The command the prompt's "Ending this job" section gives, filled in
/// with the outcome `approved` and an empty list of findings.
fn ending_command(prompt: &str) -> Option<String> {
    let section = prompt.split("## Ending this job").nth(1)?;
    let block = section.split("```\n").nth(1)?.split("\n```").next()?;
    Some(
        block
            .replace("<outcome>", "approved")
            .replace("<the form>", r#"{"findings": []}"#),
    )
}

/// The build a `Builds` turn runs in a slot: it prints a line the test
/// looks for.
const BUILD: &str = "sh -c 'until [ -e .go-ahead ]; do sleep 0.02; done; echo built-in-a-slot'";

/// The file the build waits for, in the worktree.
const GO: &str = ".go-ahead";

/// The command the prompt's "Building in a slot" section gives, with
/// [`BUILD`] as the build.
fn build_command(prompt: &str) -> Option<String> {
    let section = prompt.split("## Building in a slot").nth(1)?;
    let block = section.split("```\n").nth(1)?.split("\n```").next()?;
    Some(block.replace("<command>", BUILD))
}

/// Run `script` in `cwd` as a session in the hub would: a shell with no
/// environment but `PATH` and the `env` pairs of its `start`. What it
/// printed comes back.
/// `during` runs once the shell is started, before it is waited for.
fn run_shell(script: &str, cwd: &Path, env: &[String], during: impl FnOnce()) -> String {
    let child = crate::testing::command("/bin/sh")
        .arg("-c")
        .arg(script)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(env.iter().filter_map(|pair| pair.split_once('=')))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    during();
    let out = child.wait_with_output().unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A review job of a claimed ticket, with the lane's token issued for it,
/// and its job dir with an order on the fiber harness that carries the
/// environment as `carries_env` says. The supervisor runs it through a fake
/// hub; what the hub saw, the job dir and the job's id come back.
fn fiber_review(
    name: &str,
    carries_env: bool,
    turn: Turn,
) -> (World, Seen, PathBuf, crate::types::JobId) {
    let world = world_from(
        name,
        Duration::from_secs(5),
        None,
        Some(false),
        &crate::config::testing::full("yard.db"),
    );
    let address = world.config.job_api_url().unwrap();
    let ticket = super::tickets::ticket_n(&world, 1, "example/widgets", "Work", "", None);
    let holder = "run@lane-host";
    world
        .store
        .claim(ticket, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    world
        .store
        .issue_job_token(ticket, holder, &actor::hash(LANE), &job.key)
        .unwrap();

    let dir = world.dir.join("jobs").join(&job.key);
    fs::create_dir_all(&dir).unwrap();
    // The lane's worktree, where `yard slot run` finds the worktrees root.
    let worktree = world
        .config
        .worktrees
        .join("example/widgets")
        .join(ticket.to_string());
    fs::create_dir_all(&worktree).unwrap();
    let init = crate::testing::command("git")
        .args(["init", "-q"])
        .current_dir(&worktree)
        .status()
        .unwrap();
    assert!(init.success());
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": "review", "ticket": ticket, "worktree": worktree, "findings": [],
        "model": "fiber/m", "start_within_secs": null,
        "ending": include_str!("../../../../briefs/ending.md"),
        "harness": {"name": "fiber", "program": "fiber", "model": "fiber/m",
            "idle_secs": 30, "tool_idle_secs": 30, "carries_env": carries_env},
    });
    fs::write(dir.join("order.json"), order.to_string()).unwrap();

    // A short home: a socket path has a 103-byte limit.
    let home = PathBuf::from("/tmp").join(format!("yfe-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let seen = hub(
        &home,
        dir.join(crate::ports::job_runner::builtin::TOKEN_FILE),
        worktree,
        world.shared.slots(&world.config.service.host),
        turn,
        None,
    );
    // The supervisor's environment, as the runner sets it for a lane job.
    let mut supervisor = crate::testing::command(crate::testing::yard_binary());
    supervisor
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", &job.key);
    // The job dir's `ctl` is past a socket path's limit under the temp dir:
    // a stop goes to this short one, which the supervisor serves alike.
    let ctl = home.join("ctl");
    if turn == Turn::Stopped {
        supervisor.arg("--send-socket").arg(&ctl);
    }
    crate::ports::job_runner::live::reach_at(&mut supervisor, &address);
    let mut supervisor = supervisor.spawn().unwrap();
    let seen = seen.recv_timeout(Duration::from_secs(30));
    if turn == Turn::Stopped {
        let stream = std::os::unix::net::UnixStream::connect(&ctl).unwrap();
        writeln!(&stream, "stop").unwrap();
        let mut answer = String::new();
        BufReader::new(&stream).read_line(&mut answer).unwrap();
        assert_eq!(answer.trim(), "stopping");
    }
    let status = supervisor.wait().unwrap();
    let _ = fs::remove_dir_all(&home);
    assert!(
        status.success(),
        "{}",
        fs::read_to_string(dir.join("stderr")).unwrap_or_default()
    );
    (world, seen.unwrap(), dir, job.id)
}

/// Every file the job dir holds, as text.
fn every_file(dir: &Path) -> Vec<(PathBuf, String)> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let text = fs::read(&path).ok()?;
            Some((path, String::from_utf8_lossy(&text).into_owned()))
        })
        .collect()
}

#[test]
fn a_fiber_review_job_ends_with_yard_job_end_from_its_prompt() {
    let (world, seen, dir, job) = fiber_review("fiber-end", false, Turn::Ends);
    let ran = seen.ran.unwrap_or_else(|| {
        panic!(
            "the prompt gives no command to end the job:\n{}",
            seen.prompt
        )
    });
    assert_eq!(ran.trim(), "recorded", "{}", seen.prompt);
    let handoff = world.store.handoff(job).unwrap().expect("no handoff");
    assert_eq!(handoff.outcome, "approved");
    // The prompt names the program and the key; yardd and the token file
    // are in the session's environment, not in its commands.
    let yard = crate::testing::yard_binary();
    let key = dir.file_name().unwrap().to_str().unwrap();
    let token_file = dir.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let url = world.config.job_api_url().unwrap();
    for part in [yard.display().to_string(), key.to_string()] {
        assert!(seen.prompt.contains(&part), "{part}: {}", seen.prompt);
    }
    for part in [
        url.clone(),
        token_file.display().to_string(),
        "env -u".to_string(),
        "YARD_".to_string(),
    ] {
        assert!(!seen.prompt.contains(&part), "{part}: {}", seen.prompt);
    }
    for pair in [format!("YARD_URL={url}"), "YARD_TOKEN=".to_string()] {
        assert!(seen.env.contains(&pair), "{pair}: {:?}", seen.env);
    }
    let conversation = format!("/.sessions/{key}/token");
    assert!(
        seen.env
            .iter()
            .any(|pair| { pair.starts_with("YARD_TOKEN_FILE=") && pair.ends_with(&conversation) }),
        "{:?}",
        seen.env
    );
    assert!(seen.env.iter().all(|pair| !pair.contains(LANE)));
    // The file held the token, for its owner only, while the session ran,
    // and is gone at the end.
    assert_eq!(seen.mode, Some(0o600));
    assert!(!token_file.exists());
    // The token's value is in no prompt and no file the job leaves: yard's
    // session log, the record, the order or its output. Nor is it in the
    // hub's own session log, which holds the command the session ran and
    // what it printed.
    assert!(!seen.prompt.contains(LANE));
    for (path, text) in every_file(&dir) {
        assert!(!text.contains(LANE), "{}", path.display());
    }
    assert!(seen.log.contains("job end approved"), "{}", seen.log);
    assert!(!seen.log.contains(LANE), "{}", seen.log);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(events.contains("job end approved"), "{events}");
}

/// A token file the run cannot remove is not let go quietly: the job's
/// stderr names it. The runner removes it before it takes the job as ended
/// (`ports::job_runner::live::tests`).
#[test]
fn a_token_file_the_run_cannot_remove_is_named_in_its_stderr() {
    let (_world, _seen, dir, _job) = fiber_review("fiber-end-held", false, Turn::TokenHeld);
    let token = dir.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    let stderr = fs::read_to_string(dir.join("stderr")).unwrap();
    let note = format!("yard: could not remove {}", token.display());
    assert!(stderr.contains(&note), "{stderr}");
    let _ = fs::remove_dir_all(&token);
}

/// A Fiber job that fails, and one that is stopped while its session runs,
/// held the token while the session ran and leave no token file.
#[test]
fn a_fiber_job_that_fails_or_is_stopped_leaves_no_token_file() {
    for (name, turn) in [
        ("fiber-end-fails", Turn::Fails),
        ("fiber-end-stopped", Turn::Stopped),
    ] {
        let (_world, seen, dir, _job) = fiber_review(name, false, turn);
        assert_eq!(seen.mode, Some(0o600), "{name}");
        assert!(
            !dir.join(crate::ports::job_runner::builtin::TOKEN_FILE)
                .exists(),
            "{name}"
        );
        let ended = fs::read_to_string(dir.join("exit")).unwrap();
        match turn {
            Turn::Stopped => assert_eq!(ended, "stopped"),
            _ => {
                let record = dir.join(crate::ports::job_runner::builtin::RECORD);
                let record: Value =
                    serde_json::from_str(&fs::read_to_string(record).unwrap()).unwrap();
                assert_ne!(record["status"], "success", "{name}: {record}");
            }
        }
    }
}

/// sy#2377: a build through `yard slot run` in a session with none of the
/// job's environment takes a slot and runs, from what the prompt says.
#[test]
fn a_fiber_job_builds_in_a_slot_with_the_command_its_prompt_gives() {
    let (world, seen, dir, job) = fiber_review("fiber-build", false, Turn::Builds);
    let job_key = dir.file_name().unwrap().to_string_lossy().to_string();
    let ran = seen.ran.unwrap_or_else(|| {
        panic!(
            "the prompt gives no command to build in a slot:\n{}",
            seen.prompt
        )
    });
    assert!(ran.contains("built-in-a-slot"), "{ran}\n{}", seen.prompt);
    // While the build ran, a slot was held, by the job's key.
    assert!(
        seen.held.len() == 1 && seen.held.values().all(|key| key.starts_with(&job_key)),
        "{:?}\n{ran}",
        seen.held
    );
    assert!(ran.trim_end().ends_with("recorded"), "{ran}");
    let host = world.config.service.host.clone();
    assert!(world.shared.slots(&host).numbers().is_empty(), "{ran}");
    assert!(world.store.handoff(job).unwrap().is_some());
    assert!(!seen.prompt.contains(LANE));
    assert!(!seen.log.contains(LANE), "{}", seen.log);
    for (path, text) in every_file(&dir) {
        assert!(!text.contains(LANE), "{}", path.display());
    }
}

/// A resumed Fiber session retains its first environment while the conversation
/// path follows the current job. An ended key must not acquire a slot.
#[test]
fn a_resumed_fiber_job_builds_with_the_same_command_and_refuses_an_ended_key() {
    let (world, first, first_dir, first_id) = fiber_review("fiber-resume", false, Turn::Ends);
    let first_key = first_dir.file_name().unwrap().to_str().unwrap().to_string();
    let ticket = TicketId(1);
    let run = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.id == first_id)
        .unwrap()
        .run;
    world
        .store
        .finish_job(
            first_id,
            crate::ports::job_runner::JobState::Succeeded,
            "log",
            None,
        )
        .unwrap();
    let second = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let token = "yard_lane_secondtokenforthefiberhub";
    world
        .store
        .issue_job_token(ticket, "run@lane-host", &actor::hash(token), &second.key)
        .unwrap();
    let dir = world.dir.join("jobs").join(&second.key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let mut order: Value =
        serde_json::from_str(&fs::read_to_string(first_dir.join("order.json")).unwrap()).unwrap();
    order["resume"] = json!(first_key);
    order["resume_session"] = json!(SESSION);
    fs::write(dir.join("order.json"), order.to_string()).unwrap();
    let worktree = world
        .config
        .worktrees
        .join("example/widgets")
        .join(ticket.to_string());
    let home = PathBuf::from("/tmp").join(format!("yfe-{}-resume-second", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let seen = hub(
        &home,
        dir.join(crate::ports::job_runner::builtin::TOKEN_FILE),
        worktree,
        world.shared.slots(&world.config.service.host),
        Turn::Builds,
        Some((first.env.clone(), first_key.clone())),
    );
    let mut supervisor = crate::testing::command(crate::testing::yard_binary());
    supervisor
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", token)
        .env("YARD_JOB", &second.key);
    crate::ports::job_runner::live::reach_at(&mut supervisor, &world.config.job_api_url().unwrap());
    let mut supervisor = supervisor.spawn().unwrap();
    let seen = seen.recv_timeout(Duration::from_secs(30));
    let status = supervisor.wait().unwrap();
    let _ = fs::remove_dir_all(&home);
    assert!(
        status.success(),
        "{}",
        fs::read_to_string(dir.join("stderr")).unwrap_or_default()
    );
    let seen = seen.unwrap();
    assert_eq!(build_command(&first.prompt), build_command(&seen.prompt));
    let ran = seen.ran.unwrap();
    assert!(
        ran.contains(&format!("{first_key} is not a running job")),
        "{ran}"
    );
    assert!(!ran.contains("UNEXPECTED_SUCCESS"), "{ran}");
    assert!(ran.contains("built-in-a-slot"), "{ran}");
    assert!(
        seen.held.len() == 1 && seen.held.values().all(|key| key.starts_with(&second.key)),
        "{:?}\n{ran}",
        seen.held
    );
    assert!(ran.lines().any(|line| line == "recorded"), "{ran}");
}

#[test]
fn a_job_on_a_harness_that_carries_the_environment_gets_no_token_file_or_lines() {
    let (_world, seen, dir, _job) = fiber_review("fiber-carries", true, Turn::Ends);
    let key = dir.file_name().unwrap().to_str().unwrap();
    assert!(seen.prompt.starts_with("# Review t-1\n\nReview it.\n"));
    assert!(
        !seen.prompt.contains("## Ending this job"),
        "{}",
        seen.prompt
    );
    assert!(!seen.prompt.contains(key), "{}", seen.prompt);
    assert_eq!(seen.ran, None);
    assert_eq!(seen.mode, None);
    assert!(!seen.log.contains(LANE), "{}", seen.log);
    assert!(
        !dir.join(crate::ports::job_runner::builtin::TOKEN_FILE)
            .exists()
    );
}
