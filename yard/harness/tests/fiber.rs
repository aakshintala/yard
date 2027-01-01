//! Contract tests for Fiber, whose sessions run in a daemon (its hub): a
//! fake hub on a Unix socket answers the client's commands and plays
//! recorded streams, so no model is started.
//!
//! `fiber-clean-end`, `fiber-resumed` and `fiber-harness-error` are cut from
//! recordings `delegate` keeps (`tests/fixtures/recorded/fiber`, Fiber
//! 0.0.0): the lines the parser reads, without `seq`, `ts` and provider
//! items, the prompt's command id replaced by `$C`. `fiber-limit` and
//! `fiber-compaction` are not recordings: no limit or compaction was
//! available to record. Each is `fiber-clean-end` edited: the exit's error
//! a usage limit gives, and a compaction in the shape of Fiber's
//! docs/events.md.
//!
//! `fiber-role-reviewer` is from a scratch activation on Fiber
//! 1.2.0-nightly.20261229. Paths and action ids are replaced, and unrelated
//! fields are removed: its reviewer allowed the harmless scratch deletion.
//!
//! The fake hub assigns each line it sends a `seq`. After the prompt's ack
//! it sends the stream's lines up to its `fiber_exited`, which it holds
//! until the client's `close`; a stream with no `turn_completed` exits at
//! once. A `close` with `now` ends the turn `cancelled` and exits 0, as
//! Fiber's docs/invocation.md says.

use crate::hermetic;

use harness::{Clock, Driver, Ended, Event, Handle, Spec, Usage};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SESSION: &str = "s_36e63d22c39750e1";

/// What one connection's turn does after the prompt is acked.
#[derive(Clone)]
enum Turn {
    /// Play the stream; its `fiber_exited` waits for a `close`.
    Play(Vec<String>),
    /// Play the stream's lines through its first tool call, then hold until
    /// a `close` with `now`.
    Hold(Vec<String>),
    /// Send every supplied line, then remain silent.
    HoldAll(Vec<String>),
    /// Play the stream's first lines, then close the connection and the
    /// socket: the hub is gone.
    Cut(Vec<String>),
    /// As `Hold`, until a `steer`: the hub applies it and plays the rest.
    Steer(Vec<String>),
}

struct Hub {
    home: PathBuf,
    /// Every command the client sent, in order, over all connections.
    commands: Arc<Mutex<Vec<Value>>>,
}

fn stream(name: &str) -> Vec<String> {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/streams/{name}.jsonl")),
    )
    .unwrap()
    .lines()
    .map(String::from)
    .collect()
}

/// A short scratch `FIBER_HOME`: a socket path has a 103-byte limit.
fn home() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = PathBuf::from("/tmp")
        .join(format!(
            "yh-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ))
        .join(".fiber");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("run")).unwrap();
    dir
}

/// Give a role's `home` the extension and login that [`spec`]'s model needs.
fn role_home(home: &std::path::Path) {
    let extension = home.join("extensions/opencode");
    let login = home.join("credentials/opencode-go");
    std::fs::create_dir_all(&extension).unwrap();
    std::fs::create_dir_all(&login).unwrap();
    let about = json!({
        "name": "github.com/aakshintala/fiber/providers/opencode",
        "providers": {"opencode-go": []},
    });
    std::fs::write(extension.join("extension.json"), about.to_string()).unwrap();
    std::fs::write(login.join("label"), "").unwrap();
}

/// A fake hub that serves one connection per turn, in order.
fn hub(turns: Vec<Turn>) -> Hub {
    let home = home();
    let socket = home.join("run/hub");
    let listener = UnixListener::bind(&socket).unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&commands);
    std::thread::spawn(move || {
        for turn in turns {
            let Ok((conn, _)) = listener.accept() else {
                return;
            };
            let cut = matches!(turn, Turn::Cut(_));
            serve(conn, turn, &log);
            if cut {
                let _ = std::fs::remove_file(&socket);
                return;
            }
        }
    });
    Hub { home, commands }
}

