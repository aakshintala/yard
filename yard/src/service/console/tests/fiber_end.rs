//! A review job on the fiber harness, whose hub runs the session with none
//! of the job's environment (`carries_env = false`), ends with `yard job
//! end` from what its prompt says (t-483). A fake hub stands in for
//! Fiber's: it runs the command the prompt gives in a shell with an empty
//! environment, as a session in the hub would, and keeps a session log of
//! what the session was given and did, as Fiber does.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::ports::job_runner::JobKind;
use crate::service::actor;

const LANE: &str = "yard_lane_testtokenforthefiberhub";
const SESSION: &str = "s_fiber_end";

/// What the fake hub saw of the session it ran.
struct Seen {
    prompt: String,
    /// The token file's mode while the session ran, if it existed.
    mode: Option<u32>,
    /// What the shell printed for the command the prompt gave, if any.
    ran: Option<String>,
    /// The hub's own session log: the prompt, and the command the session
    /// ran with its output.
    log: String,
}

/// How the supervisor is started, and what happens to the token file while
/// the session runs.
#[derive(Clone, Copy, PartialEq)]
enum Launch {
    /// As `yard supervise`.
    Yard,
    /// As `yardd supervise`, as yardd starts the supervisors of in-process
    /// jobs, with the `yard` CLI beside it.
    Yardd,
    /// As `yard supervise`, with the token file made unremovable while the
    /// session runs.
    TokenHeld,
}

/// A fake hub at `<home>/run/hub` that serves one turn: it acks `start`,
/// `subscribe` and `prompt`, runs the prompt's ending command with the
/// outcome `approved` and an empty list of findings, writes the session log
/// at `<home>/sessions/<id>.jsonl`, then reports the command as a tool call,
/// completes the turn and exits at `close`. With `hold`, it replaces the
/// token file by a directory that holds a file, so it cannot be removed.
fn hub(home: &Path, token_file: PathBuf, hold: bool) -> mpsc::Receiver<Seen> {
    fs::create_dir_all(home.join("run")).unwrap();
    let session_log = home.join("sessions").join(format!("{SESSION}.jsonl"));
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut out = conn.try_clone().unwrap();
        let mut seq = 0u64;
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
                "start" => send(&mut out, accept(json!({"session_id": SESSION}))),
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
                    let ending = ending_command(&prompt);
                    let ran = ending.as_deref().map(run_shell);
                    if hold {
                        fs::remove_file(&token_file).unwrap();
                        fs::create_dir_all(token_file.join("held")).unwrap();
                    }
                    let command = ending.clone().unwrap_or_default();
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
                        mode,
                        ran,
                        log,
                    })
                    .unwrap();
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
                "close" => {
                    send(&mut out, accept(Value::Null));
                    send(
                        &mut out,
                        json!({"kind":"fiber_exited","session_id":SESSION,"schema_version":1,
                            "payload":{"exit_code":0,"text":"DONE"}}),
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

/// Run `script` as a session in the hub would: a shell with no environment
/// but `PATH`. What it printed comes back.
fn run_shell(script: &str) -> String {
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A dir holding copies of the `yard` binary as `yardd` and as `yard`, as
/// they are installed side by side. The supervisor started as this `yardd`
/// sees it as its own program.
fn yardd_beside_yard(world: &World) -> PathBuf {
    let bin = world.dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let yard = crate::worker::tests::yard_binary();
    for name in ["yardd", "yard"] {
        if fs::hard_link(&yard, bin.join(name)).is_err() {
            fs::copy(&yard, bin.join(name)).unwrap();
        }
    }
    bin.join("yardd")
}

/// A review job of a claimed ticket, with the lane's token issued for it,
/// and its job dir with an order on the fiber harness that carries the
/// environment as `carries_env` says. The supervisor runs it through a fake
/// hub; what the hub saw, the job dir and the job's id come back.
fn fiber_review(
    name: &str,
    carries_env: bool,
    launch: Launch,
) -> (World, Seen, PathBuf, crate::types::JobId) {
    let world = world_from(
        name,
        Duration::from_secs(5),
        None,
        Some(false),
        &crate::config::testing::text("yard.db"),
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
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": "review", "ticket": ticket, "worktree": world.dir.to_path_buf(), "findings": [],
        "model": "fiber/m", "start_within_secs": null,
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
        launch == Launch::TokenHeld,
    );
    let program = match launch {
        Launch::Yardd => yardd_beside_yard(&world),
        Launch::Yard | Launch::TokenHeld => crate::worker::tests::yard_binary(),
    };
    // The supervisor's environment, as the runner sets it for a lane job.
    let mut supervisor = Command::new(program);
    supervisor
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", &job.key);
    crate::ports::job_runner::live::reach_at(&mut supervisor, &address);
    let status = supervisor.status().unwrap();
    let _ = fs::remove_dir_all(&home);
    assert!(
        status.success(),
        "{}",
        fs::read_to_string(dir.join("stderr")).unwrap_or_default()
    );
    let seen = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    (world, seen, dir, job.id)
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
    let (world, seen, dir, job) = fiber_review("fiber-end", false, Launch::Yard);
    let ran = seen.ran.unwrap_or_else(|| {
        panic!(
            "the prompt gives no command to end the job:\n{}",
            seen.prompt
        )
    });
    assert_eq!(ran.trim(), "recorded", "{}", seen.prompt);
    let handoff = world.store.handoff(job).unwrap().expect("no handoff");
    assert_eq!(handoff.outcome, "approved");
    // The prompt names the program, the key, yardd and the token file.
    let yard = crate::worker::tests::yard_binary();
    let key = dir.file_name().unwrap().to_str().unwrap();
    let token_file = dir.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    for part in [
        yard.display().to_string(),
        key.to_string(),
        world.config.job_api_url().unwrap(),
        token_file.display().to_string(),
    ] {
        assert!(seen.prompt.contains(&part), "{part}: {}", seen.prompt);
    }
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

/// In-process jobs' supervisors are started by yardd as `yardd supervise`,
/// and yardd has no `job` command: the prompt names the `yard` beside it.
#[test]
fn a_job_whose_supervisor_yardd_started_is_told_the_yard_cli() {
    let (world, seen, _dir, job) = fiber_review("fiber-end-yardd", false, Launch::Yardd);
    let bin = world.dir.join("bin");
    let yard = format!("'{}' job end", bin.join("yard").display());
    assert!(seen.prompt.contains(&yard), "{}", seen.prompt);
    let yardd = bin.join("yardd").display().to_string();
    assert!(!seen.prompt.contains(&yardd), "{}", seen.prompt);
    assert_eq!(seen.ran.as_deref().map(str::trim), Some("recorded"));
    let handoff = world.store.handoff(job).unwrap().expect("no handoff");
    assert_eq!(handoff.outcome, "approved");
}

/// A token file the run cannot remove is not let go quietly: the job's
/// stderr names it, and the run ends `cleanup`, not as a success.
#[test]
fn a_token_file_left_behind_ends_the_run_as_cleanup() {
    let (_world, _seen, dir, _job) = fiber_review("fiber-end-held", false, Launch::TokenHeld);
    let token = dir.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "cleanup");
    let stderr = fs::read_to_string(dir.join("stderr")).unwrap();
    let note = format!("yard: could not remove {}", token.display());
    assert!(stderr.contains(&note), "{stderr}");
    let _ = fs::remove_dir_all(&token);
}

#[test]
fn a_job_on_a_harness_that_carries_the_environment_gets_no_token_file_or_lines() {
    let (_world, seen, dir, _job) = fiber_review("fiber-carries", true, Launch::Yard);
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
