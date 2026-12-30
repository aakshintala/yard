//! Pi's JSON lane driver, adapted from switchyard delegate's
//! `delegate/src/backends/pi/mod.rs` at 06aa6f2. Kept: JSON mode, a chosen
//! session id, the prompt on stdin, assistant message usage, agent_end text
//! and stopReason, and a private spill directory to avoid recursive output.
//! Changed: yard events, watchdog, error and limit handling,
//! and strict unreadable-output handling. Omitted: delegate's bookkeeping,
//! binary lookup and progress snapshots, which yard supplies itself; RPC role
//! sessions and their extensions belong to the later role-driver ticket.
//! Pi uses the host's existing login and accepts no messages during a turn.

use crate::claude::{NO_RESULT, is_limit};
use crate::process;
use crate::{Clock, Event, Handle, Outcome, Spec, Usage};
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn argv(model: &str, session: &str) -> Vec<String> {
    [
        "-p",
        "--mode",
        "json",
        "--model",
        model,
        "--session-id",
        session,
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn session_id() -> std::io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    ))
}

/// Keep Pi's bash spill files out of a search of the job's temporary root.
/// A resumed session can reuse its directory, but never a planted symlink.
fn spill_dir(root: &Path, session: &str) -> std::io::Result<PathBuf> {
    if session.is_empty() || session.contains('/') || session.contains('\0') {
        return Err(std::io::Error::other("invalid Pi session id"));
    }
    let dir = root.join(format!(".yard-pi-{session}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => return Ok(dir),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(&dir)?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(std::io::Error::other("Pi spill directory is not private"));
    }
    Ok(dir)
}

#[derive(Default)]
pub struct Parser {
    session: Option<String>,
    model: Option<String>,
    usage: Usage,
    last_turn: Usage,
    end: Option<Value>,
    invalid: bool,
    saw: bool,
    calls: Vec<(String, String, String)>,
}
impl Parser {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn in_tool(&self) -> bool {
        !self.calls.is_empty()
    }
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        if line.trim().is_empty() {
            return vec![];
        }
        self.saw = true;
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            self.invalid = true;
            return vec![];
        };
        let Some(kind) = v["type"].as_str() else {
            self.invalid = true;
            return vec![];
        };
        let mut events = vec![];
        match kind {
            "session" => {
                if let Some(id) = v["id"].as_str() {
                    self.session = Some(id.into());
                    events.push(Event::Session(id.into()));
                }
            }
            "message_end" if v["message"]["role"] == "assistant" => {
                let m = &v["message"];
                self.model = m["model"].as_str().map(String::from).or(self.model.take());
                if m["usage"].is_object() {
                    let u = &m["usage"];
                    let usage = Usage {
                        input: u["input"].as_u64().unwrap_or(0),
                        output: u["output"].as_u64().unwrap_or(0),
                        cache_read: u["cacheRead"].as_u64().unwrap_or(0),
                        cache_write: u["cacheWrite"].as_u64().unwrap_or(0),
                    };
                    self.usage.add(&usage);
                    self.last_turn = usage;
                    events.push(Event::Usage(usage));
                }
                let text = text(m);
                if !text.trim().is_empty() {
                    events.push(Event::Said(text));
                }
            }
            "tool_execution_start" => {
                self.calls.push((
                    v["toolCallId"].as_str().unwrap_or("").into(),
                    v["toolName"].as_str().unwrap_or("tool").into(),
                    v["args"].to_string(),
                ));
            }
            "tool_execution_end" => {
                let id = v["toolCallId"].as_str().unwrap_or("");
                if let Some(i) = self.calls.iter().position(|c| c.0 == id) {
                    let (_, name, input) = self.calls.remove(i);
                    let result = v["result"]["content"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|p| p["text"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    events.push(Event::Tool {
                        name,
                        input,
                        result,
                        failed: v["isError"].as_bool().unwrap_or(false),
                        action: None,
                    });
                }
            }
            "agent_end" => {
                if self.end.replace(v).is_some() {
                    self.invalid = true;
                }
            }
            "agent_start"
            | "agent_settled"
            | "entry_appended"
            | "turn_start"
            | "turn_end"
            | "message_start"
            | "message_end"
            | "message_update"
            | "tool_execution_update" => {}
            _ => self.invalid = true,
        }
        events
    }
    pub fn flush(&mut self) -> Vec<Event> {
        self.calls
            .drain(..)
            .map(|(_, name, input)| Event::Tool {
                name,
                input,
                result: String::new(),
                failed: false,
                action: None,
            })
            .collect()
    }
    pub fn finish(self, clean: bool, stderr: String, launched: Option<&str>) -> Outcome {
        let mut out = Outcome {
            session_id: self.session.or_else(|| launched.map(String::from)),
            model: self.model,
            usage: self.usage,
            last_turn: self.last_turn,
            clean_exit: clean,
            stderr: stderr.clone(),
            ..Outcome::default()
        };
        let assistant = self
            .end
            .as_ref()
            .and_then(|v| v["messages"].as_array())
            .and_then(|ms| ms.iter().rev().find(|m| m["role"] == "assistant"));
        let err = if self.invalid {
            Some("unreadable Pi output".to_string())
        } else if let Some(m) = assistant {
            match m["stopReason"].as_str() {
                Some("stop") => {
                    out.text = text(m);
                    out.is_error = Some(false);
                    None
                }
                Some("error") | Some("aborted") => Some(
                    m["errorMessage"]
                        .as_str()
                        .unwrap_or("Pi reported an error")
                        .to_string(),
                ),
                _ => Some("Pi result has an unknown or missing stopReason".into()),
            }
        } else if !self.saw && !stderr.trim().is_empty() {
            Some(stderr.trim().into())
        } else {
            Some(NO_RESULT.into())
        };
        if let Some(error) = err {
            out.limit = is_limit(&error) || error.contains("429");
            out.api_error_status = error
                .split_once(" API error (")
                .and_then(|(_, r)| r.split_once("):"))
                .and_then(|(n, _)| n.parse().ok());
            out.error = Some(error);
            out.is_error = Some(true);
        }
        out
    }
}
fn text(m: &Value) -> String {
    m["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["type"] == "text")
        .filter_map(|x| x["text"].as_str())
        .collect::<Vec<_>>()
        .join("")
}
impl process::Stream for Parser {
    fn line(&mut self, l: &str) -> Vec<Event> {
        self.line(l)
    }
    fn in_tool(&self) -> bool {
        self.in_tool()
    }
    fn in_flight(&self) -> crate::InFlight {
        if let Some((_, name, _)) = self.calls.first() {
            crate::InFlight::ToolCall { name: name.clone() }
        } else if self.saw && self.end.is_none() {
            crate::InFlight::ModelRequest { after_tool: None }
        } else {
            crate::InFlight::Neither
        }
    }
    fn unreadable(&mut self) {
        self.invalid = true;
    }
    fn flush(&mut self) -> Vec<Event> {
        self.flush()
    }
}
pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let id = match spec.resume.clone().map(Ok).unwrap_or_else(session_id) {
        Ok(id) => id,
        Err(e) => return Parser::new().finish(false, format!("Pi session id: {e}"), None),
    };
    let root = spec
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == "TMPDIR")
        .map(|(_, v)| PathBuf::from(v))
        .unwrap_or_else(std::env::temp_dir);
    let tmp = match spill_dir(&root, &id) {
        Ok(tmp) => tmp,
        Err(e) => {
            return Parser::new().finish(false, format!("Pi temporary directory: {e}"), Some(&id));
        }
    };
    let mut parser = Parser::new();
    let mut command = Command::new(&spec.program);
    crate::env::clean_for_job(crate::Driver::Pi, &mut command);
    let spawned = handle.spawn(
        command
            .args(argv(&spec.model, &id))
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .env("TMPDIR", tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0),
    );
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return parser.finish(
                false,
                format!("Pi program {}: {e}", spec.program),
                Some(&id),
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
    let mut out = parser.finish(watched.clean, watched.stderr, Some(&id));
    out.ended = watched.ended;
    out.in_flight = watched.in_flight;
    out.exit_code = watched.code;
    out.version = crate::version(spec.driver, &spec.program)
        .ok()
        .filter(|v| !v.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InFlight;
    use crate::process::Stream;

    #[test]
    fn watchdog_reports_the_open_tool_or_model_request() {
        let mut parser = Parser::new();
        assert_eq!(parser.in_flight(), InFlight::Neither);
        parser.line(r#"{"type":"session","id":"s"}"#);
        assert_eq!(
            parser.in_flight(),
            InFlight::ModelRequest { after_tool: None }
        );
        parser.line(
            r#"{"type":"tool_execution_start","toolCallId":"c","toolName":"bash","args":{}}"#,
        );
        assert_eq!(
            parser.in_flight(),
            InFlight::ToolCall {
                name: "bash".into()
            }
        );
        parser.line(r#"{"type":"tool_execution_end","toolCallId":"c"}"#);
        assert_eq!(
            parser.in_flight(),
            InFlight::ModelRequest { after_tool: None }
        );
        parser.line(r#"{"type":"agent_end","messages":[]}"#);
        assert_eq!(parser.in_flight(), InFlight::Neither);
    }
}
