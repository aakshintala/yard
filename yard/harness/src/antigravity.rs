//! Antigravity lane sessions, using `agy` 1.6.4's stream-json protocol.
//!
//! The executable and login are the lane user's own; the driver never reads
//! the login. Messages sent during a turn are held by the shared inbox and
//! delivered in a resumed turn. Usage on a result is cumulative across a
//! conversation, so this driver counts the current stream's step usage.
//! The CLI does not report a cost or compaction.

use crate::claude::{NO_RESULT, is_limit};
use crate::process::{self, Stream};
use crate::{Clock, Event, Handle, Outcome, Spec, Usage};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// Session settings: the deny is a reminder, not containment. `git -C .
/// push` and `sh -c 'git push ...'` bypass it; the lane uid is the boundary.
///
/// `agentMode` "" is Default. Auto is the default mode wherever it is
/// available, and Auto turns the terminal sandbox on by itself, so both keys
/// are needed: `enableTerminalSandbox` false alone does not stop Auto from
/// sandboxing. Default with the sandbox off leaves the lane uid as containment.
pub fn settings() -> Value {
    json!({"agentMode": "", "enableTerminalSandbox": false, "permissions": {
        "allow": ["command(*)", "read_file(*)", "write_file(*)", "read_url(*)", "execute_url(*)", "mcp(*)"],
        "deny": ["command(git push)"]
    }})
}

/// Arguments excluding the program and the prompt, which travels on stdin.
pub fn argv(model: &str, effort: Option<&str>, resume: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--log-file",
        "/dev/null",
        "--settings",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    args.push(settings().to_string());
    if !model.is_empty() {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    if let Some(id) = resume {
        args.extend(["--conversation".into(), id.into()]);
    }
    args
}

#[derive(Default)]
pub struct Parser {
    session: Option<String>,
    result: Option<Value>,
    model: Option<String>,
    unreadable: bool,
    steps: HashMap<u64, Usage>,
    last_turn: Usage,
    running_tools: HashMap<u64, (String, String)>,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn line(&mut self, line: &str) -> Vec<Event> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            self.unreadable = true;
            return Vec::new();
        };
        let Some(kind) = v["event"].as_str() else {
            self.unreadable = true;
            return Vec::new();
        };
        let mut events = Vec::new();
        match kind {
            "init" => {
                self.model = v["init"]["model"].as_str().map(String::from);
                if let Some(id) = v["conversation_id"].as_str().filter(|id| !id.is_empty()) {
                    self.session = Some(id.to_string());
                    events.push(Event::Session(id.to_string()));
                } else {
                    self.unreadable = true;
                }
            }
            "step_update" => {
                let s = &v["step_update"];
                let (Some(index), Some(state), Some(kind)) = (
                    s["step_index"].as_u64(),
                    s["state"].as_str(),
                    s["step_type"].as_str(),
                ) else {
                    self.unreadable = true;
                    return events;
                };
                if let Some(u) = s.get("usage") {
                    match usage(u) {
                        Some(u) => {
                            let previous = self.steps.get(&index).copied().unwrap_or_default();
                            let u = previous.most(&u);
                            self.steps.insert(index, u);
                            let delta = u.minus(&previous);
                            if delta != Usage::default() {
                                events.push(Event::Usage(delta));
                            }
                            if kind == "agent_response" {
                                self.last_turn = u;
                            }
                        }
                        None => self.unreadable = true,
                    }
                }
                if kind == "tool" {
                    let info = &s["tool_info"];
                    let name = s["tool_name"]
                        .as_str()
                        .or_else(|| info["name"].as_str())
                        .unwrap_or("tool")
                        .to_string();
                    let input = info
                        .get("parameters")
                        .map(Value::to_string)
                        .unwrap_or_default();
                    if state == "ACTIVE" {
                        self.running_tools.insert(index, (name, input));
                    } else if state == "DONE" {
                        let (old_name, old_input) =
                            self.running_tools.remove(&index).unwrap_or_default();
                        let name = if name == "tool" && !old_name.is_empty() {
                            old_name
                        } else {
                            name
                        };
                        let input = if input.is_empty() { old_input } else { input };
                        events.push(Event::Tool {
                            name,
                            input,
                            result: info["output"].as_str().unwrap_or("").to_string(),
                            failed: info.get("error").is_some_and(|e| !e.is_null()),
                            action: None,
                        });
                    }
                }
            }
            "result" => {
                if !v["result"].is_object() || self.result.is_some() {
                    self.unreadable = true;
                } else {
                    let r = &v["result"];
                    if let Some(id) = r["conversation_id"].as_str().filter(|s| !s.is_empty()) {
                        self.session = Some(id.to_string());
                    }
                    if r["status"].as_str() == Some("SUCCESS")
                        && !has_denied(r)
                        && let Some(text) = r["response"].as_str().filter(|s| !s.trim().is_empty())
                    {
                        events.push(Event::Said(text.trim_end().to_string()));
                    }
                    self.result = Some(r.clone());
                }
            }
            _ => self.unreadable = true,
        }
        events
    }

    pub fn finish(self, clean: bool, stderr: String, launched: Option<&str>) -> Outcome {
        let mut total = Usage::default();
        for u in self.steps.values() {
            total.add(u);
        }
        let mut out = Outcome {
            clean_exit: clean,
            session_id: self.session.or_else(|| launched.map(String::from)),
            model: self.model,
            usage: total,
            last_turn: self.last_turn,
            stderr,
            is_error: Some(true),
            ..Outcome::default()
        };
        let error = if self.unreadable {
            Some("unreadable Antigravity stream".to_string())
        } else if let Some(r) = self.result {
            if r["status"].as_str() != Some("SUCCESS") {
                Some(
                    r["error"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Antigravity reported an error")
                        .to_string(),
                )
            } else if has_denied(&r) {
                Some("Antigravity left an action awaiting permission".to_string())
            } else if !clean {
                Some("Antigravity exited unsuccessfully".to_string())
            } else if let Some(text) = r["response"].as_str().filter(|s| !s.trim().is_empty()) {
                out.is_error = Some(false);
                out.text = text.trim_end().to_string();
                None
            } else {
                Some("Antigravity returned an empty response".to_string())
            }
        } else {
            Some(NO_RESULT.to_string())
        };
        if let Some(error) = error {
            out.limit = is_limit(&error);
            out.error = Some(error);
        }
        out
    }
}