fn serve(conn: UnixStream, turn: Turn, log: &Mutex<Vec<Value>>) {
    let mut out = conn.try_clone().unwrap();
    let mut seq = 0u64;
    // Each line but an answer gets the next `seq`.
    let mut send = |out: &mut UnixStream, mut line: Value, from: Option<u64>| {
        if let Some(from) = from {
            seq = from;
        }
        if line["kind"] != "command_accepted" {
            seq += 1;
            line["seq"] = json!(seq);
        }
        let _ = writeln!(out, "{line}");
    };
    let hello = json!({"kind":"hub_hello","schema_version":1,"payload":{"fiber_version":"0.0.0"}});
    let _ = writeln!(out, "{hello}");
    let lines = match &turn {
        Turn::Play(l) | Turn::Hold(l) | Turn::HoldAll(l) | Turn::Cut(l) | Turn::Steer(l) => {
            l.clone()
        }
    };
    let mut started = false;
    let mut exit: Option<Value> = None;
    // Where a held stream goes on from, and the prompt's id.
    let mut held: Option<(usize, String)> = None;
    for line in BufReader::new(conn).lines() {
        let Ok(line) = line else { return };
        let cmd: Value = serde_json::from_str(&line).unwrap();
        log.lock().unwrap().push(cmd.clone());
        let id = cmd["id"].as_str().unwrap().to_string();
        let accept = |result: Value| json!({"kind":"command_accepted","payload":{"command_id":id,"result":result}});
        match cmd["command"].as_str().unwrap() {
            "start" => {
                started = true;
                send(&mut out, accept(json!({"session_id": SESSION})), None);
            }
            "subscribe" if cmd["args"]["level"] == "summary" => {
                send(&mut out, accept(json!({})), None)
            }
            "subscribe" if !started => {
                // A resume: the session's history up to `last_seq` comes
                // first, and it was started supervised.
                send(&mut out, accept(json!({"last_seq": 24})), Some(24));
                let first = json!({"kind":"session_started","session_id":SESSION,
                    "schema_version":1,"seq":0,"payload":{"supervised":true}});
                let _ = writeln!(out, "{first}");
            }
            "subscribe" => send(&mut out, accept(json!({})), None),
            "prompt" | "steer" => {
                let (from, prompt) = match cmd["command"] == "steer" {
                    true => match held.take() {
                        Some(held) => held,
                        None => continue,
                    },
                    false => (0, id.clone()),
                };
                send(&mut out, accept(Value::Null), None);
                if from > 0 {
                    send(
                        &mut out,
                        json!({"kind":"steering_applied","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_a5f8596b8519294b","payload":{"command_id":id}}),
                        None,
                    );
                }
                let ends = lines.iter().any(|l| l.contains("\"turn_completed\""));
                for (n, raw) in lines.iter().enumerate().skip(from) {
                    let value: Value = serde_json::from_str(&raw.replace("$C", &prompt)).unwrap();
                    if value["kind"] == "fiber_exited" && ends {
                        exit = Some(value);
                        continue;
                    }
                    send(&mut out, value.clone(), None);
                    let holds = matches!(turn, Turn::Hold(_) | Turn::Steer(_)) && from == 0;
                    let hold = holds && value["kind"] == "tool_call_requested";
                    if hold && matches!(turn, Turn::Steer(_)) {
                        held = Some((n + 1, prompt.clone()));
                    }
                    if hold || (matches!(turn, Turn::Cut(_)) && n == 2) {
                        break;
                    }
                }
                if matches!(turn, Turn::Cut(_)) {
                    return;
                }
            }
            "model" => send(&mut out, accept(json!({})), None),
            "close" if cmd["args"]["now"] == true => {
                send(&mut out, accept(Value::Null), None);
                send(
                    &mut out,
                    json!({"kind":"turn_completed","session_id":SESSION,"schema_version":1,
                        "payload":{"outcome":"cancelled"}}),
                    None,
                );
                send(
                    &mut out,
                    json!({"kind":"fiber_exited","session_id":SESSION,"schema_version":1,
                        "payload":{"exit_code":0}}),
                    None,
                );
            }
            "close" => {
                send(&mut out, accept(Value::Null), None);
                if let Some(exit) = exit.take() {
                    send(&mut out, exit, None);
                }
            }
            _ => {}
        }
    }
}

fn spec(hub: &Hub) -> Spec {
    Spec {
        driver: Driver::Fiber,
        // Not run: the hub is reached by socket.
        program: "/no/such/fiber".into(),
        cwd: PathBuf::from("/work/tree"),
        model: "fiber/opencode-go/muse-spark-1.3-contributor".into(),
        effort: None,
        prompt: "do it".into(),
        env: vec![
            ("FIBER_HOME".into(), hub.home.display().to_string()),
            ("PROBE".into(), "job-1".into()),
        ],
        resume: None,
        idle: Duration::from_secs(30),
        tool_idle: Duration::from_secs(30),
        deadline: None,
        grace: Duration::from_secs(2),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    }
}

fn commands(hub: &Hub) -> Vec<Value> {
    hub.commands.lock().unwrap().clone()
}

fn named<'a>(cmds: &'a [Value], name: &str) -> Vec<&'a Value> {
    cmds.iter().filter(|c| c["command"] == name).collect()
}

#[test]
fn pinned_tools_reach_fiber_session() {
    let hub = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut s = spec(&hub);
    s.env.extend([
        ("YARD_TOOLS".into(), "/state/job/tools".into()),
        ("PATH".into(), "/state/job/tools/bin:/usr/bin:/bin".into()),
        ("PYTHONDONTWRITEBYTECODE".into(), "1".into()),
    ]);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    let cmds = commands(&hub);
    let start = named(&cmds, "start")[0];
    let env = start["args"]["env"].as_array().cloned().unwrap_or_default();
    assert!(
        env.contains(&json!("YARD_TOOLS=/state/job/tools"))
            && env.contains(&json!("PATH=/state/job/tools/bin:/usr/bin:/bin"))
            && env.contains(&json!("PYTHONDONTWRITEBYTECODE=1")),
        "pinned tools missing from Fiber start.env: {}",
        start["args"]
    );
}

