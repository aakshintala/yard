//! Cursor's CLI as a harness: `cursor-agent --print --output-format
//! stream-json`, one JSON record a line on stdout. Its runs bill the Cursor
//! plan.
//!
//! The argv, the prompt on standard input and the reading of the result are
//! adapted from aakshintala/delegate `src/backends/cursor/mod.rs` (`argv`,
//! `spawn_with_session`, `finish`) and the Cursor arms of `src/stream.rs`
//! (`parse_line`, `extract_tool`), at the copy in use on 2026-12-20. As
//! there, every run passes `--trust`, `--approve-mcps`, `--force` and
//! `--sandbox disabled`: the worktree is the containment, as for a Claude
//! Code job. Taken: the argv, the prompt written to standard input and
//! closed, the result line's text, session and usage, the joining of the
//! assistant's messages when they are the result, and the stderr of a start
//! that printed nothing. Left: delegate's progress snapshots (yard has
//! events), its binary lookup (the spec names the program) and its stdin
//! error appended to stderr (a failed write shows as a run with no result).
//! Added here: events for the session, the model's text, each tool call and
//! the usage; the model's name from the init record; the reading of an error or
//! a limit; and the version from `cursor-agent --version`.
//!
//! What the stream does not carry:
//! - A message mid-run. The prompt goes in on standard input, which closes
//!   once it is written, so the inbox has no channel and a send is `held`,
//!   given in one more turn (harness.md section 2).
//! - A cost. The result line has none, so the cost is worked out from the
//!   usage where a price row exists, and stays unknown otherwise.
//! - A per-turn usage or a compaction. The result line carries the run's
//!   whole usage once; the newest turn's counts stay zero.
//! - A chosen session id. A fresh run's id is the one its stream gives.
//! - An effort. Cursor names a model's effort in the model id itself
//!   (`claude-opus-5-5-high`), so [`Spec::effort`] is not passed.

use crate::claude::{NO_RESULT, is_limit};
use crate::process;
use crate::{Clock, Event, Handle, Outcome, Spec, Usage};
use serde_json::Value;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Argv for a run, without the program. `session` is the session to
/// continue; None starts a new one. The prompt is not in it: standard
/// input carries it, since a brief can be longer than one argument may be.
pub fn argv(model: &str, session: Option<&str>, workspace: &Path) -> Vec<String> {
    let mut args: Vec<String> = [
        "--print",
        "--output-format",
        "stream-json",
        "--trust",
        "--approve-mcps",
        "--model",
        model,
        "--sandbox",
        "disabled",
        "--force",
        "--workspace",
    ]
    .map(String::from)
    .to_vec();
    args.push(workspace.to_string_lossy().into_owned());
    if let Some(s) = session {
        args.extend(["--resume".into(), s.into()]);
    }
    args
}

/// A tool call the stream showed starting and not yet answering.
#[derive(Debug)]
struct Call {
    id: String,
    name: String,
    input: String,
}

/// Reads a `cursor-agent` stream-json stream, a line at a time.
#[derive(Debug, Default)]
pub struct Parser {
    session: Option<String>,
    model: Option<String>,
    /// The assistant's messages, each whole, in order.
    messages: Vec<String>,
    calls: Vec<Call>,
    result: Option<Value>,
    saw_stdout: bool,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a tool call is running.
    pub fn in_tool(&self) -> bool {
        !self.calls.is_empty()
    }

    pub fn line(&mut self, line: &str) -> Vec<Event> {
        self.saw_stdout = true;
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        if self.session.is_none()
            && let Some(id) = v["session_id"].as_str()
        {
            self.session = Some(id.to_string());
            events.push(Event::Session(id.to_string()));
        }
        match (v["type"].as_str(), v["subtype"].as_str()) {
            (Some("system"), Some("init")) => {
                self.model = v["model"].as_str().map(String::from);
            }
            (Some("assistant"), _) => {
                let text = assistant_text(&v);
                if !text.is_empty() {
                    self.messages.push(text.clone());
                    if !text.trim().is_empty() {
                        events.push(Event::Said(text));
                    }
                }
            }
            (Some("tool_call"), Some("started")) => {
                if let Some((name, body)) = tool_of(&v["tool_call"]) {
                    self.calls.push(Call {
                        id: call_id(&v),
                        name,
                        input: body["args"].to_string(),
                    });
                }
            }
            (Some("tool_call"), Some("completed")) => {
                let id = call_id(&v);
                let call = self
                    .calls
                    .iter()
                    .position(|c| c.id == id)
                    .map(|i| self.calls.remove(i));
                if let Some((name, body)) = tool_of(&v["tool_call"]) {
                    let (result, failed) = result_of(&body["result"]);
                    events.push(Event::Tool {
                        name: call.as_ref().map_or(name, |c| c.name.clone()),
                        input: call.map_or_else(|| body["args"].to_string(), |c| c.input),
                        result,
                        failed,
                    });
                }
            }
            (Some("result"), _) => {
                if v.get("usage").is_some_and(Value::is_object) {
                    events.push(Event::Usage(usage_of(&v["usage"])));
                }
                self.result = Some(v);
            }
            _ => {}
        }
        events
    }

