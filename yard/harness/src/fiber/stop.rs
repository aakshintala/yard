//! Stopping one Fiber session by its id, for a job that lost the hub and is
//! about to be retried (`docs/design/parks.md`, section 1): a `full`
//! subscribe, which replays the session's log and so its usage, then a
//! `close` with `now`. Only commands on that session are sent, never one
//! that stops the hub.

use super::hub::{close_now_command, subscribe_command, subscribe_summary_command};
use crate::Usage;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// What came of stopping a session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stopped {
    /// Whether the session is known to run no more: it exited after taking
    /// the `close`, or the hub has no such session.
    pub stopped: bool,
    /// The session's tokens as far as its stream gave them, over its whole
    /// log; `None` when it gave none.
    pub usage: Option<Usage>,
}

/// Stop session `id` on the hub a job with environment `env` connects to,
/// giving it `within`. What could not be done shows as `stopped: false`.
pub fn stop(env: &[(String, String)], id: &str, within: Duration) -> Stopped {
    let Ok(socket) = super::socket_in(env) else {
        return Stopped::default();
    };
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (done, wait) = mpsc::channel();
    let (shared, id) = (Arc::clone(&seen), id.to_string());
    let deadline = Instant::now() + within;
    std::thread::spawn(move || {
        let _ = close(socket, &id, deadline, &shared);
        let _ = done.send(());
    });
    // A connect or a write can block past the socket's timeouts: what was
    // seen by the deadline is the answer.
    let _ = wait.recv_timeout(within);
    seen.lock().unwrap_or_else(|e| e.into_inner()).result()
}

#[derive(Default)]
struct Seen {
    stopped: bool,
    /// Each model call's tokens by `generation_id`: a later line replaces
    /// an earlier one.
    calls: HashMap<String, Usage>,
}

impl Seen {
    fn result(&self) -> Stopped {
        let usage = (!self.calls.is_empty()).then(|| {
            self.calls.values().fold(Usage::default(), |mut sum, call| {
                sum.add(call);
                sum
            })
        });
        Stopped {
            stopped: self.stopped,
            usage,
        }
    }
}

fn close(socket: PathBuf, id: &str, deadline: Instant, seen: &Mutex<Seen>) -> std::io::Result<()> {
    let stream = UnixStream::connect(socket)?;
    let left = || {
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    };
    stream.set_read_timeout(Some(left()))?;
    stream.set_write_timeout(Some(left()))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 || !line.contains("\"hub_hello\"") {
        return Ok(());
    }
    let (mut subscribe, mut close) = ("stop-subscribe", "stop-close");
    writeln!(writer, "{}", subscribe_command(subscribe, id))?;
    writeln!(writer, "{}", close_now_command(close, id))?;
    let mut closing = false;
    loop {
        if Instant::now() >= deadline {
            return Ok(());
        }
        line.clear();
        // macOS may reject a timeout change after the peer has hung up,
        // even while the reader still has the close confirmation buffered.
        if let Err(error) = reader.get_ref().set_read_timeout(Some(left()))
            && error.kind() != std::io::ErrorKind::InvalidInput
        {
            return Err(error);
        }
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let payload = &event["payload"];
        let ours = event["session_id"].as_str().is_none_or(|of| of == id);
        match event["kind"].as_str() {
            Some("command_accepted") if payload["command_id"] == close => closing = true,
            Some("command_rejected") => {
                let gone = payload["code"] == "session_not_found";
                if payload["command_id"] == subscribe {
                    if gone {
                        lock(seen).stopped = true;
                        return Ok(());
                    }
                    // A log the hub cannot replay: close without it.
                    if subscribe == "stop-subscribe" {
                        (subscribe, close) = ("stop-summary", "stop-close-again");
                        writeln!(writer, "{}", subscribe_summary_command(subscribe, id))?;
                        writeln!(writer, "{}", close_now_command(close, id))?;
                    } else {
                        return Ok(());
                    }
                } else if payload["command_id"] == close {
                    return Ok(());
                }
            }
            Some("usage_recorded") if ours => {
                if let Some(call) = payload["generation_id"].as_str() {
                    let tokens = payload.get("tokens");
                    let count = |key: &str| super::finite(tokens.and_then(|t| t.get(key))) as u64;
                    let usage = Usage {
                        input: count("input"),
                        output: count("output"),
                        cache_read: count("cache_read"),
                        cache_write: super::cache_write_tokens(tokens) as u64,
                    };
                    lock(seen).calls.insert(call.to_string(), usage);
                }
            }
            // The replayed log of a resumed session holds earlier exits:
            // only one after the `close` was taken is this stop's.
            Some("fiber_exited") if ours && closing => {
                lock(seen).stopped = true;
                return Ok(());
            }
            Some("stream_closed") if ours => return Ok(()),
            _ => {}
        }
    }
}