#[test]
fn the_recorded_role_call_was_allowed_not_refused() {
    let mut lines = stream("fiber-clean-end");
    let end = lines
        .iter()
        .position(|line| line.contains("\"turn_completed\""))
        .unwrap();
    lines.splice(end..end, stream("fiber-role-reviewer"));
    let hub = hub(vec![Turn::Play(lines)]);
    let mut events = Vec::new();
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |e| {
        events.push(e.clone())
    });
    assert_eq!(done.status, "DONE");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Permission {
        action: Some(action), decision, decided_by, ..
    } if action == "a_scratch" && decision == "allow" && decided_by == "reviewer"))
    );
    assert!(events.iter().any(|event| matches!(event, Event::Tool {
        action: Some(action), failed: false, ..
    } if action == "a_scratch")));
}

#[test]
fn role_start_keeps_identity_out_of_the_hub_request() {
    let hub = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    role_home(&hub.home);
    let mut s = spec(&hub);
    s.startup = Some(harness::Startup::default());
    s.env.extend([
        (
            "HOME".into(),
            hub.home.parent().unwrap().display().to_string(),
        ),
        ("BASH_ENV".into(), "/state/.sessions/check/role-env".into()),
        ("YARD_TOKEN".into(), "secret-token".into()),
        ("YARD_ACTIVATION".into(), "secret-activation".into()),
    ]);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    let cmds = commands(&hub);
    let start = &named(&cmds, "start")[0]["args"];
    assert_eq!(
        start["env"],
        json!(["YARD_TOKEN=", "BASH_ENV=/state/.sessions/check/role-env"])
    );
    assert_eq!(
        start["overrides"],
        json!([
            "reviewer.enabled=true",
            "sandbox.enabled=true",
            "sandbox.allow_write=[]",
            "sandbox.deny_read=[\"/etc/shadow\"]",
            "extensions.\"github.com/aakshintala/fiber/extensions/codemode\".enabled=false",
            "extensions.\"github.com/aakshintala/fiber/providers/codex\".enabled=false",
            "extensions.\"github.com/aakshintala/fiber/providers/opencode\".enabled=false",
            "skills.disabled=[\"code-review\"]"
        ])
    );
    assert!(!cmds.iter().any(|c| c.to_string().contains("secret-")));
}

#[test]
fn a_role_with_home_instructions_does_not_reach_the_hub() {
    let hub = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    std::fs::write(hub.home.join("AGENTS.md"), "stray instructions").unwrap();
    role_home(&hub.home);
    let mut s = spec(&hub);
    s.startup = Some(harness::Startup::default());
    s.env.push((
        "HOME".into(),
        hub.home.parent().unwrap().display().to_string(),
    ));
    for resume in [None, Some("existing-session".to_string())] {
        s.resume = resume;
        let done = harness::run(&s, &Handle::default(), &mut |_| {});
        assert_eq!(done.status, "ERROR");
        assert!(done.last.error.unwrap().contains("AGENTS.md"));
    }
    assert!(commands(&hub).is_empty());

    // With no hub in the role's own home, `FIBER_HOME`'s is not tried.
    let own = home();
    role_home(&own);
    let of = |home: &std::path::Path| home.parent().unwrap().display().to_string();
    s.env.push(("HOME".into(), of(&own)));
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert!(done.last.error.unwrap().contains("no Fiber hub runs"));
    assert!(commands(&hub).is_empty());
}

#[test]
fn a_clean_end() {
    let hub = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut events = Vec::new();
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |e| {
        events.push(e.clone())
    });
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    assert_eq!(done.last.text, "DONE");
    assert_eq!(done.last.error, None);
    assert_eq!(done.last.session_id.as_deref(), Some(SESSION));
    assert_eq!(
        done.usage,
        Usage {
            input: 5712,
            output: 106,
            cache_read: 5489,
            cache_write: 0
        }
    );
    // The hub's own amount, which it marks as its estimate.
    assert_eq!(done.cost_usd, Some(0.000603378));
    assert!(done.cost_estimated);
    assert!(matches!(events[0], Event::Told(_)));
    assert_eq!(events[1], Event::Session(SESSION.into()));
    // The usage came as the hub reported it, and sums to the run's.
    let mut given = Usage::default();
    let mut gave = 0;
    for event in &events {
        if let Event::Usage(more) = event {
            given.add(more);
            gave += 1;
        }
    }
    assert_eq!(given, done.usage);
    assert!(gave >= 1);
    // The model's text and the tool call with its result, as they happened.
    let said_and_run: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::Said(_) | Event::Tool { .. }))
        .collect();
    assert_eq!(
        said_and_run,
        [
            &Event::Said("I'll run echo hi now.".into()),
            &Event::Tool {
                name: "shell".into(),
                input: r#"{"command":"echo hi"}"#.into(),
                result: "hi\nExit code 0.\n".into(),
                failed: false,
                action: Some("a_a00fc0d4adc79343".into()),
            },
            &Event::Said("DONE".into()),
        ]
    );

    let cmds = commands(&hub);
    let start = named(&cmds, "start")[0];
    // The session runs in the hub: the job's environment is not sent.
    assert_eq!(
        start["args"],
        json!({"workspace":"/work/tree","model":"opencode-go/muse-spark-1.3-contributor","supervised":true})
    );
    assert!(!cmds.iter().any(|c| c.to_string().contains("job-1")));
    let prompt = named(&cmds, "prompt")[0]["args"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(prompt.starts_with("do it"), "{prompt}");
    assert!(prompt.contains("STATUS: NEEDS_CONTEXT."), "{prompt}");
    assert_eq!(named(&cmds, "close").len(), 1);
}