    /// The calls the run ended before they answered, each with an empty
    /// result.
    pub fn flush(&mut self) -> Vec<Event> {
        self.calls
            .drain(..)
            .map(|c| Event::Tool {
                name: c.name,
                input: c.input,
                result: String::new(),
                failed: false,
            })
            .collect()
    }

    /// The run's result. `launched` is the session the run was started to
    /// continue, kept when the stream never showed one.
    pub fn finish(self, clean_exit: bool, stderr: String, launched: Option<&str>) -> Outcome {
        let stream_session = self.session.or_else(|| launched.map(String::from));
        let mut out = Outcome {
            model: self.model,
            clean_exit,
            ..Outcome::default()
        };
        let Some(r) = self.result else {
            // A failed start with no stdout, such as an unknown model: its
            // stderr says why.
            out.error = Some(
                if !clean_exit && !self.saw_stdout && !stderr.trim().is_empty() {
                    stderr.trim().to_string()
                } else {
                    NO_RESULT.to_string()
                },
            );
            out.is_error = Some(true);
            out.session_id = stream_session;
            out.stderr = stderr;
            return out;
        };
        out.stderr = stderr;
        // The result line's id is the session's own; the stream's fills in.
        out.session_id = r["session_id"]
            .as_str()
            .map(String::from)
            .or(stream_session);
        out.usage = r
            .get("usage")
            .filter(|u| u.is_object())
            .map(usage_of)
            .unwrap_or_default();
        let result = r["result"].as_str().unwrap_or("");
        if r["is_error"].as_bool() == Some(false) {
            out.is_error = Some(false);
            out.text = text_of(result, &self.messages);
            return out;
        }
        let error = if result.trim().is_empty() {
            "the harness reported an error".to_string()
        } else {
            result.to_string()
        };
        out.is_error = Some(true);
        out.api_error_status = r["api_error_status"]
            .as_u64()
            .and_then(|s| u16::try_from(s).ok());
        out.limit = out.api_error_status == Some(429) || is_limit(&error);
        out.error = Some(error);
        out
    }
}

impl process::Stream for Parser {
    fn line(&mut self, line: &str) -> Vec<Event> {
        Parser::line(self, line)
    }
    fn in_tool(&self) -> bool {
        Parser::in_tool(self)
    }
    fn flush(&mut self) -> Vec<Event> {
        Parser::flush(self)
    }
}

/// The text items of an assistant record, joined.
fn assistant_text(v: &Value) -> String {
    v.pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item["type"].as_str() == Some("text"))
        .filter_map(|item| item["text"].as_str())
        .collect()
}

/// The final text. Cursor's result glues the assistant's messages together
/// with nothing between them; when it is exactly that, the messages are
/// joined a line apart instead. Any other result is kept as it is.
fn text_of(result: &str, messages: &[String]) -> String {
    if messages.concat() != result {
        return result.to_string();
    }
    let mut text = String::new();
    for m in messages.iter().filter(|m| !m.is_empty()) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(m);
    }
    text
}

