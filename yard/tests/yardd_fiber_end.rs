//! A Fiber job whose supervisor the real `yardd` runs, as yardd starts the
//! supervisors of its in-process jobs (`yardd supervise`), on a harness that
//! gives its session none of the job's environment (t-483). The prompt
//! names the `yard` CLI beside `yardd`, which has the `job end` command
//! yardd lacks. Killed while its session runs, the supervisor leaves the
//! token file, and the runner's recovery removes it before it records the
//! job `lost`. A fake hub stands in for Fiber's.
//!
//! And the whole round trip (t-494): a running `yardd` with its API
//! listening, a Fiber job of a claimed ticket under `yardd supervise`, and a
//! hub that runs the command the prompt gives with no environment, as a
//! session in Fiber's hub would. The handoff is recorded in yardd's store.

use crate::hermetic;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yard::ports::clock::SystemClock;
use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner};
use yard::ports::job_runner::{JobHandle, JobKind, JobRunner, JobState};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::Tier;

const LANE: &str = "yard_lane_testtokenforyarddfiber";
const KEY: &str = "t-1-review-1-1";
const SESSION: &str = "s_yardd_fiber";

/// A fake hub at `<home>/run/hub` that acks `start`, `subscribe`, `model`
/// and `prompt`, sends the prompt and the token file's mode back, starts the
/// turn and holds it until recovery closes the session on a new connection.
fn hub(home: &Path, token_file: PathBuf) -> mpsc::Receiver<(String, Option<u32>)> {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let (tx, rx) = mpsc::channel();
    let home = home.to_path_buf();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        std::thread::spawn(move || {
            let Ok((conn, _)) = listener.accept() else {
                return;
            };
            let mut out = conn.try_clone().unwrap();
            let hello =
                json!({"kind":"hub_hello","schema_version":1,"payload":{"fiber_version":"0.0.0"}});
            let _ = writeln!(out, "{hello}");
            for line in BufReader::new(conn).lines() {
                let Ok(line) = line else { return };
                let cmd: Value = serde_json::from_str(&line).unwrap();
                let accepted = json!({"kind":"command_accepted","payload":{"command_id":cmd["id"],"result":{}}});
                let _ = writeln!(out, "{accepted}");
                if cmd["command"] == "close" {
                    fs::write(home.join("closed"), "").unwrap();
                    let exited = json!({"kind":"fiber_exited","session_id":SESSION,"payload":{"exit_code":0}});
                    let _ = writeln!(out, "{exited}");
                    break;
                }
            }
        });
        let mut out = conn.try_clone().unwrap();
        let mut seq = 0u64;
        let mut send = |out: &mut UnixStream, mut line: Value| {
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
                "prompt" => {
                    send(&mut out, accept(Value::Null));
                    let prompt = cmd["args"]["content"][0]["text"].as_str().unwrap();
                    let mode = fs::metadata(&token_file)
                        .ok()
                        .map(|meta| meta.permissions().mode() & 0o777);
                    tx.send((prompt.to_string(), mode)).unwrap();
                    send(
                        &mut out,
                        json!({"kind":"turn_started","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"input":[{"command_id":id,"content":[],
                            "source":"driver","type":"message"}]}}),
                    );
                }
                _ => send(&mut out, accept(json!({}))),
            }
        }
    });
    rx
}

/// A live runner over the job dirs under `root/state`, wired as yardd
/// wires it: its supervisors are `yardd supervise`.
fn runner(root: &Path) -> LiveJobRunner {
    hermetic::no_rustc_wrapper(root);
    LiveJobRunner::new(LiveConfig {
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        sender_uid: None,
        test_threads: 1,
        yard: env!("CARGO_BIN_EXE_yardd").into(),
        // The test's own PATH, as a config's [jobs] path names its toolchain's.
        path: hermetic::path_with(&["git", "sh"]),
        state: root.join("state"),
        briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into(),
        models: Default::default(),
        check: "true".to_string(),
        check_split: None,
        check_tests: None,
        format: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        job_timeout: None,
        session_keep_days: 60,
        harness: Harnesses {
            table: Default::default(),
            idle_secs: 3600,
            tool_idle_secs: 3600,
            refuse: Vec::new(),
            session_log: Default::default(),
        },
        cache_max_gb: None,
        measure_build: false,
    })
}

#[test]
fn a_fiber_job_under_yardd_names_the_yard_cli_and_its_killed_supervisors_token_goes() {
    let root = hermetic::temp_path("yard-yardd-fiber");
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("state").join(KEY);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let mut order = json!({
        "kind": "review", "ticket": "t-1", "worktree": root, "findings": [],
        "model": "fiber/m", "start_within_secs": null,
        "ending": include_str!("../briefs/ending.md"),
        "harness": {"name": "fiber", "program": "fiber", "model": "fiber/m",
            "idle_secs": 3600, "tool_idle_secs": 3600, "carries_env": false},
    });
    let token = dir.join("token");
    // A short home: a socket path has a 103-byte limit.
    let home = hermetic::temp_path("yyf");
    let _ = fs::remove_dir_all(&home);
    order["env"] = json!([["FIBER_HOME", home]]);
    fs::write(dir.join("order.json"), order.to_string()).unwrap();
    let seen = hub(&home, token.clone());

    let mut supervisor = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", KEY)
        .env("YARD_URL", "http://127.0.0.1:9")
        .spawn()
        .unwrap();
    let (prompt, mode) = seen
        .recv_timeout(Duration::from_secs(30))
        .unwrap_or_else(|_| panic!("{:?}", fs::read_to_string(dir.join("stderr"))));

    // The program the prompt names is the `yard` beside `yardd`, and it has
    // the `job end` command.
    let yardd = PathBuf::from(env!("CARGO_BIN_EXE_yardd"));
    let yard = yardd.with_file_name("yard");
    let command = format!("'{}' job end <outcome> --job '{KEY}'", yard.display());
    assert!(prompt.contains(&command), "{prompt}");
    assert!(
        !prompt.contains(&format!("'{}'", yardd.display())),
        "{prompt}"
    );
    let help = hermetic::command(&yard)
        .args(["job", "end", "--help"])
        .output();
    assert!(help.unwrap().status.success());
    assert!(!prompt.contains(LANE));
    assert_eq!(mode, Some(0o600));

    // Killed while the session runs, it leaves the token; recovery removes
    // it and records the job lost.
    supervisor.kill().unwrap();
    supervisor.wait().unwrap();
    assert!(token.exists());
    let state = runner(&root).wait(&JobHandle(KEY.to_string()));
    let exit = fs::read_to_string(dir.join("exit"));
    let left = token.exists();
    let closed = home.join("closed").exists();
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(state.unwrap(), JobState::Failed);
    assert_eq!(exit.unwrap(), "lost");
    assert!(closed, "recovery must close the fake session");
    assert!(!left);
}

