//! One run of the daily harness canary (`docs/design/eval.md`, "The daily
//! harness canary"): reads a request as JSON on stdin, runs one session
//! through this crate's driver for it, and prints the result as JSON on
//! stdout. Two programs are thin callers of [`cli`]: the `canary_run`
//! example, which `eval/canary.py` builds each day, and the hidden
//! `yard canary-run`, by which a release candidate's own `yard` runs it.
//! `eval/canary.py` grades the work and keeps the series.
//!
//! The request: `driver`, `program`, `model`, `cwd`, `prompt`, and the caps
//! `max_turns`, `max_tokens` and `deadline_secs`; `effort` and `env` (a map)
//! are optional. A turn is counted per tool call the stream shows, the
//! nearest every driver's stream gives; the run is stopped at the cap, as
//! it is once its input plus output reach `max_tokens`. What the harness
//! kept of the session is deleted after it.
//!
//! Holds: The canary's request, its caps, and the result it prints.
//!
//! Edit it for: What the canary asks of a session or reports of it.

use crate::{Driver, Ended, Event, Handle, Spec};
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

/// Run as a program with `args`: its exit code. `--drivers` prints the
/// driver names, one a line, and reads no request. 0 is a result printed
/// (a failed session's too), 2 a request or an argument it can't take.
pub fn cli(args: &[String]) -> u8 {
    let answer = match args {
        [] => std::io::read_to_string(std::io::stdin())
            .map_err(|e| format!("cannot read the request: {e}"))
            .and_then(|input| serde_json::from_str::<Value>(&input).map_err(|e| e.to_string()))
            .and_then(|request| canary(&request))
            .map(|out| out.to_string()),
        [one] if one == "--drivers" => Ok(Driver::NAMES.join("\n")),
        _ => Err("it takes a request on stdin, or --drivers".to_string()),
    };
    let printed = answer.and_then(|text| {
        writeln!(std::io::stdout(), "{text}").map_err(|e| format!("cannot print: {e}"))
    });
    match printed {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "canary_run: {error}");
            2
        }
    }
}

fn text<'a>(request: &'a Value, key: &str) -> Result<&'a str, String> {
    request[key]
        .as_str()
        .ok_or_else(|| format!("the request has no `{key}`"))
}

fn number(request: &Value, key: &str) -> Result<u64, String> {
    request[key]
        .as_u64()
        .ok_or_else(|| format!("the request has no `{key}`"))
}

/// The turn and token caps: stops the run when either is reached.
struct Caps {
    max_turns: u64,
    max_tokens: u64,
    turns: u64,
    used: u64,
    capped: Option<&'static str>,
}

impl Caps {
    fn new(max_turns: u64, max_tokens: u64) -> Self {
        Caps {
            max_turns,
            max_tokens,
            turns: 0,
            used: 0,
            capped: None,
        }
    }

    fn observe(&mut self, event: &Event, handle: &Handle) {
        match event {
            Event::Tool { .. } => {
                self.turns += 1;
                if self.turns >= self.max_turns {
                    self.cap("turns", handle);
                }
            }
            Event::Usage(usage) => {
                self.used += usage.input + usage.output;
                if self.used >= self.max_tokens {
                    self.cap("tokens", handle);
                }
            }
            _ => {}
        }
    }

    fn cap(&mut self, why: &'static str, handle: &Handle) {
        if self.capped.is_none() {
            self.capped = Some(why);
            handle.stop();
        }
    }
}