fn call_id(v: &Value) -> String {
    v["call_id"]
        .as_str()
        .or_else(|| v.pointer("/tool_call/toolCallId").and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

/// A tool call's name and body: the body is the value of its one
/// `<name>ToolCall` key, and an MCP call is named by its tool.
fn tool_of(tc: &Value) -> Option<(String, &Value)> {
    let (key, body) = tc
        .as_object()?
        .iter()
        .find(|(k, v)| k.ends_with("ToolCall") && v.is_object())?;
    let name = if key == "mcpToolCall" {
        body.pointer("/args/toolName")
            .or_else(|| body.get("toolName"))
            .and_then(Value::as_str)
            .unwrap_or("mcp")
            .to_string()
    } else {
        key.trim_end_matches("ToolCall").to_string()
    };
    Some((name, body))
}

/// A tool result's text and whether it failed. The result holds one object:
/// `success`, or a failure's (`failure`, `error`, `rejected`), beside flags
/// such as a shell call's `isBackground`. A shell call's text is its
/// interleaved output, a read's the file's content; any other result is its
/// JSON.
fn result_of(result: &Value) -> (String, bool) {
    let Some((kind, inner)) = result
        .as_object()
        .and_then(|o| o.iter().find(|(_, v)| v.is_object()))
    else {
        return (String::new(), true);
    };
    let text = ["interleavedOutput", "content", "error", "message"]
        .iter()
        .find_map(|k| inner[k].as_str())
        .map(String::from)
        .unwrap_or_else(|| inner.to_string());
    (text, kind != "success")
}

/// A result line's counts. Cursor's input count leaves out the cached
/// tokens.
fn usage_of(u: &Value) -> Usage {
    let count =
        |camel: &str, snake: &str| u[camel].as_u64().or_else(|| u[snake].as_u64()).unwrap_or(0);
    Usage {
        input: count("inputTokens", "input_tokens"),
        output: count("outputTokens", "output_tokens"),
        cache_read: count("cacheReadTokens", "cache_read_tokens"),
        cache_write: count("cacheWriteTokens", "cache_write_tokens"),
    }
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let mut parser = Parser::new();
    let launched = spec.resume.as_deref();
    let spawned = Command::new(&spec.program)
        .args(argv(&spec.model, launched, &spec.cwd))
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its own group, so a stop also ends the commands the model started.
        .process_group(0)
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return parser.finish(false, format!("{}: {e}", spec.program), launched),
    };
    // A thread, so a prompt larger than the pipe never holds the watchdog.
    // The pipe closes once the prompt is written: Cursor reads it to its end.
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = spec.prompt.clone();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
        });
    }
    // No inbox channel: a send is answered `held`.
    let watched = process::watch(child, &mut parser, None, spec, handle, clock, on);
    let mut out = parser.finish(watched.clean, watched.stderr, launched);
    out.ended = watched.ended;
    out.exit_code = watched.code;
    out.version = crate::version(&spec.program).ok().filter(|v| !v.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_writes_with_the_sandbox_off_and_resumes_by_id() {
        let args = argv("composer-2.5", Some("sid"), Path::new("/w"));
        assert_eq!(
            args,
            [
                "--print",
                "--output-format",
                "stream-json",
                "--trust",
                "--approve-mcps",
                "--model",
                "composer-2.5",
                "--sandbox",
                "disabled",
                "--force",
                "--workspace",
                "/w",
                "--resume",
                "sid",
            ]
        );
        assert!(!argv("composer-2.5", None, Path::new("/w")).contains(&"--resume".to_string()));
    }

    #[test]
    fn the_result_lines_session_wins_over_the_streams() {
        let mut p = Parser::new();
        p.line(r#"{"type":"system","subtype":"init","session_id":"stream-sid"}"#);
        p.line(r#"{"type":"result","is_error":false,"result":"ok","session_id":"result-sid"}"#);
        let out = p.finish(true, String::new(), None);
        assert_eq!(out.session_id.as_deref(), Some("result-sid"));
        assert_eq!(out.text, "ok");
    }

    #[test]
    fn a_result_that_is_not_the_messages_is_kept_as_it_is() {
        assert_eq!(text_of("verbatim", &[]), "verbatim");
        assert_eq!(text_of("other", &["msg-a".into()]), "other");
        assert_eq!(text_of("ab", &["a".into(), "b".into()]), "a\nb");
    }

    #[test]
    fn a_reported_error_is_never_the_text_and_a_limit_is_read() {
        let mut p = Parser::new();
        p.line(
            r#"{"type":"result","is_error":true,"result":"You've hit your usage limit","session_id":"s"}"#,
        );
        let out = p.finish(false, String::new(), None);
        assert_eq!(out.text, "");
        assert_eq!(out.is_error, Some(true));
        assert!(out.limit);
        assert_eq!(out.error.as_deref(), Some("You've hit your usage limit"));
        let mut p = Parser::new();
        p.line(r#"{"type":"result","is_error":true,"result":"","api_error_status":503}"#);
        let out = p.finish(false, String::new(), Some("s1"));
        assert!(!out.limit);
        assert_eq!(out.api_error_status, Some(503));
        assert_eq!(out.session_id.as_deref(), Some("s1"));
        assert_eq!(out.error.as_deref(), Some("the harness reported an error"));
    }

    #[test]
    fn an_mcp_call_is_named_by_its_tool_and_a_failure_is_failed() {
        let mut p = Parser::new();
        let started = r#"{"type":"tool_call","subtype":"started","call_id":"c1","tool_call":{"mcpToolCall":{"args":{"toolName":"lookup","q":1}}}}"#;
        assert_eq!(p.line(started), []);
        assert!(p.in_tool());
        let done = r#"{"type":"tool_call","subtype":"completed","call_id":"c1","tool_call":{"mcpToolCall":{"args":{"toolName":"lookup","q":1},"result":{"error":{"error":"no such thing"}}}}}"#;
        assert_eq!(
            p.line(done),
            [Event::Tool {
                name: "lookup".into(),
                input: r#"{"q":1,"toolName":"lookup"}"#.into(),
                result: "no such thing".into(),
                failed: true,
            }]
        );
        assert!(!p.in_tool());
    }
}
