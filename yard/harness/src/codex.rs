//! Codex `exec --json` lane sessions and stream interpretation.
//!
//! Adapted from switchyard `delegate/src/backends/codex/mod.rs` at commit
//! 06aa6f2: thread id, last completed agent message, turn completion and
//! failure, and input less cached input are retained. Yard emits its own
//! events and treats unreadable records as errors rather than ignoring them.
//! Delegate's progress snapshots and STATUS suffix are left to Yard's shared
//! supervisor. Costs are estimates from `pricing`, not Codex charges.

use crate::claude::{NO_RESULT, is_limit};
use crate::process::{self, Stream};
use crate::{Clock, Driver, Event, Handle, Outcome, Spec, Usage};
use serde_json::Value;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// Incrementally reads one Codex turn.
#[derive(Debug, Default)]
pub struct Parser {
    session: Option<String>,
    text: Option<String>,
    usage: Option<Usage>,
    completed: bool,
    error: Option<String>,
    unreadable: bool,
    tools: std::collections::HashMap<String, (String, String)>,
    running: bool,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read a JSON line, returning observable events (never reasoning).
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            self.unreadable = true;
            return Vec::new();
        };
        let Some(kind) = v.get("type").and_then(Value::as_str) else {
            self.unreadable = true;
            return Vec::new();
        };
        let mut events = Vec::new();
        match kind {
            "thread.started" => match v["thread_id"].as_str() {
                Some(id) if !id.is_empty() => {
                    if self.session.is_none() {
                        events.push(Event::Session(id.to_string()));
                    }
                    self.session = Some(id.to_string());
                }
                _ => self.unreadable = true,
            },
            "turn.started" => self.running = true,
            "item.started" | "item.updated" => {
                let item = &v["item"];
                if let (Some(id), Some(kind)) = (item["id"].as_str(), item["type"].as_str())
                    && matches!(
                        kind,
                        "command_execution" | "mcp_tool_call" | "collab_tool_call" | "web_search"
                    )
                {
                    self.tools
                        .insert(id.to_string(), (kind.to_string(), item.to_string()));
                }
            }
            "item.completed" => match v
                .get("item")
                .and_then(|item| item.get("type"))
                .and_then(Value::as_str)
            {
                Some("agent_message") => match v["item"]["text"].as_str() {
                    Some(text) => {
                        self.text = Some(text.to_string());
                        events.push(Event::Said(text.to_string()));
                    }
                    None => self.unreadable = true,
                },
                Some(
                    kind @ ("command_execution" | "mcp_tool_call" | "collab_tool_call"
                    | "web_search"),
                ) => {
                    let item = &v["item"];
                    let prior = item["id"].as_str().and_then(|id| self.tools.remove(id));
                    events.push(Event::Tool {
                        name: kind.to_string(),
                        input: prior
                            .map(|(_, input)| input)
                            .unwrap_or_else(|| item.to_string()),
                        result: item.to_string(),
                        failed: item["status"].as_str() == Some("failed"),
                        action: None,
                    });
                }
                Some(_) => {}
                None => self.unreadable = true,
            },
            "turn.completed" => {
                self.completed = true;
                self.running = false;
                if let Some(value) = v.get("usage") {
                    match usage(value) {
                        Some(u) => {
                            self.usage = Some(u);
                            events.push(Event::Usage(u));
                        }
                        None => self.unreadable = true,
                    }
                }
            }
            "turn.failed" | "error" => {
                let msg = if kind == "error" {
                    v["message"].as_str()
                } else {
                    v["error"]["message"].as_str()
                };
                if self.error.is_none() {
                    self.error = Some(
                        msg.filter(|s| !s.trim().is_empty())
                            .unwrap_or("the harness reported an error")
                            .to_string(),
                    );
                }
            }
            _ => self.unreadable = true,
        }
        events
    }

    /// Finish a turn. `launched` preserves the id of a resume that failed
    /// before its header. `model` is the requested model, not a stream field.
    pub fn finish(
        self,
        clean_exit: bool,
        stderr: String,
        launched: Option<&str>,
        model: &str,
    ) -> Outcome {
        let mut out = Outcome {
            clean_exit,
            session_id: self.session.or_else(|| launched.map(str::to_string)),
            usage: self.usage.unwrap_or_default(),
            last_turn: self.usage.unwrap_or_default(),
            stderr,
            ..Outcome::default()
        };
        if let Some(u) = self.usage.filter(|u| *u != Usage::default()) {
            out.cost_usd = crate::pricing::cost(model, &u);
            out.cost_estimated = out.cost_usd.is_some();
        }
        let failure = if let Some(error) = self.error {
            Some(error)
        } else if self.unreadable {
            Some("unreadable Codex stream".to_string())
        } else if !clean_exit
            || !self.completed
            || self
                .text
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        {
            Some(if !clean_exit && !out.stderr.trim().is_empty() {
                out.stderr.trim().to_string()
            } else {
                NO_RESULT.to_string()
            })
        } else {
            None
        };
        if let Some(error) = failure {
            out.limit = is_limit(&error) || status(&error) == Some(429);
            out.api_error_status = status(&error);
            out.is_error = Some(true);
            out.error = Some(error);
        } else {
            out.is_error = Some(false);
            out.text = self.text.unwrap_or_default();
        }
        out
    }
}