/// A resume subscribes to the session it names and starts none; the result
/// is this run's own.
#[test]
fn a_resumed_run_continues_its_session() {
    let hub = hub(vec![Turn::Play(stream("fiber-resumed"))]);
    let mut s = spec(&hub);
    s.resume = Some(SESSION.into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.text, "AGAIN");
    assert_eq!(done.last.session_id.as_deref(), Some(SESSION));
    assert_eq!(done.usage.input, 73);
    assert_eq!(done.usage.cache_read, 5617);
    let cmds = commands(&hub);
    assert!(named(&cmds, "start").is_empty());
    assert_eq!(named(&cmds, "subscribe")[0]["session_id"], SESSION);
    assert_eq!(named(&cmds, "prompt")[0]["session_id"], SESSION);
}

#[test]
fn a_harness_error() {
    let hub = hub(vec![Turn::Play(stream("fiber-harness-error"))]);
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    assert_eq!(done.last.text, "");
    let error = done.last.error.unwrap();
    assert!(
        error.contains("The provider `nope` is not installed"),
        "{error}"
    );
    assert!(!done.last.limit);
    assert_eq!(done.retries, 0);
}

#[test]
fn a_limit_message() {
    let hub = hub(vec![Turn::Play(stream("fiber-limit"))]);
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    assert_eq!(done.last.text, "");
    assert!(done.last.limit);
    assert_eq!(done.last.api_error_status, Some(429));
    assert!(
        done.last
            .error
            .as_deref()
            .unwrap()
            .contains("hit your limit"),
        "{:?}",
        done.last.error
    );
    assert_eq!(done.retries, 0);
}

#[test]
fn a_compaction() {
    let hub = hub(vec![Turn::Play(stream("fiber-compaction"))]);
    let mut events = Vec::new();
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |e| {
        events.push(e.clone())
    });
    assert_eq!(done.status, "DONE");
    assert!(events.contains(&Event::Compacted {
        before: 30733,
        after: 0
    }));
}

/// The hub goes away mid-turn and does not come back: the run is an error
/// with the session kept for a resume.
#[test]
fn a_stream_cut_short() {
    let hub = hub(vec![Turn::Cut(stream("fiber-clean-end"))]);
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    assert_eq!(done.last.text, "");
    assert_eq!(done.last.session_id.as_deref(), Some(SESSION));
    let error = done.last.error.unwrap();
    assert!(error.contains("connection was lost"), "{error}");
}

/// A stop sends `close` with `now`; the hub ends the turn and the run ends
/// stopped.
#[test]
fn a_stop_closes_the_session_now() {
    let hub = hub(vec![Turn::Hold(stream("fiber-clean-end"))]);
    let handle = Handle::default();
    let done = harness::run(&spec(&hub), &handle, &mut |event| {
        if matches!(event, Event::Session(_)) {
            handle.stop();
        }
    });
    assert_eq!(done.last.ended, Ended::Stopped);
    assert_eq!(done.status, "ERROR");
    assert_eq!(handle.send("late"), harness::Sent::Ended);
    let cmds = commands(&hub);
    let close = named(&cmds, "close");
    assert_eq!(close.len(), 1);
    assert_eq!(close[0]["args"]["now"], true);
}

/// harness.md section 2: a message to a running Fiber turn goes as the
/// hub's steer request, and is `sent` once the hub applies it; the turn
/// then ends in the same session, with no further one.
#[test]
fn a_message_is_steered_into_the_running_turn() {
    let hub = hub(vec![Turn::Steer(stream("fiber-clean-end"))]);
    let handle = Handle::default();
    let mut sender = None;
    let mut told = Vec::new();
    let done = harness::run(&spec(&hub), &handle, &mut |event| {
        if let Event::Told(text) = event {
            told.push(text.clone());
        }
        // Session is reported before the prompt; steer only once the turn
        // has actually started and produced its first text.
        if matches!(event, Event::Said(_)) && sender.is_none() {
            let handle = handle.clone();
            sender = Some(std::thread::spawn(move || handle.send("[yard] note n-1")));
        }
    });
    assert_eq!(sender.unwrap().join().unwrap(), harness::Sent::Sent);
    assert_eq!(done.status, "DONE");
    // The prompt, and the steer the hub applied.
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[1], "[yard] note n-1");
    let cmds = commands(&hub);
    let steer = named(&cmds, "steer");
    assert_eq!(steer.len(), 1);
    assert_eq!(steer[0]["session_id"], SESSION);
    assert_eq!(steer[0]["args"]["content"][0]["text"], "[yard] note n-1");
    assert_eq!(named(&cmds, "prompt").len(), 1);
    assert_eq!(handle.send("late"), harness::Sent::Ended);
}