/// The daemon, killed when the test ends.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A fake hub at `<home>/run/hub` that serves one turn: it acks each
/// command, runs the ending command the prompt gives (outcome `approved`,
/// no findings) in a shell with no environment but `PATH`, sends back what
/// it printed, completes the turn and exits at `close`.
fn ending_hub(home: &Path) -> mpsc::Receiver<(String, Option<String>)> {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut out = conn.try_clone().unwrap();
        let mut seq = 0u64;
        let mut env = Vec::new();
        let mut send = |out: &mut UnixStream, mut line: Value| {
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
                    env = serde_json::from_value(cmd["args"]["env"].clone()).unwrap();
                    send(&mut out, accept(json!({"session_id": SESSION})));
                }
                "prompt" => {
                    send(&mut out, accept(Value::Null));
                    let prompt = cmd["args"]["content"][0]["text"].as_str().unwrap();
                    let ran = ending_command(prompt).map(|command| run_shell(&command, &env));
                    tx.send((prompt.to_string(), ran)).unwrap();
                    for line in [
                        json!({"kind":"turn_started","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"input":[{"command_id":id,"content":[],
                            "source":"driver","type":"message"}]}}),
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
                _ => send(&mut out, accept(json!({}))),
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

/// Run `script` in a shell with no environment but `PATH`; what it printed
/// comes back.
fn run_shell(script: &str, env: &[String]) -> String {
    let out = hermetic::command("/bin/sh")
        .arg("-c")
        .arg(script)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(env.iter().filter_map(|pair| pair.split_once('=')))
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn a_fiber_job_under_a_running_yardd_records_its_handoff_through_the_api() {
    let root = hermetic::temp_path("yyfa");
    let _ = fs::remove_dir_all(&root);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        fs::create_dir_all(root.join(sub)).unwrap();
    }
    hermetic::no_rustc_wrapper(&root);
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let listen = format!("127.0.0.1:{port}");
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    // A single-host config, as in yardd_start.rs, with the API listening.
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let text = format!("{text}\n[console]\nlisten = \"{listen}\"\n");
    fs::write(root.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &root).unwrap();
    let url = config.job_api_url().unwrap();

    let child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(root.join("yard.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _daemon = Daemon(child);
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::net::TcpStream::connect(&listen).is_err() {
        assert!(Instant::now() < deadline, "yardd's API never listened");
        std::thread::sleep(Duration::from_millis(100));
    }

    // A review job of a ticket a lane holds, with the lane's token issued
    // for it, as yardd records one it starts.
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Review the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let holder = "run@lane-host";
    store
        .claim(ticket, holder, Duration::from_secs(3600))
        .unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap();
    store
        .issue_job_token(ticket, holder, &yard::service::actor::hash(LANE), &job.key)
        .unwrap();

    let dir = root.join("state").join(&job.key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review it\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": "review", "ticket": ticket, "worktree": root, "findings": [],
        "model": "fiber/m", "start_within_secs": null,
        "ending": include_str!("../briefs/ending.md"),
        "harness": {"name": "fiber", "program": "fiber", "model": "fiber/m",
            "idle_secs": 60, "tool_idle_secs": 60, "carries_env": false},
    });
    fs::write(dir.join("order.json"), order.to_string()).unwrap();
    let home = root.join("h");
    let seen = ending_hub(&home);

    let status = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", &job.key)
        .env("YARD_URL", &url)
        .status()
        .unwrap();
    let stderr = fs::read_to_string(dir.join("stderr")).unwrap_or_default();
    let (prompt, ran) = seen
        .recv_timeout(Duration::from_secs(30))
        .unwrap_or_else(|_| panic!("the hub saw no prompt: {stderr}"));
    assert!(status.success(), "{stderr}");
    let ran = ran.unwrap_or_else(|| panic!("the prompt gives no ending command:\n{prompt}"));
    assert_eq!(ran.trim(), "recorded", "{prompt}");
    for absent in [url.as_str(), "env -u", "YARD_TOKEN", "/token"] {
        assert!(!prompt.contains(absent), "{absent}: {prompt}");
    }
    let handoff = store.handoff(job.id).unwrap().expect("no handoff recorded");
    assert_eq!(handoff.outcome, "approved");
    assert!(!dir.join("token").exists());
    let _ = fs::remove_dir_all(&root);
}