impl Stream for Parser {
    fn line(&mut self, line: &str) -> Vec<Event> {
        Parser::line(self, line)
    }
    fn unreadable(&mut self) {
        self.unreadable = true;
    }
    fn in_tool(&self) -> bool {
        !self.tools.is_empty()
    }
    fn in_flight(&self) -> crate::InFlight {
        if let Some((name, _)) = self.tools.values().next() {
            crate::InFlight::ToolCall { name: name.clone() }
        } else if self.running {
            crate::InFlight::ModelRequest { after_tool: None }
        } else {
            crate::InFlight::Neither
        }
    }
    fn flush(&mut self) -> Vec<Event> {
        self.tools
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

struct Login;
impl Stream for Login {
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

/// Arguments adapted from delegate's Codex driver; the prompt is on stdin.
pub fn argv(
    model: &str,
    effort: Option<&str>,
    resume: Option<&str>,
    cwd: &std::path::Path,
) -> Vec<String> {
    let mut args: Vec<String> = ["exec", "-s", "workspace-write", "-C"]
        .into_iter()
        .map(String::from)
        .collect();
    args.push(cwd.to_string_lossy().into_owned());
    if let Some(id) = resume {
        args.extend(["resume".into(), id.into()]);
    }
    args.extend([
        "--json".into(),
        "-m".into(),
        model.strip_prefix("codex/").unwrap_or(model).into(),
    ]);
    if let Some(effort) = effort {
        args.extend(["-c".into(), format!("model_reasoning_effort={effort}")]);
    }
    args.extend(["--".into(), "-".into()]);
    args
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let mut login = Command::new(&spec.program);
    crate::env::clean_for_job(Driver::Codex, &mut login);
    let login = handle.spawn(
        login
            .args(["login", "status"])
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .env_remove("OPENAI_API_KEY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0),
    );
    let login = match login {
        Ok(child) => process::watch(child, &mut Login, None, spec, handle, clock, &mut |_| {}),
        Err(e) => {
            return Outcome {
                error: Some(format!(
                    "Codex program missing or unavailable on {}: {}",
                    crate::antigravity::host_name(),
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
            error: Some("Codex login check stopped before it completed".into()),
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
            error: Some(format!(
                "Codex login missing on {}",
                crate::antigravity::host_name()
            )),
            is_error: Some(true),
            session_id: spec.resume.clone(),
            exit_code: login.code,
            ..Outcome::default()
        };
    }
    if handle.stopping() {
        return Outcome {
            error: Some("Codex run stopped after login check".into()),
            is_error: Some(true),
            session_id: spec.resume.clone(),
            ended: crate::Ended::Stopped,
            ..Outcome::default()
        };
    }
    let mut parser = Parser::new();
    let mut command = Command::new(&spec.program);
    crate::env::clean_for_job(Driver::Codex, &mut command);
    let child = handle.spawn(
        command
            .args(argv(
                &spec.model,
                spec.effort.as_deref(),
                spec.resume.as_deref(),
                &spec.cwd,
            ))
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .env_remove("OPENAI_API_KEY")
            .env("RUSTC_WRAPPER", "")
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
                &spec.model,
            );
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = spec.one_message();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
        });
    }
    let watched = process::watch(child, &mut parser, None, spec, handle, clock, on);
    let mut out = parser.finish(
        watched.clean,
        watched.stderr,
        spec.resume.as_deref(),
        &spec.model,
    );
    out.ended = watched.ended;
    out.in_flight = watched.in_flight;
    out.exit_code = watched.code;
    out.version = crate::version(spec.driver, &spec.program)
        .ok()
        .filter(|v| !v.is_empty());
    out
}

fn usage(value: &Value) -> Option<Usage> {
    let total = value.get("input_tokens")?.as_u64()?;
    let cached = value.get("cached_input_tokens")?.as_u64()?;
    let input = total.checked_sub(cached)?;
    let output = value.get("output_tokens")?.as_u64()?;
    let cache_write = match value.get("cache_write_input_tokens") {
        Some(n) => n.as_u64()?,
        None => 0,
    };
    Some(Usage {
        input,
        output,
        cache_read: cached,
        cache_write,
    })
}

// Codex's two provider-error formats, as in delegate's status_in_message.
fn status(message: &str) -> Option<u16> {
    let mut best: Option<(usize, u16)> = None;
    for marker in ["unexpected status ", "last status: "] {
        let mut from = 0;
        while let Some(found) = message[from..].find(marker) {
            let pos = from + found;
            let tail = &message[pos + marker.len()..];
            let digits: String = tail.chars().take(3).collect();
            if digits.len() == 3
                && digits.bytes().all(|b| b.is_ascii_digit())
                && tail.chars().nth(3).is_none_or(|c| !c.is_ascii_digit())
                && let Ok(code) = digits.parse::<u16>()
            {
                if best.is_none_or(|(previous, _)| pos < previous) {
                    best = Some((pos, code));
                }
                break;
            }
            from = pos + marker.len();
        }
    }
    best.map(|(_, code)| code)
}
