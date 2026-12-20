//! One run of the daily harness canary (`docs/design/eval.md`, "The daily
//! harness canary"): reads a request as JSON on stdin, runs one session
//! through this crate's driver for it, and prints the result as JSON on
//! stdout. `eval/canary.py` builds and calls it once per driver; it grades
//! the work and keeps the series.
//!
//! The request: `driver`, `program`, `model`, `cwd`, `prompt`, and the caps
//! `max_turns`, `max_tokens` and `deadline_secs`; `effort` and `env` (a map)
//! are optional. A turn is counted per tool call the stream shows, the
//! nearest every driver's stream gives; the run is stopped at the cap, as
//! it is once its input plus output reach `max_tokens`. What the harness
//! kept of the session is deleted after it.

use harness::{Driver, Ended, Event, Handle, Spec};
use serde_json::{Value, json};
use std::io::Read;
use std::time::{Duration, Instant};

fn main() {
    let mut input = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut input) {
        eprintln!("canary_run: cannot read the request: {error}");
        std::process::exit(2);
    }
    match serde_json::from_str::<Value>(&input)
        .map_err(|e| e.to_string())
        .and_then(|request| canary(&request))
    {
        Ok(out) => println!("{out}"),
        Err(error) => {
            eprintln!("canary_run: {error}");
            std::process::exit(2);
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
        deadline: Some(Instant::now() + deadline),
        grace: Duration::from_secs(5),
        prompt_tool: None,
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
    };
    let handle = Handle::default();
    let (mut turns, mut used) = (0u64, 0u64);
    let mut capped: Option<&str> = None;
    let mut failed_tools = 0u64;
    let started = Instant::now();
    let finished = harness::run(&spec, &handle, &mut |event| match event {
        Event::Tool { failed, .. } => {
            turns += 1;
            failed_tools += u64::from(*failed);
            if turns >= max_turns && capped.is_none() {
                capped = Some("turns");
                handle.stop();
            }
        }
        Event::Usage(usage) => {
            used += usage.input + usage.output;
            if used >= max_tokens && capped.is_none() {
                capped = Some("tokens");
                handle.stop();
            }
        }
        _ => {}
    });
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
        _ => harness::version(&spec.program).ok(),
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
