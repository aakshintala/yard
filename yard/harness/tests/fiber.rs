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
//! The fake hub assigns each line it sends a `seq`. After the prompt's ack
//! it sends the stream's lines up to its `fiber_exited`, which it holds
//! until the client's `close`; a stream with no `turn_completed` exits at
//! once. A `close` with `now` ends the turn `cancelled` and exits 0, as
//! Fiber's docs/invocation.md says.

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
    /// Play the stream's first lines, then close the connection and the
    /// socket: the hub is gone.
    Cut(Vec<String>),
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
    let dir = PathBuf::from("/tmp").join(format!(
        "yh-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("run")).unwrap();
    dir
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
        Turn::Play(l) | Turn::Hold(l) | Turn::Cut(l) => l.clone(),
    };
    let mut started = false;
    let mut exit: Option<Value> = None;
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
            "prompt" => {
                send(&mut out, accept(Value::Null), None);
                let ends = lines.iter().any(|l| l.contains("\"turn_completed\""));
                for (n, raw) in lines.iter().enumerate() {
                    let value: Value = serde_json::from_str(&raw.replace("$C", &id)).unwrap();
                    if value["kind"] == "fiber_exited" && ends {
                        exit = Some(value);
                        continue;
                    }
                    send(&mut out, value.clone(), None);
                    let hold =
                        matches!(turn, Turn::Hold(_)) && value["kind"] == "tool_call_requested";
                    if hold || (matches!(turn, Turn::Cut(_)) && n == 2) {
                        break;
                    }
                }
                if matches!(turn, Turn::Cut(_)) {
                    return;
                }
            }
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
    }
}

fn commands(hub: &Hub) -> Vec<Value> {
    hub.commands.lock().unwrap().clone()
}

fn named<'a>(cmds: &'a [Value], name: &str) -> Vec<&'a Value> {
    cmds.iter().filter(|c| c["command"] == name).collect()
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
    assert_eq!(events[0], Event::Session(SESSION.into()));
    assert!(events.contains(&Event::Usage(done.usage)));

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
#[test]
fn the_windows_and_the_deadline_close_the_session() {
    let hub_ = hub(vec![Turn::Hold(stream("fiber-clean-end"))]);
    let clock = Fake {
        base: Instant::now(),
        ms: AtomicU64::new(0),
    };
    let mut s = spec(&hub_);
    s.idle = Duration::from_secs(600);
    s.tool_idle = Duration::from_secs(30);
    let done = harness::run_with_clock(&s, &Handle::default(), &clock, &mut |event| {
        if matches!(event, Event::Session(_)) {
            clock.ms.fetch_add(31_000, Ordering::SeqCst);
        }
    });
    assert_eq!(done.last.ended, Ended::ToolIdle);
    assert_eq!(named(&commands(&hub_), "close")[0]["args"]["now"], true);

    let hub_ = hub(vec![Turn::Hold(stream("fiber-clean-end"))]);
    let mut s = spec(&hub_);
    s.deadline = Some(clock.now());
    let done = harness::run_with_clock(&s, &Handle::default(), &clock, &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);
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