/// Time the test moves.
struct Fake {
    base: Instant,
    ms: AtomicU64,
}

impl Clock for Fake {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.ms.load(Ordering::SeqCst))
    }
}

/// While a tool runs the tool window applies, and the session is closed
/// when it runs out; a deadline that is due closes it too.
///
/// The clock moves on its own until the run ends, so the test does not
/// depend on when the client reads the held tool request: whatever the
/// order, the clock ends up past the tool window with the tool running. The
/// idle window is out of reach, so only the tool window can end the run.
#[test]
fn the_windows_and_the_deadline_close_the_session() {
    let hub_ = hub(vec![Turn::Hold(stream("fiber-clean-end"))]);
    let clock = Fake {
        base: Instant::now(),
        ms: AtomicU64::new(0),
    };
    let mut s = spec(&hub_);
    s.idle = Duration::from_secs(100_000_000);
    s.tool_idle = Duration::from_secs(30);
    let over = std::sync::atomic::AtomicBool::new(false);
    let done = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(Ordering::SeqCst) {
                clock.ms.fetch_add(31_000, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let done = harness::run_with_clock(&s, &Handle::default(), &clock, &mut |_| {});
        over.store(true, Ordering::SeqCst);
        done
    });
    assert_eq!(done.last.ended, Ended::ToolIdle);
    assert_eq!(named(&commands(&hub_), "close")[0]["args"]["now"], true);

    let hub_ = hub(vec![Turn::Hold(stream("fiber-clean-end"))]);
    let mut s = spec(&hub_);
    s.deadline = Some(clock.now().into());
    let done = harness::run_with_clock(&s, &Handle::default(), &clock, &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);
}

#[test]
fn silent_fiber_records_the_observed_work_in_flight() {
    use harness::InFlight;
    let lines = stream("fiber-clean-end");
    let run = |turn| {
        let hub_ = hub(vec![turn]);
        let mut s = spec(&hub_);
        s.idle = Duration::from_secs(1);
        s.tool_idle = Duration::from_secs(1);
        harness::run(&s, &Handle::default(), &mut |_| {}).last
    };
    let tool = run(Turn::Hold(lines.clone()));
    assert_eq!(tool.ended, Ended::ToolIdle);
    assert_eq!(
        tool.in_flight,
        Some(InFlight::ToolCall {
            name: "shell".into()
        })
    );

    let through_result = lines.iter().take(6).cloned().collect();
    let model = run(Turn::HoldAll(through_result));
    assert_eq!(model.ended, Ended::Idle);
    assert_eq!(
        model.in_flight,
        Some(InFlight::ModelRequest {
            after_tool: Some("shell".into())
        })
    );

    let before = run(Turn::HoldAll(Vec::new()));
    assert_eq!(before.ended, Ended::Idle);
    assert_eq!(before.in_flight, Some(InFlight::Neither));
}