/// Run the request's session and give its result.
fn canary(request: &Value) -> Result<Value, String> {
    let name = text(request, "driver")?;
    let driver = Driver::named(name).ok_or_else(|| format!("no driver named {name}"))?;
    let max_turns = number(request, "max_turns")?;
    let max_tokens = number(request, "max_tokens")?;
    let deadline = Duration::from_secs(number(request, "deadline_secs")?);
    let env = match request["env"].as_object() {
        Some(map) => map
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect(),
        None => Vec::new(),
    };
    let spec = Spec {
        driver,
        program: text(request, "program")?.to_string(),
        cwd: text(request, "cwd")?.into(),
        model: text(request, "model")?.to_string(),
        effort: request["effort"].as_str().map(str::to_string),
        prompt: text(request, "prompt")?.to_string(),
        status: false,
        env,
        resume: None,
        idle: Duration::from_secs(300),
        tool_idle: Duration::from_secs(300),
        deadline: Some((Instant::now() + deadline).into()),
        grace: Duration::from_secs(5),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
    };
    let handle = Handle::default();
    let mut caps = Caps::new(max_turns, max_tokens);
    let mut failed_tools = 0u64;
    let started = Instant::now();
    let finished = crate::run(&spec, &handle, &mut |event| {
        if let Event::Tool { failed, .. } = event {
            failed_tools += u64::from(*failed);
        }
        caps.observe(event, &handle);
    });
    let (turns, capped) = (caps.turns, caps.capped);
    // The canary's sessions are scratch: what the harness kept of them goes.
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let forgotten = driver.forget_sessions(&spec.cwd, &var).err();
    let last = &finished.last;
    let ended = match last.ended {
        Ended::Exited => "exited",
        Ended::Stopped => "stopped",
        Ended::Idle => "idle",
        Ended::ToolIdle => "tool_idle",
        Ended::TimedOut => "timed_out",
    };
    // The version the stream gave, else the program's own.
    let version = last.version.clone().or_else(|| match driver {
        Driver::Fiber => None,
        _ => crate::version(driver, &spec.program).ok(),
    });
    Ok(json!({
        "status": finished.status,
        "ended": ended,
        "capped": capped,
        "turns": turns,
        "failed_tools": failed_tools,
        "error": last.error,
        "limit": last.limit,
        "is_error": last.is_error,
        "api_error_status": last.api_error_status,
        "clean_exit": last.clean_exit,
        "exit_code": last.exit_code,
        "session_id": last.session_id,
        "version": version,
        "model": last.model,
        "usage": finished.usage,
        "cost_usd": finished.cost_usd,
        "cost_estimated": finished.cost_estimated,
        "retries": finished.retries,
        "wall_seconds": started.elapsed().as_secs_f64(),
        "stderr": last.stderr,
        "forget_error": forgotten,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    /// A scratch directory holding a stand-in Claude Code that prints the
    /// recorded stream `name`, so no model is started.
    fn fake(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "canary-run-{name}-{}-{:?}",
            std::process::id(),
            Instant::now()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let stream =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/streams/{name}.stdout"));
        std::fs::copy(stream, dir.join("stream")).unwrap();
        let script = dir.join("fake-claude");
        std::fs::write(
            &script,
            "#!/bin/sh\nd=\"$(dirname \"$0\")\"\n[ \"$1\" = --version ] && { echo 9.9.9; exit 0; }\n\
             head -n 1 > /dev/null\ncat \"$d/stream\"\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    fn request(dir: &Path) -> Value {
        json!({
            "driver": "claude",
            "program": dir.join("fake-claude").display().to_string(),
            "model": "claude-haiku-5-5",
            "cwd": dir.display().to_string(),
            "prompt": "write solution.py",
            "max_turns": 10,
            "max_tokens": 200000,
            "deadline_secs": 60,
        })
    }

    #[test]
    fn a_clean_recorded_run_gives_its_usage_cost_and_exit() {
        let dir = fake("clean-end");
        let out = canary(&request(&dir)).unwrap();
        assert_eq!(out["status"], "DONE", "{out}");
        assert_eq!(out["ended"], "exited", "{out}");
        assert_eq!(out["capped"], Value::Null, "{out}");
        assert_eq!(out["cost_usd"], 0.00446546, "{out}");
        assert_eq!(out["retries"], 0, "{out}");
        assert!(out["usage"]["output"].as_u64().unwrap() > 0, "{out}");
        assert_eq!(out["limit"], false, "{out}");
    }

    fn tool() -> Event {
        Event::Tool {
            name: "Bash".into(),
            input: "{}".into(),
            result: String::new(),
            failed: false,
            action: None,
        }
    }

    #[test]
    fn the_turn_cap_stops_the_session_at_the_tool_call_that_reaches_it() {
        let (handle, mut caps) = (Handle::default(), Caps::new(2, 1_000_000));
        caps.observe(&tool(), &handle);
        assert!(!handle.stopping());
        caps.observe(&tool(), &handle);
        assert!(handle.stopping());
        assert_eq!((caps.turns, caps.capped), (2, Some("turns")));
    }

    #[test]
    fn the_token_cap_stops_the_session_when_input_plus_output_reach_it() {
        let (handle, mut caps) = (Handle::default(), Caps::new(10, 100));
        let usage = |input, output, cache_read| {
            Event::Usage(crate::Usage {
                input,
                output,
                cache_read,
                cache_write: 0,
            })
        };
        caps.observe(&usage(30, 20, 9999), &handle);
        assert!(!handle.stopping(), "cache reads do not count");
        caps.observe(&usage(30, 20, 0), &handle);
        assert!(handle.stopping());
        assert_eq!(caps.capped, Some("tokens"));
    }

    #[test]
    fn a_recorded_run_over_the_cap_reports_it() {
        let dir = fake("clean-end");
        let mut over = request(&dir);
        over["max_turns"] = json!(1);
        let out = canary(&over).unwrap();
        assert_eq!(out["capped"], "turns", "{out}");
    }

    #[test]
    fn a_limit_is_reported_as_a_limit() {
        let dir = fake("limit");
        let out = canary(&request(&dir)).unwrap();
        assert_eq!(out["limit"], true, "{out}");
    }

    #[test]
    fn a_request_without_a_field_or_with_an_unknown_driver_is_refused() {
        let dir = fake("clean-end");
        let mut bad = request(&dir);
        bad["driver"] = json!("codex");
        assert!(canary(&bad).unwrap_err().contains("no driver named codex"));
        let mut bad = request(&dir);
        bad.as_object_mut().unwrap().remove("max_turns");
        assert!(canary(&bad).unwrap_err().contains("max_turns"));
    }
}