fn lock(seen: &Mutex<Seen>) -> std::sync::MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::net::UnixListener;

    /// A hub that answers the two commands with `replies`, and the commands
    /// it read.
    fn hub(replies: Vec<Value>) -> (Vec<(String, String)>, mpsc::Receiver<Value>) {
        let home = crate::hermetic::temp_path("stop");
        std::fs::create_dir_all(home.join("run")).unwrap();
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        let (read, commands) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            writeln!(conn, "{}", json!({"kind": "hub_hello"})).unwrap();
            let mut lines = BufReader::new(conn.try_clone().unwrap()).lines();
            for _ in 0..2 {
                let line = lines.next().unwrap().unwrap();
                read.send(serde_json::from_str(&line).unwrap()).unwrap();
            }
            for reply in replies {
                writeln!(conn, "{reply}").unwrap();
            }
            // Held open until the client leaves.
            let _ = lines.next();
        });
        let env = vec![("FIBER_HOME".to_string(), home.display().to_string())];
        (env, commands)
    }

    fn accepted(command: &str) -> Value {
        json!({"kind": "command_accepted", "payload": {"command_id": command}})
    }

    fn event(kind: &str, payload: Value) -> Value {
        json!({"kind": kind, "session_id": "s_1", "payload": payload})
    }

    fn usage(call: &str, input: u64) -> Value {
        event(
            "usage_recorded",
            json!({"generation_id": call, "tokens": {"input": input, "output": 1}}),
        )
    }

    const WITHIN: Duration = Duration::from_secs(20);

    #[test]
    fn the_session_is_closed_and_its_usage_read_from_the_replayed_log() {
        let (env, commands) = hub(vec![
            accepted("stop-subscribe"),
            usage("g1", 10),
            event("fiber_exited", json!({"exit_code": 0})),
            usage("g2", 5),
            accepted("stop-close"),
            usage("g2", 7),
            event("fiber_exited", json!({"exit_code": 0})),
        ]);

        let stopped = stop(&env, "s_1", WITHIN);

        assert!(stopped.stopped);
        let used = stopped.usage.unwrap();
        assert_eq!((used.input, used.output), (17, 2));
        let sent: Vec<Value> = commands.iter().take(2).collect();
        assert_eq!(sent[0]["command"], "subscribe");
        assert_eq!(sent[0]["args"]["level"], "full");
        assert_eq!(sent[1]["command"], "close");
        assert_eq!(sent[1]["args"]["now"], true);
        assert!(sent.iter().all(|c| c["session_id"] == "s_1"), "{sent:?}");
    }

    #[test]
    fn a_close_confirmed_before_the_hub_hangs_up_is_stopped() {
        let home = crate::hermetic::temp_path("stop-hangup");
        std::fs::create_dir_all(home.join("run")).unwrap();
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        let hub = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            writeln!(conn, "{}", json!({"kind": "hub_hello"})).unwrap();
            let mut lines = BufReader::new(conn.try_clone().unwrap()).lines();
            for _ in 0..2 {
                lines.next().unwrap().unwrap();
            }
            write!(
                conn,
                "{}\n{}\n{}\n",
                accepted("stop-subscribe"),
                accepted("stop-close"),
                event("fiber_exited", json!({"exit_code": 0}))
            )
            .unwrap();
            conn.shutdown(std::net::Shutdown::Both).unwrap();
        });
        let env = vec![("FIBER_HOME".to_string(), home.display().to_string())];
        assert!(stop(&env, "s_1", WITHIN).stopped);
        hub.join().unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_refused_close_is_not_stopped_and_keeps_the_usage_read() {
        let (env, _commands) = hub(vec![
            accepted("stop-subscribe"),
            usage("g1", 10),
            json!({"kind": "command_rejected",
                "payload": {"command_id": "stop-close", "code": "session_held"}}),
        ]);

        let stopped = stop(&env, "s_1", WITHIN);

        assert!(!stopped.stopped);
        assert_eq!(stopped.usage.unwrap().input, 10);
    }

    #[test]
    fn a_session_the_hub_does_not_have_is_stopped() {
        let (env, _commands) = hub(vec![json!({"kind": "command_rejected",
            "payload": {"command_id": "stop-subscribe", "code": "session_not_found"}})]);

        assert!(stop(&env, "s_1", WITHIN).stopped);
    }

    #[test]
    fn a_session_that_does_not_exit_in_time_is_not_stopped() {
        let (env, _commands) = hub(vec![accepted("stop-subscribe"), accepted("stop-close")]);

        let stopped = stop(&env, "s_1", Duration::from_millis(200));

        assert_eq!(stopped, Stopped::default());
    }

    #[test]
    fn no_hub_is_not_stopped() {
        let home = crate::hermetic::temp_path("stop");
        let env = vec![("FIBER_HOME".to_string(), home.display().to_string())];

        assert_eq!(stop(&env, "s_1", WITHIN), Stopped::default());
    }
}