fn has_denied(r: &Value) -> bool {
    r.get("denied_actions")
        .is_some_and(|d| !d.is_null() && d.as_array().is_none_or(|a| !a.is_empty()))
}

fn usage(v: &Value) -> Option<Usage> {
    Some(Usage {
        input: v["input_tokens"].as_u64()?,
        output: v["output_tokens"].as_u64()?,
        cache_read: v["cache_read_tokens"].as_u64()?,
        cache_write: 0,
    })
}

impl Stream for Parser {
    fn line(&mut self, line: &str) -> Vec<Event> {
        Parser::line(self, line)
    }
    fn unreadable(&mut self) {
        self.unreadable = true;
    }
    fn in_tool(&self) -> bool {
        !self.running_tools.is_empty()
    }
    fn in_flight(&self) -> crate::InFlight {
        if let Some((name, _)) = self.running_tools.values().next() {
            crate::InFlight::ToolCall { name: name.clone() }
        } else if self.session.is_some() && self.result.is_none() {
            crate::InFlight::ModelRequest { after_tool: None }
        } else {
            crate::InFlight::Neither
        }
    }
    fn flush(&mut self) -> Vec<Event> {
        self.running_tools
            .drain()
            .map(|(_, (name, input))| Event::Tool {
                name,
                input,
                result: String::new(),
                failed: false,
                action: None,
            })
            .collect()
    }
}

pub(crate) fn host_name() -> String {
    let mut name = [0_u8; 256];
    // gethostname writes a bounded, NUL-terminated machine name on both
    // supported platforms; retain a safe fallback if it cannot be read.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return "this host".into();
    }
    let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
    let text = String::from_utf8_lossy(&name[..end]);
    if text.is_empty() {
        "this host".into()
    } else {
        text.into_owned()
    }
}

struct LoginStream;

impl Stream for LoginStream {
    fn line(&mut self, _: &str) -> Vec<Event> {
        Vec::new()
    }
    fn in_tool(&self) -> bool {
        false
    }
    fn flush(&mut self) -> Vec<Event> {
        Vec::new()
    }
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let mut login = Command::new(&spec.program);
    crate::env::clean_for_job(crate::Driver::Antigravity, &mut login);
    let login = handle.spawn(
        login
            .args(["login", "--status"])
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0),
    );
    let login = match login {
        Ok(child) => process::watch(
            child,
            &mut LoginStream,
            None,
            spec,
            handle,
            clock,
            &mut |_| {},
        ),
        Err(e) => {
            return Outcome {
                error: Some(format!(
                    "Antigravity program missing or unavailable on {}: {}",
                    host_name(),
                    process::spawn_failure(spec, &e)
                )),
                is_error: Some(true),
                session_id: spec.resume.clone(),
                ..Outcome::default()
            };
        }
    };
    if login.ended != crate::Ended::Exited {
        return Outcome {
            error: Some("Antigravity login check stopped before it completed".into()),
            is_error: Some(true),
            session_id: spec.resume.clone(),
            ended: login.ended,
            in_flight: login.in_flight,
            exit_code: login.code,
            ..Outcome::default()
        };
    }
    if !login.clean {
        return Outcome {
            error: Some(format!("Antigravity login missing on {}", host_name())),
            is_error: Some(true),
            session_id: spec.resume.clone(),
            exit_code: login.code,
            ..Outcome::default()
        };
    }
    if handle.stopping() {
        return Outcome {
            error: Some("Antigravity run stopped after login check".into()),
            is_error: Some(true),
            session_id: spec.resume.clone(),
            ended: crate::Ended::Stopped,
            ..Outcome::default()
        };
    }
    let mut parser = Parser::new();
    let mut command = Command::new(&spec.program);
    crate::env::clean_for_job(crate::Driver::Antigravity, &mut command);
    let child = handle.spawn(
        command
            .args(argv(
                &spec.model,
                spec.effort.as_deref(),
                spec.resume.as_deref(),
            ))
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0),
    );
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            return parser.finish(
                false,
                process::spawn_failure(spec, &e),
                spec.resume.as_deref(),
            );
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let prompt =
            json!({"event":"user", "message":{"content":spec.one_message()}}).to_string() + "\n";
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
        });
    }
    let watched = process::watch(child, &mut parser, None, spec, handle, clock, on);
    let interrupted =
        watched.ended == crate::Ended::Stopped && parser.result.is_none() && !parser.unreadable;
    let mut out = parser.finish(watched.clean, watched.stderr, spec.resume.as_deref());
    if interrupted {
        out.error = Some("interrupted".into());
    }
    out.ended = watched.ended;
    out.in_flight = watched.in_flight;
    out.exit_code = watched.code;
    out.version = crate::version(spec.driver, &spec.program)
        .ok()
        .filter(|v| !v.is_empty());
    out
}