/// A provider's 5xx is resumed on the same session, and usage adds up.
#[test]
fn a_passing_failure_is_resumed() {
    // `fiber-limit` with an overloaded provider in place of the limit.
    let overloaded = stream("fiber-limit")
        .into_iter()
        .map(|l| {
            l.replace("\"status\":429", "\"status\":529")
                .replace("You've hit your limit · resets 5pm (UTC)", "Overloaded")
        })
        .collect();
    let hub = hub(vec![
        Turn::Play(overloaded),
        Turn::Play(stream("fiber-resumed")),
    ]);
    let done = harness::run(&spec(&hub), &Handle::default(), &mut |_| {});
    assert_eq!(done.retries, 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(done.last.text, "AGAIN");
    // The failed exit reports no usage; the resumed run's is kept.
    assert_eq!(done.usage.input, 73);
    let cmds = commands(&hub);
    assert_eq!(named(&cmds, "start").len(), 1);
    let prompts = named(&cmds, "prompt");
    assert_eq!(prompts[1]["session_id"], SESSION);
    assert!(
        prompts[1]["args"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with(harness::RETRY_PROMPT)
    );
}

#[test]
fn no_hub_is_an_error() {
    let home = home();
    let mut s = spec(&Hub {
        home: home.clone(),
        commands: Default::default(),
    });
    s.env.retain(|(k, _)| k != "PROBE");
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    let error = done.last.error.unwrap();
    assert!(error.contains("cannot connect to hub socket"), "{error}");
}

/// `fiber_started` gives the version and `usage_recorded` the model; the
/// hub's own version is the fallback when the history is not replayed, as
/// on a resume.
#[test]
fn the_version_and_the_model_come_from_the_stream() {
    let mut lines = stream("fiber-clean-end");
    lines.insert(
        0,
        json!({"kind":"fiber_started","session_id":SESSION,"schema_version":1,
            "payload":{"version":"0.0.7","resumed":false}})
        .to_string(),
    );
    let h = hub(vec![Turn::Play(lines)]);
    let done = harness::run(&spec(&h), &Handle::default(), &mut |_| {});
    assert_eq!(done.last.version.as_deref(), Some("0.0.7"));
    assert_eq!(
        done.last.model.as_deref(),
        Some("opencode-go/muse-spark-1.3-contributor")
    );

    let h = hub(vec![Turn::Play(stream("fiber-resumed"))]);
    let mut s = spec(&h);
    s.resume = Some(SESSION.into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.version.as_deref(), Some("0.0.0"));
    assert!(done.last.model.is_some());
}

/// The job's effort is Fiber's thinking level: a new session starts with it
/// as an override, a resumed one is switched to it before the prompt.
#[test]
fn the_effort_is_the_thinking_level() {
    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut s = spec(&h);
    s.effort = Some("high".into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    let cmds = commands(&h);
    assert_eq!(
        named(&cmds, "start")[0]["args"]["overrides"],
        json!(["thinking=high"])
    );
    assert!(named(&cmds, "model").is_empty());

    let h = hub(vec![Turn::Play(stream("fiber-resumed"))]);
    let mut s = spec(&h);
    s.effort = Some("low".into());
    s.resume = Some(SESSION.into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    let cmds = commands(&h);
    assert!(named(&cmds, "start").is_empty());
    let kinds: Vec<&str> = cmds
        .iter()
        .map(|c| c["command"].as_str().unwrap())
        .collect();
    let model = kinds.iter().position(|k| *k == "model").unwrap();
    let prompt = kinds.iter().position(|k| *k == "prompt").unwrap();
    assert!(model < prompt, "{kinds:?}");
    assert_eq!(
        named(&cmds, "model")[0]["args"],
        json!({"model":"opencode-go/muse-spark-1.3-contributor","thinking":"low"})
    );

    // A resumed session already at the job's model and level is sent no
    // switch: Fiber refuses one naming its reviewer model (t-1165).
    let h = hub(vec![Turn::Play(stream("fiber-resumed"))]);
    let mut s = spec(&h);
    s.effort = Some("xhigh".into());
    s.resume = Some(SESSION.into());
    s.resume_same_level = true;
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    let cmds = commands(&h);
    assert!(named(&cmds, "model").is_empty(), "{cmds:?}");
    assert_eq!(named(&cmds, "prompt").len(), 1);

    // No effort: the model's own default, nothing sent.
    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    harness::run(&spec(&h), &Handle::default(), &mut |_| {});
    assert!(
        named(&commands(&h), "start")[0]["args"]
            .get("overrides")
            .is_none()
    );
}

/// pipeline.md section 4: the window a lane's session compacts at is
/// Fiber's `compaction.tokens`, given to a new session as an override: the
/// node's `compact_window_tokens` is the one window for new and resumed jobs.
/// The hub resumes a session with no overrides,
/// so a resumed one is sent no window and keeps Fiber's own.
#[test]
fn the_window_is_fibers_compaction_tokens() {
    for (window, effort, overrides) in [
        (150_000, None, json!(["compaction.tokens=150000"])),
        (
            40_000,
            Some("high"),
            json!(["thinking=high", "compaction.tokens=40000"]),
        ),
    ] {
        let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
        let mut s = spec(&h);
        s.compact_tokens = Some(window);
        s.effort = effort.map(String::from);
        let done = harness::run(&s, &Handle::default(), &mut |_| {});
        assert_eq!(done.status, "DONE", "{:?}", done.last);
        assert_eq!(
            named(&commands(&h), "start")[0]["args"]["overrides"],
            overrides
        );
    }

    let h = hub(vec![Turn::Play(stream("fiber-resumed"))]);
    let mut s = spec(&h);
    s.compact_tokens = Some(40_000);
    s.resume = Some(SESSION.into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    let cmds = commands(&h);
    assert!(named(&cmds, "start").is_empty());
    assert!(!format!("{cmds:?}").contains("compaction"), "{cmds:?}");
}

/// `cost: null` means billed calls with no known cost: the run has no
/// reported cost, so the crate prices it, and an estimate is marked as one.
#[test]
fn an_unknown_cost_is_not_zero() {
    let lines = stream("fiber-clean-end")
        .into_iter()
        .map(|l| {
            l.replace(
                "\"cost\":0.0,\"subscription_cost\":0.000603378",
                "\"cost\":null,\"subscription_cost\":0",
            )
        })
        .collect();
    let h = hub(vec![Turn::Play(lines)]);
    let done = harness::run(&spec(&h), &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    assert_eq!(done.cost_usd, None);
    assert!(done.cost_estimated);
}

/// The hub is lost after usage was recorded and before the run's exit: the
/// run's usage is what the stream showed, not nothing.
#[test]
fn usage_seen_before_the_hub_was_lost_is_kept() {
    let all = stream("fiber-clean-end");
    // turn_started, usage_recorded, text_completed: the cut follows the third.
    let lines = vec![all[0].clone(), all[3].clone(), all[1].clone()];
    let h = hub(vec![Turn::Cut(lines)]);
    let done = harness::run(&spec(&h), &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    assert_eq!(
        done.usage,
        Usage {
            input: 5542,
            output: 88,
            cache_read: 0,
            cache_write: 0
        }
    );
}

/// Usage the hub recorded is given as it arrives, not when the attempt
/// returns: a run killed while the hub still holds its turn (t-456: a
/// supervisor that died mid-attempt) has already given what it incurred.
#[test]
fn usage_is_given_while_the_turn_is_still_running() {
    let all = stream("fiber-clean-end");
    // turn_started, usage_recorded, tool_call_requested: the hub then holds.
    let lines = vec![all[0].clone(), all[3].clone(), all[2].clone()];
    let h = hub(vec![Turn::Hold(lines)]);
    let handle = Handle::default();
    let mut given = Usage::default();
    let done = harness::run(&spec(&h), &handle, &mut |event| {
        if let Event::Usage(more) = event {
            given.add(more);
            // Only a usage given mid-turn reaches here: the hub holds the
            // turn until this stop.
            handle.stop();
        }
    });
    assert_eq!(done.last.ended, Ended::Stopped);
    assert_eq!(
        given,
        Usage {
            input: 5542,
            output: 88,
            cache_read: 0,
            cache_write: 0
        }
    );
}

/// The reviewer's calls are logged beside the run's usage and change none
/// of it: the `usage` events count each of its calls once, whether the run
/// ends with the hub's total or the hub is lost before it.
#[test]
fn the_reviewers_tokens_are_counted_once_in_the_usage_events() {
    let reviewer = |cost: &str| {
        format!(
            r#"{{"kind":"usage_recorded","session_id":"{SESSION}","payload":{{"generation_id":"resp_review","model":"p/judge","cost":{cost},"tokens":{{"input":100,"output":7,"cache_read":11,"cache_write":{{}}}},"reviewer":{{"purpose":"stage_1","action_id":"a_a00fc0d4adc79343"}}}}}}"#
        )
    };
    let all = stream("fiber-clean-end");
    let calls = [reviewer("null"), reviewer("0.5")];

    // The exit's total covers the reviewer's call, as Fiber's does.
    let mut ended = all.clone();
    ended.splice(3..3, calls.clone());
    for line in &mut ended {
        *line = line.replace(
            r#""cache_read":5489,"cache_write":{},"input":5712,"output":106"#,
            r#""cache_read":5500,"cache_write":{},"input":5812,"output":113"#,
        );
    }
    // Lost after both calls, so only what was recorded is there.
    let cut = vec![all[0].clone(), calls[0].clone(), calls[1].clone()];

    for (turn, total) in [
        (
            Turn::Play(ended),
            Usage {
                input: 5812,
                output: 113,
                cache_read: 5500,
                cache_write: 0,
            },
        ),
        (
            Turn::Cut(cut),
            Usage {
                input: 100,
                output: 7,
                cache_read: 11,
                cache_write: 0,
            },
        ),
    ] {
        let h = hub(vec![turn]);
        let mut given = Usage::default();
        let mut reviewed = 0;
        let done = harness::run(&spec(&h), &Handle::default(), &mut |event| match event {
            Event::Usage(more) => given.add(more),
            Event::ReviewerUsage { .. } => reviewed += 1,
            _ => {}
        });
        assert_eq!(given, total, "{:?}", done.last);
        assert_eq!(done.usage, total);
        assert_eq!(reviewed, 2);
    }
}

/// harness.md section 2, H5: the daemon's steer request against the real
/// hub, through this crate's driver. A message sent while a tool call runs
/// is answered `sent` once the hub applies the steer, and the model acts on
/// it in the same turn. Starts a model, so it runs only when asked:
/// `cargo test -p harness --test suite fiber:: -- --ignored`. `HARNESS_FIBER_MODEL`
/// names the model (default the first review list's); the hub is the one
/// `FIBER_HOME` names, else `~/.fiber`'s.
#[test]
#[ignore = "starts a real model"]
fn live_fiber_takes_a_steer_during_a_tool_call() {
    let cwd = hermetic::temp_path("harness-steer");
    std::fs::create_dir_all(&cwd).unwrap();
    let started = cwd.join("started");
    let _ = std::fs::remove_file(&started);
    let spec = Spec {
        driver: Driver::Fiber,
        program: "fiber".into(),
        cwd: cwd.clone(),
        model: hermetic::opt_in("HARNESS_FIBER_MODEL")
            .unwrap_or_else(|| "fiber/codex/gpt-6-luna".to_string()),
        effort: None,
        prompt: format!(
            "Run exactly this one shell command and wait for it: `touch {} && sleep 20`. \
             When it returns, reply with one line: the code word you were given while it \
             ran, or NONE if you were given none.",
            started.display()
        ),
        env: Vec::new(),
        resume: None,
        idle: Duration::from_secs(120),
        tool_idle: Duration::from_secs(120),
        deadline: None,
        grace: Duration::from_secs(5),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    };
    let handle = Handle::default();
    let h = handle.clone();
    let run = std::thread::spawn(move || harness::run(&spec, &h, &mut |_| {}));
    for _ in 0..1200 {
        if started.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(started.exists(), "the tool call never started");
    let sent =
        handle.send("[yard] decision d-1 by surveyor, while you work:\nThe code word is PELICAN.");
    let done = run.join().unwrap();
    eprintln!(
        "model {:?}, harness {:?}, status {}, retries {}, text {:?}",
        done.last.model, done.last.version, done.status, done.retries, done.last.text
    );
    assert_eq!(sent, harness::Sent::Sent);
    assert!(done.last.text.contains("PELICAN"), "{}", done.last.text);
    assert_eq!(handle.send("after the end"), harness::Sent::Ended);
}

/// An activation's `TMPDIR` and the session's mark reach a Fiber session beside
/// the threads, and nothing else of the job's environment does (t-1691, t-1762).
#[test]
fn the_jobs_temp_dir_reaches_the_session_in_its_environment() {
    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut s = spec(&h);
    s.env.push(("TMPDIR".into(), "/yard-tmp/a9".into()));
    s.env.push(("YARD_FIBER_SESSION".into(), "/jobs/a9".into()));
    s.env.push(("RUST_TEST_THREADS".into(), "4".into()));
    s.env.push(("OTHER".into(), "kept out".into()));
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    assert_eq!(
        named(&commands(&h), "start")[0]["args"]["env"],
        json!([
            "RUST_TEST_THREADS=4",
            "TMPDIR=/yard-tmp/a9",
            "YARD_FIBER_SESSION=/jobs/a9"
        ])
    );
}

/// A new Fiber session needs the yard connection pairs so its tools can
/// run plain `yard` commands without naming credentials in each call.
#[test]
fn a_new_fiber_session_receives_the_yard_connection_environment() {
    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut s = spec(&h);
    s.env.push(("YARD_URL".into(), "http://yardd".into()));
    s.env
        .push(("YARD_TOKEN_FILE".into(), "conversation/token".into()));
    s.env
        .push(("YARD_TOKEN".into(), "test-secret-not-for-start".into()));
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    let cmds = commands(&h);
    let sent = &named(&cmds, "start")[0]["args"]["env"];
    assert_eq!(
        sent,
        &json!([
            "YARD_URL=http://yardd",
            "YARD_TOKEN_FILE=conversation/token",
            "YARD_TOKEN="
        ]),
        "Fiber start must receive yard connection pairs, never the token value"
    );
}

/// The host's `RUST_TEST_THREADS` reaches a Fiber job in the session's
/// environment, as `start`'s `env`, and not in its prompt; a job whose
/// environment sets none sends no `env` (worker.md section 6c).
#[test]
fn the_hosts_test_threads_reach_the_session_in_its_environment() {
    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut s = spec(&h);
    s.env.push(("RUST_TEST_THREADS".into(), "4".into()));
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last);
    let cmds = commands(&h);
    assert_eq!(
        named(&cmds, "start")[0]["args"]["env"],
        json!(["RUST_TEST_THREADS=4"])
    );
    let prompt = named(&cmds, "prompt")[0]["args"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(prompt.starts_with("do it"), "{prompt}");
    assert!(prompt.contains("STATUS: NEEDS_CONTEXT."), "{prompt}");
    assert!(!prompt.contains("RUST_TEST_THREADS"), "{prompt}");

    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    harness::run(&spec(&h), &Handle::default(), &mut |_| {});
    let cmds = commands(&h);
    assert!(named(&cmds, "start")[0]["args"].get("env").is_none());
    let prompt = named(&cmds, "prompt")[0]["args"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(!prompt.contains("RUST_TEST_THREADS"), "{prompt}");

    // An explicitly empty value is sent as it is, not dropped.
    let h = hub(vec![Turn::Play(stream("fiber-clean-end"))]);
    let mut s = spec(&h);
    s.env.push(("RUST_TEST_THREADS".into(), String::new()));
    harness::run(&s, &Handle::default(), &mut |_| {});
    let cmds = commands(&h);
    assert_eq!(
        named(&cmds, "start")[0]["args"]["env"],
        json!(["RUST_TEST_THREADS="])
    );
}
